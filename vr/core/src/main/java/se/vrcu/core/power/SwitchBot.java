package se.vrcu.core.power;

import java.io.IOException;
import java.nio.charset.StandardCharsets;
import java.security.GeneralSecurityException;
import java.util.ArrayList;
import java.util.Base64;
import java.util.List;
import java.util.UUID;
import java.util.concurrent.TimeUnit;
import javax.crypto.Mac;
import javax.crypto.spec.SecretKeySpec;
import okhttp3.HttpUrl;
import okhttp3.MediaType;
import okhttp3.OkHttpClient;
import okhttp3.Request;
import okhttp3.RequestBody;
import okhttp3.Response;
import org.json.JSONArray;
import org.json.JSONException;
import org.json.JSONObject;

/** SwitchBot's cloud API, version 1.1. The Bot needs a SwitchBot Hub and cloud service turned on. */
public final class SwitchBot {
    public record Account(String token, String secret) {}
    public record Bot(String id, String name) {}

    private static final HttpUrl CLOUD = HttpUrl.get("https://api.switch-bot.com/");

    /** Never retried by itself, since a second press can turn the computer off again. */
    private final OkHttpClient http = new OkHttpClient.Builder()
            .retryOnConnectionFailure(false).callTimeout(15, TimeUnit.SECONDS).build();
    private final HttpUrl server;
    private final Account account;

    public SwitchBot(Account account) { this(account, CLOUD); }

    SwitchBot(Account account, HttpUrl server) {
        this.account = account;
        this.server = server;
    }

    public List<Bot> bots() throws IOException {
        JSONObject body = call(new Request.Builder().url(server.resolve("/v1.1/devices"))).optJSONObject("body");
        JSONArray devices = body == null ? null : body.optJSONArray("deviceList");
        List<Bot> bots = new ArrayList<>();
        for (int i = 0; devices != null && i < devices.length(); i++) {
            JSONObject d = devices.optJSONObject(i);
            if (d != null && d.optString("deviceType").equals("Bot")) {
                bots.add(new Bot(d.optString("deviceId"), d.optString("deviceName")));
            }
        }
        return bots;
    }

    public void press(String botId) throws IOException {
        HttpUrl url = server.newBuilder().addPathSegments("v1.1/devices").addPathSegment(botId)
                .addPathSegment("commands").build();
        call(new Request.Builder().url(url).post(RequestBody.create(
                "{\"command\":\"press\",\"parameter\":\"default\",\"commandType\":\"command\"}",
                MediaType.get("application/json"))));
    }

    private JSONObject call(Request.Builder request) throws IOException {
        String t = Long.toString(System.currentTimeMillis()), nonce = UUID.randomUUID().toString();
        request.header("Authorization", account.token()).header("t", t).header("nonce", nonce)
                .header("sign", sign(account, t, nonce));
        try (Response response = http.newCall(request.build()).execute()) {
            if (response.code() == 401) throw new IOException("SwitchBot godkänner inte token och hemlighet.");
            if (!response.isSuccessful()) throw new IOException("SwitchBot svarade med fel " + response.code() + ".");
            JSONObject json = new JSONObject(response.body().string());
            int status = json.optInt("statusCode");
            if (status != 100) throw new IOException(explain(status, json.optString("message")));
            return json;
        } catch (JSONException e) {
            throw new IOException("SwitchBot gav ett svar som inte gick att läsa.", e);
        }
    }

    private static String explain(int status, String message) {
        return switch (status) {
            case 161 -> "Boten är inte ansluten. Kolla batteriet och avståndet till hubben.";
            case 171 -> "SwitchBot-hubben är inte ansluten.";
            default -> "SwitchBot svarade med fel " + status + ": " + message;
        };
    }

    static String sign(Account account, String t, String nonce) {
        try {
            Mac mac = Mac.getInstance("HmacSHA256");
            mac.init(new SecretKeySpec(account.secret().getBytes(StandardCharsets.UTF_8), "HmacSHA256"));
            byte[] signed = mac.doFinal((account.token() + t + nonce).getBytes(StandardCharsets.UTF_8));
            return Base64.getEncoder().encodeToString(signed);
        } catch (GeneralSecurityException e) {
            throw new IllegalStateException(e);
        }
    }
}
