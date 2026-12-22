package se.vrcu.core.net;

import static org.junit.jupiter.api.Assertions.*;

import java.io.IOException;
import java.util.ArrayList;
import java.util.List;
import org.json.JSONObject;
import org.junit.jupiter.api.Test;
import se.vrcu.core.net.HostRoute.Reach;

class LinkRouteTest {
    private final List<JSONObject> asked = new ArrayList<>();
    private String answer = "null";
    private final LinkRoute route = new LinkRoute(json -> {
        asked.add(new JSONObject(json));
        if (answer == null) throw new IOException("not running");
        return answer;
    }, "abc");

    private Reach when(String status) {
        answer = status;
        return route.reach();
    }

    private static String host(String id, boolean connected, String presence, String problem) {
        return "[{\"id\":\"x\",\"connected\":true,\"presence\":\"online\",\"problem\":null},{\"id\":\"" + id
                + "\",\"connected\":" + connected + ",\"presence\":\"" + presence + "\",\"problem\":" + problem + "}]";
    }

    @Test void onlyAClearAnswerAboutThisHostCounts() {
        assertEquals(Reach.CONNECTED, when(host("abc", true, "online", "null")));
        assertEquals(Reach.OFFLINE, when(host("abc", false, "offline", "null")));
        assertEquals(Reach.UNKNOWN, when(host("abc", false, "online", "null")));
        assertEquals(Reach.UNKNOWN, when(host("abc", false, "unknown", "null")));
        assertEquals(Reach.UNKNOWN, when(host("y", false, "offline", "null")));
        assertEquals(Reach.NO_DIRECT_PATH, when(host("abc", false, "online", "\"no_direct_path\"")));
        assertEquals(Reach.UDP_BLOCKED, when(host("abc", false, "unknown", "\"udp_blocked\"")));
        assertEquals(Reach.NOT_PAIRED, when(host("abc", false, "online", "\"not_paired\"")));
        assertEquals(Reach.NO_SERVER, when(host("abc", false, "unknown", "\"no_server\"")));
        assertEquals(Reach.UNKNOWN, when("{\"error\":\"not running\"}"));
        assertEquals(Reach.UNKNOWN, when(null));
    }

    @Test void opensEveryPortMoonlightNeedsAndNotTheAdminPage() throws Exception {
        assertEquals(new HostRoute.Endpoint("127.0.0.1", 48100), route.resolve(48100));
        assertEquals(List.of("tcp 48095", "tcp 48100", "tcp 48121", "udp 48109", "udp 48110", "udp 48111"),
                asked.stream().map(a -> a.getString("proto") + " " + a.getInt("port")).toList());
        assertTrue(asked.stream().allMatch(a -> a.getString("peer").equals("abc")));
    }

    @Test void theControlChannelLetsTheHostReachSteamVrsAppFirst() throws Exception {
        route.resolve(ControlClient.PORT);
        assertEquals(List.of("expose 9943", "expose 9944", "forward 47800"),
                asked.stream().map(a -> a.getString("cmd") + " " + a.getInt("port")).toList());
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
