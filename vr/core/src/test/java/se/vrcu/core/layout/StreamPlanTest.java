package se.vrcu.core.layout;

import static org.junit.jupiter.api.Assertions.*;

import java.util.List;
import java.util.Map;
import org.junit.jupiter.api.Test;

class StreamPlanTest {
    private final List<Monitor> two = List.of(
            new Monitor("a", "a", 0, 0, 2560, 1440, 143.9, true, 1),
            new Monitor("b", "b", 2560, 0, 1920, 1080, 59.94, false, 2));

    @Test void thePrimaryGetsTheHeadsetsRate() {
        Map<String, StreamPlan> p = StreamPlan.plan(two, 200_000);
        assertEquals(120, p.get("a").fps());
        assertEquals(60, p.get("b").fps());
        assertTrue(p.get("a").kbps() > p.get("b").kbps());
    }

    @Test void aSlowNetworkIsShared() {
        Map<String, StreamPlan> p = StreamPlan.plan(two, 20_000);
        int sum = p.get("a").kbps() + p.get("b").kbps();
        assertTrue(sum <= 20_000 && sum > 19_000, "" + sum);
    }
}
