package se.vrcu.core.input;

import java.util.HashMap;
import java.util.List;
import java.util.Map;
import se.vrcu.core.math.Plate;
import se.vrcu.core.math.Vec3;

/**
 * Turns fingertip positions into touches on one plate. A finger has to come from above to touch, and
 * has to lift clearly higher than it pressed to let go. Without that gap, tracking noise of a few
 * millimetres would type the same key many times while a finger rests on the table.
 */
public final class TouchSurface {
    public enum Phase { DOWN, MOVE, UP }

    /** u and v are metres from the plate's left and top edges. */
    public record Touch(int finger, Phase phase, float u, float v) {}

    public interface Listener { void onTouch(Touch touch); }

    private static final float PRESS = 0.004f;
    private static final float RELEASE = 0.011f;
    /** Deeper than this the finger is not on the surface but somewhere under it. */
    private static final float DEEPEST = -0.06f;

    private static final class Finger {
        boolean armed, down;
        float u, v;
    }

    private final Map<Integer, Finger> fingers = new HashMap<>();
    private final Listener listener;

    public TouchSurface(Listener listener) { this.listener = listener; }

    public void update(Plate plate, List<Fingertip> tips) {
        for (int id : List.copyOf(fingers.keySet())) {
            if (tips.stream().noneMatch(t -> t.id() == id)) lift(id);
        }
        for (Fingertip tip : tips) {
            if (!tip.mayTouch()) continue;
            Vec3 p = plate.fromTopLeft(tip.position());
            float height = p.z() - tip.radius();
            Finger f = fingers.computeIfAbsent(tip.id(), k -> new Finger());
            if (f.down) {
                if (height > RELEASE || height < DEEPEST) {
                    f.down = false;
                    f.armed = height > RELEASE;
                    listener.onTouch(new Touch(tip.id(), Phase.UP, f.u, f.v));
                } else {
                    f.u = p.x();
                    f.v = p.y();
                    listener.onTouch(new Touch(tip.id(), Phase.MOVE, f.u, f.v));
                }
            } else if (height > RELEASE) {
                f.armed = plate.contains(p.x(), p.y());
            } else if (height < PRESS && f.armed) {
                f.armed = false;
                if (plate.contains(p.x(), p.y())) {
                    f.down = true;
                    f.u = p.x();
                    f.v = p.y();
                    listener.onTouch(new Touch(tip.id(), Phase.DOWN, f.u, f.v));
                }
            }
        }
    }

    /** Lifts every finger, for when the surface is hidden or moved. */
    public void clear() {
        for (int id : List.copyOf(fingers.keySet())) lift(id);
    }

    private void lift(int id) {
        Finger f = fingers.remove(id);
        if (f != null && f.down) listener.onTouch(new Touch(id, Phase.UP, f.u, f.v));
    }
}
