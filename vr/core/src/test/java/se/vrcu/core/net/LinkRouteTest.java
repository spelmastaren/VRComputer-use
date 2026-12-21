package se.vrcu.core.net;

import static org.junit.jupiter.api.Assertions.*;

import java.io.IOException;
import java.util.ArrayList;
import java.util.List;
import org.json.JSONObject;
import org.junit.jupiter.api.Test;
import se.vrcu.core.net.HostRoute.Presence;

class LinkRouteTest {
    private final List<JSONObject> asked = new ArrayList<>();
    private String answer = "null";
    private final LinkRoute route = new LinkRoute(json -> {
        asked.add(new JSONObject(json));
        if (answer == null) throw new IOException("not running");
        return answer;
    }, "abc");

    private Presence when(String status) {
        answer = status;
        return route.presence();
    }

    @Test void onlyAClearAnswerAboutThisHostCounts() {
        assertEquals(Presence.ONLINE, when("[{\"id\":\"x\",\"presence\":\"offline\"},{\"id\":\"abc\",\"presence\":\"online\"}]"));
        assertEquals(Presence.OFFLINE, when("[{\"id\":\"abc\",\"presence\":\"offline\"}]"));
        assertEquals(Presence.UNKNOWN, when("[{\"id\":\"abc\",\"presence\":\"unknown\"}]"));
        assertEquals(Presence.UNKNOWN, when("[{\"id\":\"x\",\"presence\":\"offline\"}]"));
        assertEquals(Presence.UNKNOWN, when("{\"error\":\"not running\"}"));
        assertEquals(Presence.UNKNOWN, when(null));
    }

    @Test void opensEveryPortMoonlightNeedsAndNotTheAdminPage() throws Exception {
        assertEquals(new HostRoute.Endpoint("127.0.0.1", 48100), route.resolve(48100));
        assertEquals(List.of("tcp 48095", "tcp 48100", "tcp 48121", "udp 48109", "udp 48110", "udp 48111"),
                asked.stream().map(a -> a.getString("proto") + " " + a.getInt("port")).toList());
        assertTrue(asked.stream().allMatch(a -> a.getString("peer").equals("abc")));
    }

    @Test void theControlChannelIsOnePort() throws Exception {
        route.resolve(ControlClient.PORT);
        assertEquals(1, asked.size());
    }

    @Test void saysWhyAPortCannotBeOpened() {
        answer = "{\"error\":\"address in use\"}";
        assertEquals("address in use", assertThrows(IOException.class, () -> route.resolve(47800)).getMessage());
    }

    @Test void readsWhatPairingGives() throws Exception {
        assertEquals(new LinkRoute.Paired("abc", "Speldatorn", new ControlClient.Credentials("t", "ff")),
                LinkRoute.paired("{\"id\":\"abc\",\"name\":\"Speldatorn\",\"extra\":{\"token\":\"t\",\"cert_sha256\":\"ff\"}}"));
        assertEquals("wrong PIN", assertThrows(IOException.class,
                () -> LinkRoute.paired("{\"error\":\"wrong PIN\"}")).getMessage());
        assertThrows(IOException.class, () -> LinkRoute.paired("{\"id\":\"abc\",\"name\":\"A\",\"extra\":null}"));
    }
}
