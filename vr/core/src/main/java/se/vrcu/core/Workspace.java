package se.vrcu.core;

import java.util.ArrayList;
import java.util.List;
import java.util.Map;
import se.vrcu.core.input.Fingertip;
import se.vrcu.core.input.InputSink;
import se.vrcu.core.input.SwedishKeyboard;
import se.vrcu.core.input.TouchSurface;
import se.vrcu.core.input.VirtualKeyboard;
import se.vrcu.core.input.VirtualTrackpad;
import se.vrcu.core.layout.Monitor;
import se.vrcu.core.layout.ScreenArranger;
import se.vrcu.core.math.Plate;
import se.vrcu.core.math.Pose;
import se.vrcu.core.math.Quat;
import se.vrcu.core.math.Vec3;
import se.vrcu.core.ui.ControlPanel;

/**
 * Everything around the user: the host's screens, and the keyboard, trackpad and panel on the table.
 * It is told what the hands do each frame and decides what is shown and what is sent. It is used from
 * the frame thread only and knows nothing about Android or OpenXR.
 */
public final class Workspace {
    public interface Actions { void onPanel(ControlPanel.Action action); }

    /** A small mark on a surface under a finger, since the hand itself is partly hidden behind it. */
    public record Mark(Pose pose, float size) {}

    private static final float KEYBOARD_WIDTH = SwedishKeyboard.COLUMNS * SwedishKeyboard.UNIT;
    private static final float KEYBOARD_HEIGHT = SwedishKeyboard.ROWS * SwedishKeyboard.UNIT;
    private static final Quat LYING = Quat.pitch((float) -Math.PI / 2);
    private static final float MARK_RANGE = 0.05f;
    private static final float ZOOM_STEP = 1.12f, ZOOM_MIN = 0.5f, ZOOM_MAX = 2f;

    private static final long PLACE_DELAY_NS = 1_500_000_000L, PLACE_STILL_NS = 1_000_000_000L;
    private static final float PLACE_TOLERANCE = 0.01f;

    private final Actions actions;
    private final VirtualKeyboard keyboard;
    private final VirtualTrackpad trackpad;
    private final TouchSurface keyboardTouch, trackpadTouch, panelTouch;

    private List<Monitor> monitors = List.of();
    private Map<String, Plate> screens = Map.of();
    private Pose viewer;
    private float zoom = 1;
    /** Middle of the keyboard on the table: level, with the heading the user sits in. */
    private Pose table;
    private boolean physicalMouse, physicalKeyboard, forceKeyboard, forceTrackpad;
    private boolean connected, headsetControls = true;
    private ControlPanel panel;
    private ControlPanel.Button pressed;

    private boolean placing;
    private long placeFrom, stillSince;
    private Vec3 restLeft, restRight;

    private List<Mark> marks = List.of();

    public Workspace(InputSink sink, Actions actions) {
        this.actions = actions;
        keyboard = new VirtualKeyboard(sink);
        trackpad = new VirtualTrackpad(sink);
        keyboardTouch = new TouchSurface(keyboard::onTouch);
        trackpadTouch = new TouchSurface(trackpad::onTouch);
        panelTouch = new TouchSurface(this::onPanelTouch);
    }

    // What is around the user

    public void setMonitors(List<Monitor> monitors) {
        this.monitors = monitors;
        arrange();
    }

    public void setPhysical(boolean mouse, boolean keyboard) {
        physicalMouse = mouse;
        physicalKeyboard = keyboard;
        hideUnused();
    }

    public void setConnection(boolean connected, boolean headsetControls) {
        this.connected = connected;
        this.headsetControls = headsetControls;
        hideUnused();
    }

    public void setForced(boolean keyboard, boolean trackpad) {
        forceKeyboard = keyboard;
        forceTrackpad = trackpad;
        hideUnused();
    }

    public void setPanel(ControlPanel panel) { this.panel = panel; }

    public void zoom(boolean larger) {
        zoom = Math.max(ZOOM_MIN, Math.min(ZOOM_MAX, larger ? zoom * ZOOM_STEP : zoom / ZOOM_STEP));
        arrange();
    }

    public float zoom() { return zoom; }

    public void restore(float zoom, Pose table) {
        this.zoom = Math.max(ZOOM_MIN, Math.min(ZOOM_MAX, zoom));
        this.table = table;
    }

    /** Puts the screens in front of where the user looks now. */
    public void centreScreens(Pose head) {
        viewer = head;
        arrange();
    }

    private void arrange() {
        if (viewer != null) screens = ScreenArranger.arrange(monitors, viewer, zoom);
    }

    // What is shown

    public boolean keyboardShown() {
        return table != null && connected && headsetControls && !placing && (!physicalKeyboard || forceKeyboard);
    }

    public boolean trackpadShown() {
        return table != null && connected && headsetControls && !placing && (!physicalMouse || forceTrackpad);
    }

    public Map<String, Plate> screens() { return screens; }

    public Plate keyboardPlate() { return onTable(0, 0, 0, 0, KEYBOARD_WIDTH, KEYBOARD_HEIGHT); }

    public Plate trackpadPlate() {
        float x = (KEYBOARD_WIDTH + VirtualTrackpad.WIDTH) / 2 + 0.02f;
        return onTable(x, 0, 0, 0, VirtualTrackpad.WIDTH, VirtualTrackpad.HEIGHT);
    }

    /** Behind the keyboard and leaning back, so it is out of the way of both hands and screens. */
    public Plate panelPlate() {
        float lean = (float) Math.toRadians(50);
        float back = KEYBOARD_HEIGHT / 2 + 0.035f + panel.height() / 2 * (float) Math.cos(lean);
        float up = 0.03f + panel.height() / 2 * (float) Math.sin(lean);
        return onTable(0, back, up, lean, panel.width(), panel.height());
    }

    private Plate onTable(float right, float back, float up, float lean, float width, float height) {
        return new Plate(table.times(new Pose(new Vec3(right, up, -back), LYING.times(Quat.pitch(lean)))),
                width, height);
    }

    public Pose table() { return table; }
    public boolean placing() { return placing; }
    public List<Mark> marks() { return marks; }
    public java.util.Set<Integer> litKeys() { return keyboard.lit(); }
    public boolean trackpadButton(String name) { return trackpad.isPressed(name); }
    public ControlPanel.Button pressedButton() { return pressed; }

    private void hideUnused() {
        if (!keyboardShown()) {
            keyboardTouch.clear();
            keyboard.clear();
        }
        if (!trackpadShown()) {
            trackpadTouch.clear();
            trackpad.clear();
        }
    }

    // What the hands do

    /** Starts looking for two still index fingers on the table. */
    public void placeOnTable(long now) {
        placing = true;
        // The finger that pressed the button needs time to get to the table.
        placeFrom = now + PLACE_DELAY_NS;
        restLeft = restRight = null;
        hideUnused();
    }

    public void frame(long now, Pose head, List<Fingertip> tips) {
        if (viewer == null) {
            centreScreens(head);
            Vec3 away = table == null ? null : table.position().minus(head.position());
            // A saved place is only good while the headset still remembers the room.
            if (away == null || Math.hypot(away.x(), away.z()) > 1.2 || away.y() > 0 || away.y() < -1.2) {
                Quat heading = Quat.yaw(head.rotation().yaw());
                table = new Pose(head.position().plus(heading.rotate(new Vec3(0, -0.45f, -0.42f))), heading);
            }
        }
        trackpad.tick(now);
        if (placing) findTable(now, tips);
        List<Plate> touchable = new ArrayList<>();
        if (keyboardShown()) {
            touchable.add(keyboardPlate());
            keyboardTouch.update(touchable.get(touchable.size() - 1), tips);
        }
        if (trackpadShown()) {
            touchable.add(trackpadPlate());
            trackpadTouch.update(touchable.get(touchable.size() - 1), tips);
        }
        if (panel != null && !placing) {
            touchable.add(panelPlate());
            panelTouch.update(touchable.get(touchable.size() - 1), tips);
        }
        marks = marksOn(touchable, tips);
    }

    private void findTable(long now, List<Fingertip> tips) {
        Vec3 left = surfaceUnder(tips, Fingertip.LEFT_INDEX), right = surfaceUnder(tips, Fingertip.RIGHT_INDEX);
        if (left == null || right == null || now < placeFrom) {
            restLeft = restRight = null;
            return;
        }
        if (restLeft == null || left.minus(restLeft).length() > PLACE_TOLERANCE
                || right.minus(restRight).length() > PLACE_TOLERANCE) {
            restLeft = left;
            restRight = right;
            stillSince = now;
            return;
        }
        Vec3 across = right.minus(left);
        double apart = Math.hypot(across.x(), across.z());
        // Hands resting in the lap or stacked on each other are not a table edge.
        if (apart < 0.1 || apart > 0.8 || Math.abs(across.y()) > 0.03) return;
        if (now - stillSince < PLACE_STILL_NS) return;
        table = new Pose(left.plus(right).times(0.5f), Quat.yaw((float) Math.atan2(-across.z(), across.x())));
        placing = false;
    }

    private static Vec3 surfaceUnder(List<Fingertip> tips, int id) {
        for (Fingertip t : tips) if (t.id() == id) return t.position().minus(new Vec3(0, t.radius(), 0));
        return null;
    }

    private void onPanelTouch(TouchSurface.Touch t) {
        if (t.phase() == TouchSurface.Phase.DOWN && pressed == null) {
            pressed = panel.at(t.u(), t.v());
            if (pressed != null) actions.onPanel(pressed.action());
        } else if (t.phase() == TouchSurface.Phase.UP) {
            pressed = null;
        }
    }

    private static List<Mark> marksOn(List<Plate> plates, List<Fingertip> tips) {
        List<Mark> marks = new ArrayList<>();
        for (Fingertip tip : tips) {
            if (!tip.mayTouch()) continue;
            for (Plate plate : plates) {
                Vec3 p = plate.fromTopLeft(tip.position());
                float height = p.z() - tip.radius();
                if (!plate.contains(p.x(), p.y()) || height > MARK_RANGE || height < -MARK_RANGE) continue;
                Vec3 local = plate.pose().toLocal(tip.position());
                Vec3 onPlate = plate.pose().toWorld(new Vec3(local.x(), local.y(), 0.001f));
                // The mark shrinks as the finger comes down, which shows how far there is left.
                float size = 0.007f + 0.012f * Math.max(0, height) / MARK_RANGE;
                marks.add(new Mark(new Pose(onPlate, plate.pose().rotation()), size));
                break;
            }
        }
        return marks;
    }
}
