package se.vrcu.vr;

import android.app.Activity;
import android.app.AlertDialog;
import android.content.Intent;
import android.os.Build;
import android.os.Bundle;
import android.text.InputType;
import android.view.View;
import android.widget.Button;
import android.widget.EditText;
import android.widget.LinearLayout;
import android.widget.ScrollView;
import android.widget.TextView;
import java.io.IOException;
import java.util.List;
import java.util.concurrent.ExecutorService;
import java.util.concurrent.Executors;
import se.vrcu.core.net.ControlClient;
import se.vrcu.core.net.HostRoute;
import se.vrcu.core.power.SwitchBot;

/** Settings in a flat window: which computer, which SwitchBot, and how much of the network to use. */
public final class SetupActivity extends Activity {
    private final ExecutorService work = Executors.newSingleThreadExecutor();
    private Settings settings;
    private LinearLayout page;
    private TextView hostStatus, botStatus;
    private Button enter;

    @Override protected void onCreate(Bundle saved) {
        super.onCreate(saved);
        settings = new Settings(this);
        page = new LinearLayout(this);
        page.setOrientation(LinearLayout.VERTICAL);
        int margin = dp(32);
        page.setPadding(margin, margin, margin, margin);
        ScrollView scroll = new ScrollView(this);
        scroll.addView(page);
        setContentView(scroll);

        String error = getIntent().getStringExtra(RoomActivity.ERROR);
        if (error != null) text("Rummet kunde inte öppnas: " + error, 18);
        enter = button("Öppna skärmarna", v -> openRoom());

        text("Datorn", 24);
        EditText address = field("Datorns adress", settings.address(), false);
        EditText pin = field("PIN som värdappen visar", "", false);
        pin.setInputType(InputType.TYPE_CLASS_NUMBER);
        button("Parkoppla", v -> pair(address.getText().toString().trim(), pin.getText().toString().trim()));
        button("Byt bara adress", v -> {
            settings.setAddress(address.getText().toString().trim());
            hostStatus.setText("Adressen är sparad.");
        });
        hostStatus = text("", 16);

        text("Startknappen (SwitchBot)", 24);
        text("I SwitchBot-appen: Profil, Inställningar, Om, tryck tio gånger på appversionen och öppna "
                + "Utvecklaralternativ. Boten behöver en SwitchBot-hubb.", 16);
        EditText token = field("Token", "", true);
        EditText secret = field("Hemlig nyckel", "", true);
        button("Spara och välj Bot", v -> findBots(new SwitchBot.Account(
                token.getText().toString().trim(), secret.getText().toString().trim())));
        botStatus = text(settings.botId() == null ? "Ingen Bot är vald." : "Vald Bot: " + settings.botName(), 16);

        text("Nätverk", 24);
        EditText speed = field("Högsta hastighet i Mbit/s", String.valueOf(settings.megabits()), false);
        speed.setInputType(InputType.TYPE_CLASS_NUMBER);
        button("Spara hastighet", v -> {
            try {
                settings.setMegabits(Math.max(5, Math.min(500, Integer.parseInt(speed.getText().toString()))));
            } catch (NumberFormatException e) {
                // left empty, so the old value stays
            }
            speed.setText(String.valueOf(settings.megabits()));
        });
        showPaired();
    }

    @Override protected void onDestroy() {
        work.shutdownNow();
        super.onDestroy();
    }

    private void openRoom() {
        // Without the category the headset opens the room as one more flat window.
        startActivity(new Intent(this, RoomActivity.class).addCategory("com.oculus.intent.category.VR")
                .addFlags(Intent.FLAG_ACTIVITY_NEW_TASK));
        finish();
    }

    private void showPaired() {
        boolean paired = settings.credentials() != null;
        enter.setEnabled(paired);
        hostStatus.setText(paired ? "Parkopplad." : "Inte parkopplad än.");
    }

    private void pair(String address, String pin) {
        if (address.isEmpty() || pin.isEmpty()) {
            hostStatus.setText("Fyll i både adress och PIN.");
            return;
        }
        hostStatus.setText("Parkopplar …");
        work.execute(() -> {
            try {
                HostRoute.Endpoint host = HostRoute.direct(address).resolve(ControlClient.PORT);
                ControlClient[] client = new ControlClient[1];
                client[0] = ControlClient.pair(host, pin, Build.MODEL, new ControlClient.Listener() {
                    private boolean paired;

                    @Override public void onPaired(ControlClient.Credentials credentials) {
                        paired = true;
                        settings.setHost(address, credentials);
                        runOnUiThread(SetupActivity.this::showPaired);
                        client[0].close();
                    }

                    @Override public void onClosed(String code, String message) {
                        if (!paired) runOnUiThread(() -> hostStatus.setText(explain(code)));
                    }
                });
            } catch (IOException | IllegalArgumentException e) {
                runOnUiThread(() -> hostStatus.setText("Adressen går inte att använda."));
            }
        });
    }

    private static String explain(String code) {
        if (code == null) return "Datorn svarar inte. Kolla adressen och att värdappen är igång.";
        return switch (code) {
            case "bad_pin" -> "Fel PIN.";
            case "pin_expired" -> "PIN-koden har gått ut. Visa en ny i värdappen.";
            case "too_many_attempts" -> "För många försök. Visa en ny PIN i värdappen.";
            case "wrong_certificate" -> "Datorns certifikat stämmer inte. Något ligger emellan, så inget sparades.";
            default -> "Parkopplingen misslyckades (" + code + ").";
        };
    }

    private void findBots(SwitchBot.Account account) {
        botStatus.setText("Hämtar …");
        work.execute(() -> {
            try {
                List<SwitchBot.Bot> bots = new SwitchBot(account).bots();
                settings.setSwitchBot(account);
                runOnUiThread(() -> choose(bots));
            } catch (IOException e) {
                runOnUiThread(() -> botStatus.setText(e.getMessage()));
            }
        });
    }

    private void choose(List<SwitchBot.Bot> bots) {
        if (isFinishing()) return;
        if (bots.isEmpty()) {
            botStatus.setText("Kontot har ingen Bot. Den måste vara kopplad till en hubb med molntjänst på.");
            return;
        }
        String[] names = bots.stream().map(SwitchBot.Bot::name).toArray(String[]::new);
        new AlertDialog.Builder(this).setTitle("Vilken Bot startar datorn?").setItems(names, (d, i) -> {
            settings.setBot(bots.get(i));
            botStatus.setText("Vald Bot: " + bots.get(i).name());
        }).show();
        botStatus.setText("");
    }

    // Small building blocks

    private int dp(int n) { return Math.round(n * getResources().getDisplayMetrics().density); }

    private TextView text(String s, int size) {
        TextView v = new TextView(this);
        v.setText(s);
        v.setTextSize(size);
        v.setPadding(0, dp(size > 20 ? 24 : 6), 0, dp(6));
        page.addView(v);
        return v;
    }

    private EditText field(String label, String value, boolean hidden) {
        text(label, 16);
        EditText v = new EditText(this);
        v.setSingleLine(true);
        v.setContentDescription(label);
        v.setInputType(hidden ? InputType.TYPE_CLASS_TEXT | InputType.TYPE_TEXT_VARIATION_PASSWORD
                : InputType.TYPE_CLASS_TEXT | InputType.TYPE_TEXT_VARIATION_URI);
        v.setText(value);
        page.addView(v);
        return v;
    }

    private Button button(String label, View.OnClickListener action) {
        Button v = new Button(this);
        v.setText(label);
        v.setAllCaps(false);
        v.setOnClickListener(action);
        page.addView(v);
        return v;
    }
}
