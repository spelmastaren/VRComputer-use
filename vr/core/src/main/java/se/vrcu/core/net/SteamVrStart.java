package se.vrcu.core.net;

/**
 * Follows the host while it starts SteamVR. The host answers within two minutes, and an older host
 * that does not know the request says nothing at all.
 */
public final class SteamVrStart {
    private static final long LIMIT_NS = 130_000_000_000L;

    private boolean waiting;
    private long askedAt;
    private String failure = "";

    /** @return whether to ask the host. It is asked once, however many times the user presses. */
    public boolean begin(long now) {
        if (waiting(now)) return false;
        waiting = true;
        askedAt = now;
        failure = "";
        return true;
    }

    /** @return whether to open the headset's SteamVR app now */
    public boolean answer(long now, String state, String problem, String message) {
        if (!waiting(now) || state.equals("starting")) return false;
        waiting = false;
        if (state.equals("ready")) return true;
        failure = explain(problem, message);
        return false;
    }

    public void fail(String why) {
        waiting = false;
        failure = why;
    }

    /** The user went elsewhere, or the connection was lost, so a late answer must not open anything. */
    public void forget() { fail(""); }

    /** What to tell the user, or an empty text. */
    public String text(long now) {
        return waiting(now) ? "Startar SteamVR på datorn. Det kan ta upp till två minuter." : failure;
    }

    private boolean waiting(long now) {
        if (waiting && now - askedAt > LIMIT_NS) fail("Datorn svarade inte. Uppdatera värdappen och försök igen.");
        return waiting;
    }

    private static String explain(String problem, String message) {
        return switch (problem) {
            case "steam_missing" -> "Steam är inte installerat på datorn.";
            case "steamvr_missing" -> "SteamVR är inte installerat på datorn. Det finns i Steam.";
            case "alvr_missing" -> "ALVR är inte installerat på datorn.";
            case "alvr_no_answer" -> "ALVR på datorn svarar inte. Starta om det och försök igen.";
            case "alvr_refused" -> "ALVR på datorn släppte inte in headsetet.";
            case "not_logged_in" -> "Ingen är inloggad på datorn. Logga in i Windows härifrån först.";
            default -> "SteamVR kunde inte starta. " + message;
        };
    }
}
