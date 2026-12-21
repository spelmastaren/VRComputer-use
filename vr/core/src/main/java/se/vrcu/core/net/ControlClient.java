package se.vrcu.core.net;

import java.util.List;
import java.util.concurrent.atomic.AtomicBoolean;
import okhttp3.HttpUrl;
import okhttp3.OkHttpClient;
import okhttp3.Request;
import okhttp3.Response;
import okhttp3.WebSocket;
import okhttp3.WebSocketListener;
import org.json.JSONException;
import org.json.JSONObject;
import se.vrcu.core.input.InputSink;
import se.vrcu.core.layout.Monitor;

/**
 * One connection on the host's control channel, as the shared interface describes it. It is not
 * reused: after {@link Listener#onClosed} a new one is made.
 */
public final class ControlClient implements InputSink {
    public static final int PORT = 47800;
    private static final long SILENCE_NS = 5_000_000_000L;

    /** What pairing gives, and what every later connection needs. */
    public record Credentials(String token, String certificate) {}

    /** Called from network threads. */
    public interface Listener {
        default void onPaired(Credentials credentials) {}
        default void onLayout(List<Monitor> monitors) {}
        default void onPointerLocked(boolean locked) {}
        default void onInputOwner(boolean headset) {}
        default void onSunshinePaired(int port, boolean ok, String message) {}
        default void onLatency(int millis) {}
        /** @param code the host's error code, or null when the connection was lost */
        default void onClosed(String code, String message) {}
    }

    private final Listener listener;
    private final PinnedTls tls;
    private final OkHttpClient http;
    private final WebSocket socket;
    private final AtomicBoolean closed = new AtomicBoolean();
    private volatile String refused;
    private volatile long heardAt = System.nanoTime();

    public static ControlClient pair(HostRoute.Endpoint host, String pin, String deviceName, Listener listener) {
        return new ControlClient(host, null, message("pair").put("pin", pin).put("name", deviceName)
                .put("role", "vr"), listener);
    }

    public static ControlClient connect(HostRoute.Endpoint host, Credentials credentials, Listener listener) {
        return new ControlClient(host, credentials.certificate(), message("hello")
                .put("token", credentials.token()).put("role", "vr").put("version", 0), listener);
    }

    private ControlClient(HostRoute.Endpoint host, String certificate, JSONObject greeting, Listener listener) {
        this.listener = listener;
        tls = new PinnedTls(certificate);
        http = tls.client();
        HttpUrl url = new HttpUrl.Builder().scheme("https").host(host.address()).port(host.port()).build();
        socket = http.newWebSocket(new Request.Builder().url(url).build(), new WebSocketListener() {
            @Override public void onOpen(WebSocket ws, Response response) { ws.send(greeting.toString()); }
            @Override public void onMessage(WebSocket ws, String text) { receive(text); }
            @Override public void onClosing(WebSocket ws, int code, String reason) {
                ws.close(1000, null);
                finish(reason);
            }
            @Override public void onFailure(WebSocket ws, Throwable t, Response response) {
                finish(String.valueOf(t.getMessage()));
            }
        });
    }

    private void receive(String text) {
        heardAt = System.nanoTime();
        try {
            JSONObject m = new JSONObject(text);
            switch (m.getString("type")) {
                case "paired" -> {
                    String certificate = m.getString("cert_sha256").toLowerCase(java.util.Locale.ROOT);
                    if (!certificate.equals(tls.seen())) {
                        refused = "wrong_certificate";
                        close();
                    } else {
                        listener.onPaired(new Credentials(m.getString("token"), certificate));
                    }
                }
                case "layout" -> listener.onLayout(Monitor.parseLayout(m));
                case "pointer" -> listener.onPointerLocked(m.optBoolean("locked"));
                case "input_owner" -> listener.onInputOwner(m.getString("role").equals("vr"));
                case "sunshine_paired" -> listener.onSunshinePaired(m.getInt("sunshine_port"),
                        m.getBoolean("ok"), m.optString("message"));
                case "pong" -> listener.onLatency((int) (System.nanoTime() / 1_000_000 - m.getLong("t")));
                case "error" -> {
                    refused = m.getString("code");
                    // A single bad message is not worth dropping a working connection for.
                    if (!refused.equals("bad_message")) close();
                }
                default -> { }  // newer hosts may say more
            }
        } catch (JSONException e) {
            refused = "bad_message";
            close();
        }
    }

    public void close() {
        socket.close(1000, null);
        finish("");
    }

    private void finish(String message) {
        if (!closed.compareAndSet(false, true)) return;
        http.dispatcher().executorService().shutdown();
        listener.onClosed(refused, message);
    }

    /**
     * Belongs once a second. A network change leaves the connection open but silent, and this is what
     * notices. The host does the same from its side.
     */
    public void ping() {
        if (System.nanoTime() - heardAt > SILENCE_NS) {
            socket.cancel();
            finish("");
            return;
        }
        send(message("ping").put("t", System.nanoTime() / 1_000_000));
    }

    /** The host types this PIN into the Sunshine instance, so the user never sees it. */
    public void sunshinePair(int port, String pin, String deviceName) {
        send(message("sunshine_pair").put("sunshine_port", port).put("pin", pin).put("name", deviceName));
    }

    public void releaseAll() { send(message("release_all")); }

    @Override public void key(int scancode, boolean down) {
        send(message("key").put("scancode", scancode).put("down", down));
    }

    @Override public void moveMouse(int dx, int dy) {
        send(message("mouse_move_rel").put("dx", dx).put("dy", dy));
    }

    @Override public void mouseButton(String button, boolean down) {
        send(message("mouse_button").put("button", button).put("down", down));
    }

    @Override public void wheel(int dx, int dy) { send(message("wheel").put("dx", dx).put("dy", dy)); }

    private void send(JSONObject message) { socket.send(message.toString()); }

    /** JSONObject.put only throws for a null key or a number that is not finite. */
    private static Message message(String type) { return new Message().put("type", type); }

    private static final class Message extends JSONObject {
        @Override public Message put(String key, Object value) {
            try {
                super.put(key, value);
            } catch (JSONException e) {
                throw new IllegalArgumentException(e);
            }
            return this;
        }
        @Override public Message put(String key, int value) { return put(key, (Object) value); }
        @Override public Message put(String key, long value) { return put(key, (Object) value); }
        @Override public Message put(String key, boolean value) { return put(key, (Object) value); }
    }
}
