package se.vrcu.core.input;

import java.util.LinkedHashMap;
import java.util.Map;

/**
 * A laptop style trackpad with two real buttons along its near edge. One finger moves, a tap clicks,
 * a tap followed by a touch drags, two fingers scroll and a two finger tap right clicks. The buttons
 * can be held with the other hand, which is what dragging and aiming in games need.
 */
public final class VirtualTrackpad {
    public static final float WIDTH = 0.150f, HEIGHT = 0.119f, BUTTONS = 0.026f;

    private static final float PIXELS_PER_METRE = 11000;
    private static final float WHEEL_PER_METRE = 14000;
    private static final long TAP_NS = 220_000_000L, DOUBLE_NS = 280_000_000L;
    private static final float TAP_TRAVEL = 0.006f;
    /** Movement this small after touching down is the fingertip flattening, not a stroke. */
    private static final float SLACK = 0.0015f;

    private static final class Contact {
        float u, v, travel;
    }

    private final InputSink sink;
    private final Map<Integer, Contact> pad = new LinkedHashMap<>();
    private final Map<Integer, String> buttons = new LinkedHashMap<>();
    private long now, touchedAt, tappedAt = Long.MIN_VALUE / 2, movedAt;
    private int mostFingers;
    private boolean dragging, releaseTap;
    private float restX, restY, wheelX, wheelY;

    public VirtualTrackpad(InputSink sink) { this.sink = sink; }

    public void tick(long nowNs) {
        now = nowNs;
        // The click is sent when the finger lifts, but its release waits, so a second touch can drag.
        if (releaseTap && now - tappedAt > DOUBLE_NS) {
            releaseTap = false;
            sink.mouseButton("left", false);
        }
    }

    public void onTouch(TouchSurface.Touch t) {
        switch (t.phase()) {
            case DOWN -> down(t);
            case MOVE -> move(t);
            case UP -> up(t);
        }
    }

    private void down(TouchSurface.Touch t) {
        if (t.v() >= HEIGHT - BUTTONS) {
            String button = t.u() < WIDTH / 2 ? "left" : "right";
            if (buttons.containsValue(button)) return;
            buttons.put(t.finger(), button);
            if (button.equals("left")) releaseTap = false;
            sink.mouseButton(button, true);
            return;
        }
        if (pad.size() == 2) return;
        if (pad.isEmpty()) {
            touchedAt = movedAt = now;
            mostFingers = 0;
            restX = restY = wheelX = wheelY = 0;
            if (releaseTap) {
                releaseTap = false;
                dragging = true;
            }
        }
        Contact c = new Contact();
        c.u = t.u();
        c.v = t.v();
        pad.put(t.finger(), c);
        mostFingers = Math.max(mostFingers, pad.size());
    }

    private void move(TouchSurface.Touch t) {
        Contact c = pad.get(t.finger());
        if (c == null) return;
        float du = t.u() - c.u, dv = t.v() - c.v;
        if (c.travel < SLACK) {
            float d = (float) Math.hypot(du, dv);
            if (d < SLACK) return;
            c.travel = d;
            c.u = t.u();
            c.v = t.v();
            return;
        }
        c.u = t.u();
        c.v = t.v();
        c.travel += (float) Math.hypot(du, dv);
        if (pad.size() == 2) {
            // Both fingers report, so each stands for half of the scroll.
            wheelX -= du * WHEEL_PER_METRE / 2;
            wheelY += dv * WHEEL_PER_METRE / 2;
            int x = (int) wheelX, y = (int) wheelY;
            wheelX -= x;
            wheelY -= y;
            if (x != 0 || y != 0) sink.wheel(x, y);
        } else if (mostFingers == 1) {
            float seconds = Math.max(0.004f, Math.min(0.05f, (now - movedAt) / 1e9f));
            float speed = (float) Math.hypot(du, dv) / seconds;
            // Slow strokes are precise, fast ones cross a monitor in one go.
            float gain = PIXELS_PER_METRE * Math.min(3f, 0.6f + speed * 4f);
            restX += du * gain;
            restY += dv * gain;
            int x = (int) restX, y = (int) restY;
            restX -= x;
            restY -= y;
            if (x != 0 || y != 0) sink.moveMouse(x, y);
        }
        movedAt = now;
    }

    private void up(TouchSurface.Touch t) {
        String button = buttons.remove(t.finger());
        if (button != null) {
            sink.mouseButton(button, false);
            return;
        }
        Contact c = pad.remove(t.finger());
        if (c == null) return;
        boolean still = c.travel < TAP_TRAVEL;
        if (!still) touchedAt = Long.MIN_VALUE / 2;
        if (!pad.isEmpty()) return;
        boolean tap = still && now - touchedAt < TAP_NS;
        if (dragging) {
            dragging = false;
            sink.mouseButton("left", false);
            // Tap, tap: the first click is over, and this is the second half of a double click.
            if (tap) {
                sink.mouseButton("left", true);
                sink.mouseButton("left", false);
            }
        } else if (tap && mostFingers == 2) {
            sink.mouseButton("right", true);
            sink.mouseButton("right", false);
        } else if (tap && !buttons.containsValue("left")) {
            sink.mouseButton("left", true);
            tappedAt = now;
            releaseTap = true;
        }
    }

    public void clear() {
        if (dragging || releaseTap) sink.mouseButton("left", false);
        buttons.values().forEach(b -> sink.mouseButton(b, false));
        dragging = releaseTap = false;
        pad.clear();
        buttons.clear();
    }

    public boolean isPressed(String button) { return buttons.containsValue(button); }
}
