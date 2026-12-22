package se.vrcu.core.power;

import static org.junit.jupiter.api.Assertions.*;

import java.io.IOException;
import java.util.List;
import mockwebserver3.MockResponse;
import mockwebserver3.MockWebServer;
import mockwebserver3.RecordedRequest;
import org.json.JSONObject;
import org.junit.jupiter.api.*;

class SwitchBotTest {
    private final MockWebServer cloud = new MockWebServer();
    private SwitchBot bot;

    @BeforeEach void start() throws IOException {
        cloud.start();
        bot = new SwitchBot(new SwitchBot.Account("token", "secret"), cloud.url("/"));
    }

    @AfterEach void stop() { cloud.close(); }

    private void answer(String body) { cloud.enqueue(new MockResponse.Builder().body(body).build()); }

    /** Expected value computed with: printf 'token1700000000000abc' | openssl dgst -sha256 -hmac secret -binary | base64 */
    @Test void signsLikeTheDocumentation() {
        assertEquals("zdLqRdas/ObFnEAYNhc71a9Ch3RWNRvlnu93YRRF+Bw=", SwitchBot.sign(new SwitchBot.Account("token", "secret"), "1700000000000", "abc"));
    }

    @Test void pressSendsOneSignedCommand() throws Exception {
        answer("{\"statusCode\":100,\"body\":{},\"message\":\"success\"}");
        bot.press("AB12");
        RecordedRequest r = cloud.takeRequest();
        assertEquals("/v1.1/devices/AB12/commands", r.getUrl().encodedPath());
        assertEquals("POST", r.getMethod());
        JSONObject body = new JSONObject(r.getBody().utf8());
        assertEquals("press", body.getString("command"));
        assertEquals("command", body.getString("commandType"));
        assertEquals("default", body.getString("parameter"));
        assertEquals("token", r.getHeaders().get("Authorization"));
        assertEquals(SwitchBot.sign(new SwitchBot.Account("token", "secret"),
                r.getHeaders().get("t"), r.getHeaders().get("nonce")), r.getHeaders().get("sign"));
        assertEquals(1, cloud.getRequestCount());
    }

    @Test void failureIsReportedAndNotRetried() {
        answer("{\"statusCode\":161,\"message\":\"device offline\"}");
        IOException e = assertThrows(IOException.class, () -> bot.press("AB12"));
        assertTrue(e.getMessage().contains("batteriet"));
        cloud.enqueue(new MockResponse.Builder().code(401).body("{\"message\":\"Unauthorized\"}").build());
        assertThrows(IOException.class, () -> bot.press("AB12"));
        assertEquals(2, cloud.getRequestCount());
    }

    @Test void listsOnlyBots() throws IOException {
        answer("""
                {"statusCode":100,"body":{"deviceList":[
                {"deviceId":"H1","deviceName":"Hub","deviceType":"Hub Mini"},
                {"deviceId":"B1","deviceName":"Datorn","deviceType":"Bot"}],"infraredRemoteList":[]}}""");
        assertEquals(List.of(new SwitchBot.Bot("B1", "Datorn")), bot.bots());
    }
}
