package se.vrcu.core.net;

import static org.junit.jupiter.api.Assertions.*;

import java.util.List;
import java.util.concurrent.BlockingQueue;
import java.util.concurrent.LinkedBlockingQueue;
import java.util.concurrent.TimeUnit;
import mockwebserver3.MockResponse;
import mockwebserver3.MockWebServer;
import okhttp3.Response;
import okhttp3.WebSocket;
import okhttp3.WebSocketListener;
import okhttp3.tls.HandshakeCertificates;
import okhttp3.tls.HeldCertificate;
import org.json.JSONObject;
import org.junit.jupiter.api.*;
import se.vrcu.core.layout.Monitor;
import se.vrcu.core.net.HostSession.State;

/** Talks to a small stand-in for the host app over real TLS, following the shared interface. */
class ControlClientTest {
    private final HeldCertificate certificate = new HeldCertificate.Builder().commonName("host").build();
    private final MockWebServer host = new MockWebServer();
    private final BlockingQueue<JSONObject> received = new LinkedBlockingQueue<>();
    private final BlockingQueue<Object> events = new LinkedBlockingQueue<>();
    private volatile WebSocket client;
    private String fingerprint;

    @BeforeEach void start() throws Exception {
        host.useHttps(new HandshakeCertificates.Builder().heldCertificate(certificate).build().sslSocketFactory());
        fingerprint = PinnedTls.fingerprint(certificate.certificate());
        host.start();
        accept();
    }

    private void accept() {
        host.enqueue(new MockResponse.Builder().webSocketUpgrade(new WebSocketListener() {
            @Override public void onOpen(WebSocket ws, Response r) { client = ws; }
            @Override public void onMessage(WebSocket ws, String text) { received.add(new JSONObject(text)); }
            @Override public void onClosing(WebSocket ws, int code, String reason) { ws.close(1000, null); }
        }).build());
    }

    @AfterEach void stop() { host.close(); }

    private HostRoute.Endpoint endpoint() { return new HostRoute.Endpoint(host.getHostName(), host.getPort()); }

    private final HostSession.Listener listener = new HostSession.Listener() {
        @Override public void onPaired(ControlClient.Credentials c) { events.add(c); }
        @Override public void onLayout(List<Monitor> m) { events.add(m); }
        @Override public void onInputOwner(boolean headset) { events.add("owner " + headset); }
        @Override public void onSunshinePaired(int port, boolean ok, String m) { events.add(port + " " + ok); }
        @Override public void onLatency(int ms) { events.add("latency " + (ms >= 0 && ms < 1000)); }
        @Override public void onClosed(String code, String message) { events.add("closed " + code); }
        @Override public void onState(State s, String d) { events.add(s); }
        @Override public void onConnection(ControlClient c) { events.add(c == null ? "gone" : c); }
    };

    private JSONObject fromClient() throws InterruptedException {
        JSONObject m = received.poll(5, TimeUnit.SECONDS);
        assertNotNull(m, "the host got nothing");
        return m;
    }

    private Object event() throws InterruptedException {
        Object e = events.poll(5, TimeUnit.SECONDS);
        assertNotNull(e, "nothing happened");
        return e;
    }

    private static final String LAYOUT = """
            {"type":"layout","monitors":[{"id":"1","name":"A","x":0,"y":0,"width":1920,"height":1080,
            "refresh_hz":144,"scale":1,"primary":true,"sunshine_port":47989}]}""";

    @Test void pairsAndChecksTheCertificate() throws Exception {
        ControlClient.pair(endpoint(), "123456", "Quest 3", listener);
        JSONObject m = fromClient();
        assertEquals("pair", m.getString("type"));
        assertEquals("123456", m.getString("pin"));
        assertEquals("vr", m.getString("role"));
        client.send("{\"type\":\"paired\",\"token\":\"t0k\",\"cert_sha256\":\"" + fingerprint + "\"}");
        assertEquals(new ControlClient.Credentials("t0k", fingerprint), event());
    }

    @Test void refusesToPairThroughSomeoneInTheMiddle() throws Exception {
        ControlClient.pair(endpoint(), "123456", "Quest 3", listener);
        fromClient();
        client.send("{\"type\":\"paired\",\"token\":\"t0k\",\"cert_sha256\":\"" + "0".repeat(64) + "\"}");
        assertEquals("closed wrong_certificate", event());
    }

    @Test void aHostWithAnotherCertificateNeverSeesTheToken() throws Exception {
        ControlClient.connect(endpoint(), new ControlClient.Credentials("t0k", "ab".repeat(32)), listener);
        assertEquals("closed null", event());
        assertTrue(received.isEmpty());
    }

    @SuppressWarnings("unchecked")
    @Test void sendsInputInTheAgreedFormat() throws Exception {
        ControlClient c = ControlClient.connect(endpoint(), new ControlClient.Credentials("t0k", fingerprint), listener);
        JSONObject hello = fromClient();
        assertTrue(hello.similar(new JSONObject("{\"type\":\"hello\",\"token\":\"t0k\",\"role\":\"vr\",\"version\":0}")));
        c.key(0xE038, true);
        c.moveMouse(-3, 4);
        c.mouseButton("left", true);
        c.wheel(0, 120);
        c.sunshinePair(47989, "1234", "Quest 3");
        c.releaseAll();
        for (String expected : new String[] {
                "{\"type\":\"key\",\"scancode\":57400,\"down\":true}",
                "{\"type\":\"mouse_move_rel\",\"dx\":-3,\"dy\":4}",
                "{\"type\":\"mouse_button\",\"button\":\"left\",\"down\":true}",
                "{\"type\":\"wheel\",\"dx\":0,\"dy\":120}",
                "{\"type\":\"sunshine_pair\",\"sunshine_port\":47989,\"pin\":\"1234\",\"name\":\"Quest 3\"}",
                "{\"type\":\"release_all\"}"}) {
            JSONObject got = fromClient();
            assertTrue(got.similar(new JSONObject(expected)), got.toString());
        }
        client.send("{\"type\":\"input_owner\",\"role\":\"client\"}");
        client.send("{\"type\":\"sunshine_paired\",\"sunshine_port\":47989,\"ok\":true,\"message\":\"\"}");
        client.send("{\"type\":\"something_new\"}");
        client.send(LAYOUT);
        assertEquals("owner false", event());
        assertEquals("47989 true", event());
        assertEquals("1", ((List<Monitor>) event()).get(0).id());
        c.ping();
        client.send(fromClient().put("type", "pong").toString());
        assertEquals("latency true", event());
    }

    @Test void theSessionConnectsReconnectsAndStopsWhenUnpaired() throws Exception {
        HostSession session = new HostSession(port -> endpoint(), null, listener,
                r -> se.vrcu.core.power.HostProbe.Result.READY,
                (h, l) -> ControlClient.connect(h, new ControlClient.Credentials("t0k", fingerprint), l), 1000, 20);
        session.start();
        assertEquals(State.CHECKING, event());
        assertEquals(State.CONNECTING, event());
        fromClient();
        client.send(LAYOUT);
        assertEquals(State.CONNECTED, event());
        assertInstanceOf(ControlClient.class, event());
        assertInstanceOf(List.class, event());
        accept();
        client.close(1001, "restarting");
        assertEquals("gone", event());
        assertEquals(State.CHECKING, event());
        assertEquals(State.CONNECTING, event());
        JSONObject m;
        do m = fromClient(); while (!m.getString("type").equals("hello"));
        client.send("{\"type\":\"error\",\"code\":\"auth_failed\",\"message\":\"\"}");
        assertEquals("gone", event());
        assertEquals(State.NOT_PAIRED, event());
        session.stop();
    }
}
