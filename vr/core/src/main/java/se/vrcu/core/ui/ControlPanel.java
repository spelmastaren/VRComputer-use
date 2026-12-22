package se.vrcu.core.ui;

import java.util.ArrayList;
import java.util.List;
import se.vrcu.core.net.HostSession.State;

/** What the floating panel says and which buttons it has. Positions are metres from its top left. */
public record ControlPanel(String title, String text, List<Button> buttons, float width, float height) {
    public enum Action { START, CONFIRM_START, CANCEL_START, RETRY, PLACE_ON_TABLE, CENTRE_SCREENS, LARGER,
        SMALLER, KEYBOARD, TRACKPAD, ROOM, STEAMVR, MENU, QUIT }

    public record Button(Action action, String label, float x, float y, float w, float h) {
        boolean contains(float u, float v) { return u >= x && v >= y && u < x + w && v < y + h; }
    }

    /**
     * @param open         the user has opened the menu. Until the host is connected it is always open.
     * @param forceKeyboard the virtual keyboard stays although a real one is connected
     */
    public record Input(State state, String detail, int latencyMs, boolean clientInControl, boolean open,
                        boolean canStart, boolean placing, boolean handsSeen, boolean forceKeyboard,
                        boolean forceTrackpad, boolean room) {}

    private static final float WIDTH = 0.42f, MARGIN = 0.01f, TEXT = 0.062f, ROW = 0.036f, GAP = 0.006f;

    public static ControlPanel build(Input in) {
        boolean connected = in.state() == State.CONNECTED;
        if (connected && !in.open() && !in.placing()) {
            String latency = in.latencyMs() >= 0 ? "Meny  ·  " + in.latencyMs() + " ms" : "Meny";
            return new ControlPanel("", "", List.of(new Button(Action.MENU, latency, 0, 0, 0.13f, 0.034f)),
                    0.13f, 0.034f);
        }
        List<List<Button>> rows = new ArrayList<>();
        rows.add(switch (in.state()) {
            case LOOKS_OFF -> in.canStart()
                    ? row(Action.START, "Starta datorn", Action.RETRY, "Försök igen")
                    : row(Action.RETRY, "Försök igen");
            case CONFIRM_START -> row(Action.CONFIRM_START, "Ja, starta datorn", Action.CANCEL_START, "Avbryt");
            case START_TIMED_OUT, CANNOT_TELL, NO_SERVER, UDP_BLOCKED, NO_DIRECT_PATH -> row(Action.RETRY, "Försök igen");
            case CONNECTED -> row(Action.STEAMVR, "Gå in i SteamVR", Action.MENU, "Stäng menyn");
            default -> List.of();
        });
        rows.add(row(Action.PLACE_ON_TABLE, "Lägg på bordet", Action.CENTRE_SCREENS, "Centrera skärmar",
                Action.LARGER, "Större", Action.SMALLER, "Mindre"));
        rows.add(row(Action.KEYBOARD, "Tangentbord: " + (in.forceKeyboard() ? "alltid" : "auto"),
                Action.TRACKPAD, "Styrplatta: " + (in.forceTrackpad() ? "alltid" : "auto"),
                Action.ROOM, in.room() ? "Dölj rummet" : "Visa rummet", Action.QUIT, "Avsluta"));

        List<Button> buttons = new ArrayList<>();
        float y = MARGIN + TEXT;
        for (List<Button> row : rows) {
            if (row.isEmpty()) continue;
            float w = (WIDTH - 2 * MARGIN - GAP * (row.size() - 1)) / row.size();
            for (int i = 0; i < row.size(); i++) {
                Button b = row.get(i);
                buttons.add(new Button(b.action(), b.label(), MARGIN + i * (w + GAP), y, w, ROW));
            }
            y += ROW + GAP;
        }
        return new ControlPanel(title(in), text(in), List.copyOf(buttons), WIDTH, y - GAP + MARGIN);
    }

    public Button at(float u, float v) {
        for (Button b : buttons) if (b.contains(u, v)) return b;
        return null;
    }

    private static List<Button> row(Object... pairs) {
        List<Button> row = new ArrayList<>();
        for (int i = 0; i < pairs.length; i += 2) {
            row.add(new Button((Action) pairs[i], (String) pairs[i + 1], 0, 0, 0, 0));
        }
        return row;
    }

    private static String title(Input in) {
        if (in.placing()) return "Lägg båda pekfingrarna på bordet";
        return switch (in.state()) {
            case CHECKING -> "Letar efter datorn";
            case CONNECTING -> "Ansluter";
            case CONNECTED -> in.clientInControl() ? "Klientdatorn styr" : "Ansluten";
            case LOOKS_OFF -> "Datorn svarar inte";
            case CONFIRM_START -> "Är datorn säkert av?";
            case STARTING -> "Startar datorn";
            case START_TIMED_OUT -> "Datorn svarade inte i tid";
            case CANNOT_TELL -> "Når inte datorn";
            case NO_SERVER -> "Når inte servern";
            case UDP_BLOCKED -> "Nätverket här blockerar anslutningen";
            case NO_DIRECT_PATH -> "Datorn är på, men går inte att nå härifrån";
            case NOT_PAIRED -> "Datorn känner inte igen headsetet";
        };
    }

    private static String text(Input in) {
        if (in.placing()) return "Håll dem stilla där tangentbordet ska ligga.";
        if (!in.handsSeen()) return "Lägg ifrån dig kontrollerna och visa händerna.";
        if (!in.detail().isEmpty()) return in.detail();
        return switch (in.state()) {
            case CONNECTED -> in.latencyMs() >= 0 ? "Svarstid " + in.latencyMs() + " ms" : "";
            case LOOKS_OFF -> in.canStart() ? "Den är troligen av, men värdappen eller dess nätverk kan också ligga nere."
                    : "Lägg till din SwitchBot i inställningarna för att kunna starta den härifrån.";
            case CONFIRM_START -> "Ett tryck på en dator som är igång kan stänga av den.";
            case STARTING -> "Boten har tryckt. Det kan ta upp till tre minuter.";
            case START_TIMED_OUT -> "Boten trycker inte igen av sig själv.";
            case CANNOT_TELL -> "Kolla headsetets wifi.";
            case NO_SERVER -> "Kolla headsetets wifi. Servern kan också ligga nere.";
            case UDP_BLOCKED -> "Byt till ett annat nätverk, till exempel mobilens internetdelning.";
            case NO_DIRECT_PATH -> "Slå på UPnP i routern hemma, eller öppna UDP-port 47801 till datorn.";
            case NOT_PAIRED -> "Avsluta och parkoppla igen i inställningarna.";
            default -> "";
        };
    }
}
