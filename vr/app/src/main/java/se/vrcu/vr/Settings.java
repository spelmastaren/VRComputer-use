package se.vrcu.vr;

import android.content.Context;
import android.content.SharedPreferences;
import android.security.keystore.KeyGenParameterSpec;
import android.security.keystore.KeyProperties;
import android.util.Base64;
import java.io.ByteArrayInputStream;
import java.nio.charset.StandardCharsets;
import java.security.GeneralSecurityException;
import java.security.KeyStore;
import java.security.cert.CertificateFactory;
import java.security.cert.X509Certificate;
import javax.crypto.Cipher;
import javax.crypto.KeyGenerator;
import javax.crypto.SecretKey;
import javax.crypto.spec.GCMParameterSpec;
import se.vrcu.core.math.Pose;
import se.vrcu.core.math.Quat;
import se.vrcu.core.math.Vec3;
import se.vrcu.core.net.ControlClient;
import se.vrcu.core.net.LinkRoute;
import se.vrcu.core.power.SwitchBot;

/** What the user has set up. Tokens are encrypted with a key that never leaves the headset. */
public final class Settings {
    private static final String KEY = "vrcu-secrets", CIPHER = "AES/GCM/NoPadding";
    private static final int DEFAULT_MBPS = 100;

    private final SharedPreferences store;

    public Settings(Context context) { store = context.getSharedPreferences("settings", Context.MODE_PRIVATE); }

    // The host

    /** The user's own server, which helps the headset find the computer from any network. */
    public String server() { return store.getString("server", ""); }

    /** Which computer, or null before the first pairing. */
    public String hostId() { return store.getString("host_id", null); }

    public boolean paired() { return hostId() != null && credentials() != null; }

    public ControlClient.Credentials credentials() {
        String token = secret("host_token"), certificate = store.getString("host_certificate", null);
        return token == null || certificate == null ? null : new ControlClient.Credentials(token, certificate);
    }

    /** A newly paired host may be another computer, so what was known about the old one goes. */
    public void setHost(String server, LinkRoute.Paired host) {
        SharedPreferences.Editor edit = store.edit();
        for (String key : store.getAll().keySet()) if (key.startsWith("sunshine_")) edit.remove(key);
        edit.putString("server", server).putString("host_id", host.hostId()).putString("host_name", host.hostName())
                .putString("host_certificate", host.credentials().certificate()).apply();
        setSecret("host_token", host.credentials().token());
    }

    public String hostName() { return store.getString("host_name", ""); }

    public X509Certificate sunshineCertificate(int port) {
        String saved = store.getString("sunshine_" + port, null);
        if (saved == null) return null;
        try {
            return (X509Certificate) CertificateFactory.getInstance("X.509")
                    .generateCertificate(new ByteArrayInputStream(Base64.decode(saved, Base64.NO_WRAP)));
        } catch (GeneralSecurityException e) {
            return null;
        }
    }

    public void setSunshineCertificate(int port, X509Certificate certificate) throws GeneralSecurityException {
        store.edit().putString("sunshine_" + port,
                Base64.encodeToString(certificate.getEncoded(), Base64.NO_WRAP)).apply();
    }

    public int megabits() { return store.getInt("megabits", DEFAULT_MBPS); }
    public void setMegabits(int megabits) { store.edit().putInt("megabits", megabits).apply(); }

    // The start button

    public SwitchBot.Account switchBot() {
        String token = secret("switchbot_token"), secret = secret("switchbot_secret");
        return token == null || secret == null ? null : new SwitchBot.Account(token, secret);
    }

    public void setSwitchBot(SwitchBot.Account account) {
        setSecret("switchbot_token", account.token());
        setSecret("switchbot_secret", account.secret());
    }

    public String botId() { return store.getString("bot_id", null); }
    public String botName() { return store.getString("bot_name", ""); }

    public void setBot(SwitchBot.Bot bot) {
        store.edit().putString("bot_id", bot.id()).putString("bot_name", bot.name()).apply();
    }

    // The room

    public boolean flag(String name, boolean otherwise) { return store.getBoolean(name, otherwise); }
    public void setFlag(String name, boolean value) { store.edit().putBoolean(name, value).apply(); }
    public float zoom() { return store.getFloat("zoom", 1); }
    public void setZoom(float zoom) { store.edit().putFloat("zoom", zoom).apply(); }

    public Pose table() {
        if (!store.contains("table_yaw")) return null;
        return new Pose(new Vec3(store.getFloat("table_x", 0), store.getFloat("table_y", 0),
                store.getFloat("table_z", 0)), Quat.yaw(store.getFloat("table_yaw", 0)));
    }

    public void setTable(Pose table) {
        store.edit().putFloat("table_x", table.position().x()).putFloat("table_y", table.position().y())
                .putFloat("table_z", table.position().z()).putFloat("table_yaw", table.rotation().yaw()).apply();
    }

    // Encryption

    private void setSecret(String name, String value) {
        try {
            Cipher cipher = Cipher.getInstance(CIPHER);
            cipher.init(Cipher.ENCRYPT_MODE, key());
            String saved = Base64.encodeToString(cipher.getIV(), Base64.NO_WRAP) + ":"
                    + Base64.encodeToString(cipher.doFinal(value.getBytes(StandardCharsets.UTF_8)), Base64.NO_WRAP);
            store.edit().putString(name, saved).apply();
        } catch (GeneralSecurityException | java.io.IOException e) {
            throw new IllegalStateException("cannot store a secret", e);
        }
    }

    private String secret(String name) {
        String saved = store.getString(name, null);
        if (saved == null) return null;
        try {
            String[] parts = saved.split(":");
            Cipher cipher = Cipher.getInstance(CIPHER);
            cipher.init(Cipher.DECRYPT_MODE, key(),
                    new GCMParameterSpec(128, Base64.decode(parts[0], Base64.NO_WRAP)));
            return new String(cipher.doFinal(Base64.decode(parts[1], Base64.NO_WRAP)), StandardCharsets.UTF_8);
        } catch (GeneralSecurityException | java.io.IOException e) {
            return null;  // the key is gone, so the user has to enter it again
        }
    }

    private static SecretKey key() throws GeneralSecurityException, java.io.IOException {
        KeyStore keys = KeyStore.getInstance("AndroidKeyStore");
        keys.load(null);
        SecretKey existing = (SecretKey) keys.getKey(KEY, null);
        if (existing != null) return existing;
        KeyGenerator generator = KeyGenerator.getInstance(KeyProperties.KEY_ALGORITHM_AES, "AndroidKeyStore");
        generator.init(new KeyGenParameterSpec.Builder(KEY,
                KeyProperties.PURPOSE_ENCRYPT | KeyProperties.PURPOSE_DECRYPT)
                .setBlockModes(KeyProperties.BLOCK_MODE_GCM)
                .setEncryptionPaddings(KeyProperties.ENCRYPTION_PADDING_NONE).build());
        return generator.generateKey();
    }
}
