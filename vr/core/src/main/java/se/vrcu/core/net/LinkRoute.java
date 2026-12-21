package se.vrcu.core.net;

import java.io.IOException;
import org.json.JSONArray;
import org.json.JSONException;
import org.json.JSONObject;

/**
 * Reaches the host through the shared connection library, which opens the host's ports on the
 * headset itself. The host is known by its key, so either side may change address at any time.
 */
public final class LinkRoute implements HostRoute {
    /** Sends one JSON command to the running library and returns its JSON answer. */
    public interface Link { String command(String json) throws IOException; }

    /** What pairing gave. */
    public record Paired(String hostId, String hostName, ControlClient.Credentials credentials) {}

    private static final String HERE = "127.0.0.1";
    /** What Moonlight uses, counted from the Sunshine instance's base port. */
    private static final int[] STREAM_TCP = {-5, 0, 21}, STREAM_UDP = {9, 10, 11};

    private final Link link;
    private final String hostId;

    public LinkRoute(Link link, String hostId) {
        this.link = link;
        this.hostId = hostId;
    }

    @Override public Presence presence() {
        try {
            JSONArray hosts = new JSONArray(link.command("{\"cmd\":\"status\"}"));
            for (int i = 0; i < hosts.length(); i++) {
                JSONObject host = hosts.getJSONObject(i);
                if (!host.getString("id").equals(hostId)) continue;
                return switch (host.getString("presence")) {
                    case "online" -> Presence.ONLINE;
                    case "offline" -> Presence.OFFLINE;
                    default -> Presence.UNKNOWN;
                };
            }
        } catch (IOException | JSONException e) {
            // Whatever went wrong went wrong in the headset.
        }
        return Presence.UNKNOWN;
    }

    @Override public Endpoint resolve(int hostPort) throws IOException {
        if (hostPort == ControlClient.PORT) {
            forward("tcp", hostPort);
        } else {
            for (int offset : STREAM_TCP) forward("tcp", hostPort + offset);
            for (int offset : STREAM_UDP) forward("udp", hostPort + offset);
        }
        return new Endpoint(HERE, hostPort);
    }

    /** Asking again for a port that is already open does nothing. */
    private void forward(String protocol, int port) throws IOException {
        try {
            checked(link.command(new JSONObject().put("cmd", "forward").put("peer", hostId)
                    .put("proto", protocol).put("port", port).toString()));
        } catch (JSONException e) {
            throw new IOException("unexpected answer from the connection library", e);
        }
    }

    @Override public void hurry() {
        try {
            link.command("{\"cmd\":\"network_changed\"}");
        } catch (IOException e) {
            // The library keeps trying by itself, only not as soon.
        }
    }

    /** @param answer what the library's pair call returned */
    public static Paired paired(String answer) throws IOException {
        try {
            JSONObject host = new JSONObject(checked(answer));
            JSONObject extra = host.getJSONObject("extra");
            return new Paired(host.getString("id"), host.optString("name"), new ControlClient.Credentials(
                    extra.getString("token"), extra.getString("cert_sha256")));
        } catch (JSONException e) {
            throw new IOException("the host sent no key for its control channel", e);
        }
    }

    private static String checked(String answer) throws IOException, JSONException {
        if (answer.startsWith("{")) {
            String error = new JSONObject(answer).optString("error");
            if (!error.isEmpty()) throw new IOException(error);
        }
        return answer;
    }
}
