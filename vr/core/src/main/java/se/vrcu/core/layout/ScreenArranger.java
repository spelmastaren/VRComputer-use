package se.vrcu.core.layout;

import java.util.LinkedHashMap;
import java.util.List;
import java.util.Map;
import se.vrcu.core.math.Plate;
import se.vrcu.core.math.Pose;
import se.vrcu.core.math.Quat;
import se.vrcu.core.math.Vec3;

/**
 * Puts the host's monitors around the user the way Windows has them arranged. The desktop is rolled
 * onto a standing cylinder with the primary monitor straight ahead, and each monitor becomes a flat
 * screen that touches the cylinder at its own centre. Every pixel gets the same size, so edges that
 * line up in Windows line up here.
 */
public final class ScreenArranger {
    public static final float DISTANCE = 1.6f;
    private static final float PRIMARY_WIDTH = 1.45f;
    /** Beyond this the outermost screens end up behind the user. */
    private static final float MAX_SPAN = (float) Math.toRadians(220);
    private static final float MAX_HEIGHT = 2.2f;

    private ScreenArranger() {}

    /**
     * @param viewer the user's head. Only its position and heading are used.
     * @param zoom   1 is the normal size
     */
    public static Map<String, Plate> arrange(List<Monitor> monitors, Pose viewer, float zoom) {
        Map<String, Plate> plates = new LinkedHashMap<>();
        if (monitors.isEmpty()) return plates;
        Monitor primary = monitors.stream().filter(Monitor::primary).findFirst().orElse(monitors.get(0));
        double cx = primary.x() + primary.width() / 2.0, cy = primary.y() + primary.height() / 2.0;
        int left = Integer.MAX_VALUE, right = Integer.MIN_VALUE, top = left, bottom = right;
        for (Monitor m : monitors) {
            left = Math.min(left, m.x());
            right = Math.max(right, m.x() + m.width());
            top = Math.min(top, m.y());
            bottom = Math.max(bottom, m.y() + m.height());
        }
        // An upright primary is sized by its height, or it would tower over the user.
        float metres = PRIMARY_WIDTH * zoom / Math.max(primary.width(), primary.height());
        metres = Math.min(metres, MAX_SPAN * DISTANCE / (right - left));
        metres = Math.min(metres, MAX_HEIGHT * Math.max(1, zoom) / (bottom - top));

        float tighten = tighten(monitors, metres);
        Pose origin = new Pose(viewer.position(), Quat.yaw(viewer.rotation().yaw()));
        for (Monitor m : monitors) {
            float angle = (float) ((m.x() + m.width() / 2.0 - cx) * metres / DISTANCE * tighten);
            float up = (float) ((cy - m.y() - m.height() / 2.0) * metres);
            Vec3 centre = new Vec3((float) Math.sin(angle) * DISTANCE, up, (float) -Math.cos(angle) * DISTANCE);
            plates.put(m.id(), new Plate(origin.times(new Pose(centre, Quat.yaw(-angle))),
                    m.width() * metres, m.height() * metres));
        }
        return plates;
    }

    /**
     * A flat screen covers less of the circle than its width rolled out would, which leaves gaps. This
     * is how much closer the screens can go before the first two on the same row touch.
     */
    private static float tighten(List<Monitor> monitors, float metres) {
        double tightest = 0;
        for (Monitor a : monitors) {
            for (Monitor b : monitors) {
                double apart = (b.x() + b.width() / 2.0 - a.x() - a.width() / 2.0) * metres / DISTANCE;
                boolean sameRow = a.y() < b.y() + b.height() && b.y() < a.y() + a.height();
                if (apart <= 0 || !sameRow) continue;
                double needed = Math.atan(a.width() * metres / 2 / DISTANCE)
                        + Math.atan(b.width() * metres / 2 / DISTANCE);
                tightest = Math.max(tightest, needed / apart);
            }
        }
        return tightest == 0 ? 1 : (float) Math.min(1, tightest);
    }
}
