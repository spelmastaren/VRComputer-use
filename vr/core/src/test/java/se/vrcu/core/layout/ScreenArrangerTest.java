package se.vrcu.core.layout;

import static org.junit.jupiter.api.Assertions.*;

import java.util.List;
import java.util.Map;
import org.json.JSONObject;
import org.junit.jupiter.api.Test;
import se.vrcu.core.math.*;

class ScreenArrangerTest {
    private static Monitor monitor(String id, int x, int y, int w, int h, boolean primary) {
        return new Monitor(id, id, x, y, w, h, 60, primary, 47989);
    }

    private static Vec3 corner(Plate p, float x, float y) {
        return p.pose().toWorld(new Vec3(x * p.width() / 2, y * p.height() / 2, 0));
    }

    @Test void primaryIsStraightAheadAndFacesTheUser() {
        Pose head = new Pose(new Vec3(1, 1.2f, 2), Quat.yaw(0.7f).times(Quat.pitch(-0.4f)));
        Plate p = ScreenArranger.arrange(List.of(monitor("a", 0, 0, 1920, 1080, true)), head, 1).get("a");
        Vec3 expected = head.position().plus(Quat.yaw(0.7f).rotate(new Vec3(0, 0, -ScreenArranger.DISTANCE)));
        assertEquals(0, p.pose().position().minus(expected).length(), 1e-4);
        Vec3 normal = p.pose().rotation().rotate(new Vec3(0, 0, 1));
        assertEquals(ScreenArranger.DISTANCE, normal.dot(head.position().minus(p.pose().position())), 1e-4);
    }

    @Test void neighboursKeepTheirSideAndDoNotOverlap() {
        Map<String, Plate> s = ScreenArranger.arrange(List.of(
                monitor("left", -2560, 0, 2560, 1440, false), monitor("main", 0, 0, 1920, 1080, true),
                monitor("right", 1920, 0, 1080, 1920, false)), Pose.IDENTITY, 1);
        Vec3 leftEdge = corner(s.get("left"), 1, 1), mainLeft = corner(s.get("main"), -1, 1);
        Vec3 mainRight = corner(s.get("main"), 1, 1), rightEdge = corner(s.get("right"), -1, 1);
        double[] bearing = {bearing(leftEdge), bearing(mainLeft), bearing(mainRight), bearing(rightEdge)};
        assertTrue(bearing[0] <= bearing[1] + 1e-4 && bearing[2] <= bearing[3] + 1e-4);
        assertTrue(bearing[1] - bearing[0] < 0.08 && bearing[3] - bearing[2] < 0.08, "gaps stay small");
        // Tops line up in Windows, so they line up here.
        assertEquals(mainLeft.y(), leftEdge.y(), 1e-4);
        assertEquals(mainLeft.y(), rightEdge.y(), 1e-4);
    }

    private static double bearing(Vec3 v) { return Math.atan2(v.x(), -v.z()); }

    @Test void monitorAboveIsAbove() {
        Map<String, Plate> s = ScreenArranger.arrange(List.of(
                monitor("main", 0, 0, 1920, 1080, true), monitor("top", 0, -1080, 1920, 1080, false)),
                Pose.IDENTITY, 1);
        assertEquals(corner(s.get("main"), 0, 1).y(), corner(s.get("top"), 0, -1).y(), 1e-4);
        assertTrue(s.get("top").pose().position().y() > s.get("main").pose().position().y());
    }

    @Test void manyMonitorsNeverMeetBehindTheUser() {
        List<Monitor> row = java.util.stream.IntStream.range(0, 6)
                .mapToObj(i -> monitor("m" + i, i * 3840, 0, 3840, 2160, i == 2)).toList();
        Map<String, Plate> s = ScreenArranger.arrange(row, Pose.IDENTITY, 2);
        float total = (float) s.values().stream().mapToDouble(Plate::width).sum();
        assertTrue(total / ScreenArranger.DISTANCE < Math.toRadians(221));
    }

    @Test void readsTheHostsLayoutMessage() {
        List<Monitor> m = Monitor.parseLayout(new JSONObject("""
                {"type":"layout","monitors":[{"id":3,"name":"DELL","x":-1080,"y":-200,"width":1080,"height":1920,
                "refresh_hz":59.94,"scale":1.25,"primary":false,"sunshine_port":48089,"new_field":1}]}"""));
        assertEquals(List.of(new Monitor("3", "DELL", -1080, -200, 1080, 1920, 59.94, false, 48089)), m);
    }
}
