package se.vrcu.vr;

import android.content.Context;
import android.os.Handler;
import android.os.HandlerThread;
import android.view.Surface;
import java.io.IOException;
import java.util.ArrayList;
import java.util.HashMap;
import java.util.List;
import java.util.Map;
import java.util.Objects;
import java.util.Set;
import java.util.TreeMap;
import java.util.concurrent.ConcurrentLinkedQueue;
import java.util.concurrent.ExecutorService;
import java.util.concurrent.Executors;
import se.vrcu.core.Workspace;
import se.vrcu.core.input.Fingertip;
import se.vrcu.core.input.InputGate;
import se.vrcu.core.input.InputSink;
import se.vrcu.core.input.SwedishKeyboard;
import se.vrcu.core.input.VirtualTrackpad;
import se.vrcu.core.layout.Monitor;
import se.vrcu.core.layout.StreamPlan;
import se.vrcu.core.math.Plate;
import se.vrcu.core.math.Pose;
import se.vrcu.core.math.Quat;
import se.vrcu.core.math.Vec3;
import se.vrcu.core.net.ControlClient;
import se.vrcu.core.net.HostRoute;
import se.vrcu.core.net.HostSession;
import se.vrcu.core.net.HostSession.State;
import se.vrcu.core.net.LinkRoute;
import se.vrcu.core.net.SteamVrStart;
import se.vrcu.core.power.SwitchBot;
import se.vrcu.core.ui.ControlPanel;
import se.vrcu.vr.draw.Drawings;
import se.vrcu.vr.stream.ScreenStream;

/**
 * Ties the parts together: hands and head come in from OpenXR, the workspace decides, and layers,
 * streams and the host connection follow. Its state belongs to the frame thread. Everything from
 * other threads comes in through {@link #later}.
 */
final class Room implements NativeRoom.Callbacks {
    private static final int SCREEN_LAYERS = 100, PANEL = 1, KEYBOARD = 2, TRACKPAD = 3, MARK = 4;
    private static final int MARK_PIXELS = 64;

    private record Screen(int slot, Monitor monitor, StreamPlan plan, ScreenStream stream) {}

    private final Context context;
    private final Settings settings;
    private final Runnable leave;
    private final InputGate gate;
    private final Workspace workspace;
    private final HostTunnel tunnel;
    private final HostRoute route;
    private final HostSession session;
    private final ConcurrentLinkedQueue<Runnable> queue = new ConcurrentLinkedQueue<>();
    private final HandlerThread paintThread = new HandlerThread("paint");
    private final ExecutorService pairing = Executors.newSingleThreadExecutor();
    private final Drawings drawings = new Drawings();
    private final SteamVrStart steamVr = new SteamVrStart();
    private final boolean canStart;
    private Handler painter;

    private volatile ControlClient connection;
    private State state = State.CHECKING;
    private String detail = "";
    private int latency = -1;
    private boolean headsetControls = true, menuOpen, showRoom, forceKeyboard, forceTrackpad;
    private boolean handsSeen = true;
    private long handsSeenAt;
    private Pose head = Pose.IDENTITY;
    private boolean shown;
    private List<Monitor> monitors = List.of();

    private final Map<String, Screen> screens = new HashMap<>();
    private final Map<String, String> problems = new TreeMap<>();
    private PaintedLayer keyboard, trackpad, panel, mark;
    private Set<Integer> paintedKeys;
    private Integer paintedButtons;
    private ControlPanel shownPanel;
    private ControlPanel.Button paintedPress;
    private boolean placedBefore;

    Room(Context context, Settings settings, Runnable leave) {
        this.context = context;
        this.settings = settings;
        this.leave = leave;
        showRoom = settings.flag("show_room", true);
        forceKeyboard = settings.flag("force_keyboard", false);
        forceTrackpad = settings.flag("force_trackpad", false);
        gate = new InputGate(new ToHost());
        workspace = new Workspace(gate, this::onPanel);
        workspace.restore(settings.zoom(), settings.table());
        workspace.setForced(forceKeyboard, forceTrackpad);

        SwitchBot.Account account = settings.switchBot();
        String bot = settings.botId();
        HostSession.Presser presser = account == null || bot == null ? null : () -> new SwitchBot(account).press(bot);
        canStart = presser != null;
        tunnel = HostTunnel.of(context);
        tunnel.open();
        // Looked up every time, since the user can pair again while the room is open.
        route = new HostRoute() {
            private LinkRoute now() { return new LinkRoute(tunnel, settings.hostId()); }
            @Override public Reach reach() { return now().reach(); }
            @Override public Endpoint resolve(int hostPort) throws IOException { return now().resolve(hostPort); }
            @Override public void hurry() { now().hurry(); }
        };
        session = new HostSession(route, settings::credentials, presser, new FromHost());
    }

    InputGate gate() { return gate; }

    void retry() { session.retry(); }

    void later(Runnable r) { queue.add(r); }

    void setPhysical(boolean mouse, boolean keyboard) { later(() -> workspace.setPhysical(mouse, keyboard)); }

    // Frames

    @Override public void onStart() {
        paintThread.start();
        painter = new Handler(paintThread.getLooper());
        keyboard = new PaintedLayer(KEYBOARD, 20, pixels(SwedishKeyboard.COLUMNS * SwedishKeyboard.UNIT),
                pixels(SwedishKeyboard.ROWS * SwedishKeyboard.UNIT), painter);
        trackpad = new PaintedLayer(TRACKPAD, 21, pixels(VirtualTrackpad.WIDTH), pixels(VirtualTrackpad.HEIGHT), painter);
        mark = new PaintedLayer(MARK, 30, MARK_PIXELS, MARK_PIXELS, painter);
        mark.paint(c -> drawings.mark(c, MARK_PIXELS));
        NativeRoom.showSurroundings(showRoom);
        session.start();
    }

    /** Another app, such as SteamVR's, needs the decoders and the network that the streams use. */
    @Override public void onShown(boolean now) {
        if (shown == now) return;
        shown = now;
        if (!now) {
            gate.releaseAll();
            steamVr.forget();
        }
        showMonitors();
    }

    private static int pixels(float metres) { return Math.round(metres * 1000 * Drawings.PIXELS_PER_MM); }

    @Override public void onFrame(long now, float[] d) {
        for (Runnable r; (r = queue.poll()) != null; ) r.run();
        if (d[7] == 0) return;  // the headset does not know where it is yet
        head = new Pose(new Vec3(d[0], d[1], d[2]), new Quat(d[3], d[4], d[5], d[6]));
        List<Fingertip> tips = new ArrayList<>(NativeRoom.TIPS);
        for (int i = 0; i < NativeRoom.TIPS; i++) {
            int at = NativeRoom.HEAD_FLOATS + i * NativeRoom.TIP_FLOATS;
            if (d[at + 4] != 0) tips.add(new Fingertip(i, new Vec3(d[at], d[at + 1], d[at + 2]), d[at + 3]));
        }
        if (!tips.isEmpty() || handsSeenAt == 0) handsSeenAt = now;
        handsSeen = now - handsSeenAt < 3_000_000_000L;

        workspace.setPanel(buildPanel());
        workspace.frame(now, head, tips);
        if (placedBefore && !workspace.placing()) settings.setTable(workspace.table());
        placedBefore = workspace.placing();
        show();
    }

    private ControlPanel buildPanel() {
        String text = detail, steam = steamVr.text(System.nanoTime());
        if (state == State.CONNECTED && !steam.isEmpty()) {
            text = steam;
        } else if (state == State.CONNECTED && !problems.isEmpty()) {
            Map.Entry<String, String> first = problems.entrySet().iterator().next();
            Screen screen = screens.get(first.getKey());
            text = (screen == null ? "Skärm" : screen.monitor().name()) + ": " + first.getValue();
        }
        return ControlPanel.build(new ControlPanel.Input(state, text, latency, !headsetControls, menuOpen,
                canStart, workspace.placing(), handsSeen, forceKeyboard, forceTrackpad, showRoom));
    }

    private void show() {
        for (Screen s : screens.values()) {
            Plate plate = workspace.screens().get(s.monitor().id());
            NativeRoom.placeLayer(SCREEN_LAYERS + s.slot(), s.slot(),
                    plate == null ? new float[0] : Placements.of(plate), plate == null ? 0 : 1);
        }
        showPanel();
        if (workspace.keyboardShown()) {
            Set<Integer> lit = workspace.litKeys();
            if (!lit.equals(paintedKeys)) {
                paintedKeys = lit;
                keyboard.paint(c -> drawings.keyboard(c, lit));
            }
            keyboard.place(workspace.keyboardPlate());
        } else {
            keyboard.hide();
        }
        if (workspace.trackpadShown()) {
            boolean left = workspace.trackpadButton("left"), right = workspace.trackpadButton("right");
            int buttons = (left ? 1 : 0) | (right ? 2 : 0);
            if (!Objects.equals(buttons, paintedButtons)) {
                paintedButtons = buttons;
                trackpad.paint(c -> drawings.trackpad(c, left, right));
            }
            trackpad.place(workspace.trackpadPlate());
        } else {
            trackpad.hide();
        }
        NativeRoom.placeLayer(MARK, 30, Placements.of(workspace.marks()), workspace.marks().size());
    }

    private void showPanel() {
        ControlPanel now = buildPanel();
        ControlPanel.Button press = workspace.pressedButton();
        boolean resized = shownPanel == null || shownPanel.width() != now.width() || shownPanel.height() != now.height();
        if (resized) {
            if (panel != null) panel.close();
            panel = new PaintedLayer(PANEL, 10, pixels(now.width()), pixels(now.height()), painter);
        }
        if (resized || !now.equals(shownPanel) || press != paintedPress) {
            shownPanel = now;
            paintedPress = press;
            panel.paint(c -> drawings.panel(c, now, press));
        }
        workspace.setPanel(now);
        panel.place(workspace.panelPlate());
    }

    void close() {
        session.stop();
        screens.values().forEach(s -> s.stream().close());
        pairing.shutdownNow();
        paintThread.quit();
        tunnel.close();
    }

    // The host

    private void updateConnection() {
        boolean connected = connection != null;
        gate.setOpen(connected && headsetControls);
        workspace.setConnection(connected, headsetControls);
    }

    private void setMonitors(List<Monitor> all) {
        monitors = all.size() <= ScreenStream.MOST ? all : all.subList(0, ScreenStream.MOST);
        showMonitors();
    }

    /** Keeps the streams whose monitor is unchanged, so moving a monitor in Windows does not interrupt it. */
    private void showMonitors() {
        List<Monitor> monitors = shown ? this.monitors : List.of();
        Map<String, StreamPlan> plans = StreamPlan.plan(monitors, settings.megabits() * 1000);
        Map<String, Screen> kept = new HashMap<>();
        for (Monitor m : monitors) {
            Screen old = screens.get(m.id());
            if (old != null && sameStream(old, m, plans.get(m.id()))) {
                kept.put(m.id(), new Screen(old.slot(), m, old.plan(), old.stream()));
            }
        }
        for (Map.Entry<String, Screen> e : screens.entrySet()) {
            if (kept.containsKey(e.getKey())) continue;
            e.getValue().stream().close();
            NativeRoom.destroyLayer(SCREEN_LAYERS + e.getValue().slot());
            problems.remove(e.getKey());
        }
        screens.clear();
        screens.putAll(kept);
        for (Monitor m : monitors) if (!screens.containsKey(m.id())) open(m, plans.get(m.id()));
        workspace.setMonitors(monitors);
    }

    private static boolean sameStream(Screen old, Monitor m, StreamPlan plan) {
        Monitor o = old.monitor();
        return o.width() == m.width() && o.height() == m.height() && o.sunshinePort() == m.sunshinePort()
                && o.primary() == m.primary() && old.plan().equals(plan);
    }

    private void open(Monitor m, StreamPlan plan) {
        int slot = 0;
        while (taken(slot)) slot++;
        Surface surface = NativeRoom.createLayer(SCREEN_LAYERS + slot, m.width(), m.height());
        if (surface == null) {
            problems.put(m.id(), "headsetet kan inte visa " + m.width() + " × " + m.height());
            return;
        }
        ScreenStream stream = new ScreenStream(context, settings, route, slot, m, plan, surface, () -> connection, pairing,
                (id, text) -> later(() -> {
                    if (text.isEmpty()) problems.remove(id);
                    else if (screens.containsKey(id)) problems.put(id, text);
                }));
        screens.put(m.id(), new Screen(slot, m, plan, stream));
    }

    private boolean taken(int slot) { return screens.values().stream().anyMatch(s -> s.slot() == slot); }

    private final class FromHost implements HostSession.Listener {
        @Override public void onState(State s, String d) {
            later(() -> {
                state = s;
                detail = d;
                // Pictures from a computer that is off would only be old ones.
                if (s == State.LOOKS_OFF || s == State.NOT_PAIRED) setMonitors(List.of());
            });
        }
        @Override public void onConnection(ControlClient c) {
            later(() -> {
                connection = c;
                if (c == null) {
                    headsetControls = true;
                    latency = -1;
                    steamVr.forget();
                }
                updateConnection();
            });
        }
        @Override public void onLayout(List<Monitor> monitors) { later(() -> setMonitors(monitors)); }
        @Override public void onInputOwner(boolean headset) {
            later(() -> {
                headsetControls = headset;
                updateConnection();
            });
        }
        @Override public void onSteamVr(String s, String problem, String message) {
            later(() -> {
                if (steamVr.answer(System.nanoTime(), s, problem, message)) SteamVrApp.open(context);
            });
        }
        @Override public void onLatency(int millis) { later(() -> latency = millis); }
    }

    private final class ToHost implements InputSink {
        @Override public void key(int scancode, boolean down) {
            ControlClient c = connection;
            if (c != null) c.key(scancode, down);
        }
        @Override public void moveMouse(int dx, int dy) {
            ControlClient c = connection;
            if (c != null) c.moveMouse(dx, dy);
        }
        @Override public void mouseButton(String button, boolean down) {
            ControlClient c = connection;
            if (c != null) c.mouseButton(button, down);
        }
        @Override public void wheel(int dx, int dy) {
            ControlClient c = connection;
            if (c != null) c.wheel(dx, dy);
        }
    }

    // The panel

    private void onPanel(ControlPanel.Action action) {
        switch (action) {
            case START, CONFIRM_START -> session.pressStart();
            case CANCEL_START -> session.cancelStart();
            case RETRY -> session.retry();
            case PLACE_ON_TABLE -> workspace.placeOnTable(System.nanoTime());
            case CENTRE_SCREENS -> workspace.centreScreens(head);
            case LARGER, SMALLER -> {
                workspace.zoom(action == ControlPanel.Action.LARGER);
                settings.setZoom(workspace.zoom());
            }
            case KEYBOARD -> {
                forceKeyboard = !forceKeyboard;
                settings.setFlag("force_keyboard", forceKeyboard);
                workspace.setForced(forceKeyboard, forceTrackpad);
            }
            case TRACKPAD -> {
                forceTrackpad = !forceTrackpad;
                settings.setFlag("force_trackpad", forceTrackpad);
                workspace.setForced(forceKeyboard, forceTrackpad);
            }
            case ROOM -> {
                showRoom = !showRoom;
                settings.setFlag("show_room", showRoom);
                NativeRoom.showSurroundings(showRoom);
            }
            case STEAMVR -> {
                ControlClient c = connection;
                if (c == null) return;
                if (!SteamVrApp.installed(context)) {
                    SteamVrApp.openStore(context);
                    steamVr.fail("ALVR saknas i headsetet. Installera det från sidan som öppnas.");
                } else if (steamVr.begin(System.nanoTime())) {
                    c.startSteamVr();
                }
            }
            case MENU -> menuOpen = !menuOpen;
            case QUIT -> leave.run();
        }
    }
}
