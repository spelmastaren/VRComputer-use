package se.vrcu.core.layout;

import java.util.HashMap;
import java.util.List;
import java.util.Map;

/** How fast and how detailed each monitor is streamed, within the network speed the user allows. */
public record StreamPlan(int fps, int kbps) {
    /** Enough for sharp text with HEVC. More than this mostly adds delay. */
    private static final double BITS_PER_PIXEL = 0.13;
    private static final int MOST_PER_MONITOR = 80_000, LEAST_PER_MONITOR = 2_000;
    private static final int PRIMARY_FPS = 120, OTHER_FPS = 60;

    public static Map<String, StreamPlan> plan(List<Monitor> monitors, int totalKbps) {
        Map<String, Integer> wanted = new HashMap<>();
        int sum = 0;
        for (Monitor m : monitors) {
            double pixels = (double) m.width() * m.height() * fps(m);
            int kbps = (int) Math.min(MOST_PER_MONITOR, pixels * BITS_PER_PIXEL / 1000);
            wanted.put(m.id(), kbps);
            sum += kbps;
        }
        double share = Math.min(1, totalKbps / (double) Math.max(1, sum));
        Map<String, StreamPlan> plans = new HashMap<>();
        for (Monitor m : monitors) {
            plans.put(m.id(), new StreamPlan(fps(m),
                    Math.max(LEAST_PER_MONITOR, (int) (wanted.get(m.id()) * share))));
        }
        return plans;
    }

    /** Games run on the primary monitor, so it gets the headset's full rate and the others save decoder time. */
    private static int fps(Monitor m) {
        return Math.max(30, Math.min(m.primary() ? PRIMARY_FPS : OTHER_FPS, (int) Math.round(m.refreshHz())));
    }
}
