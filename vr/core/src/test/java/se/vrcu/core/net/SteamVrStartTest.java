package se.vrcu.core.net;

import static org.junit.jupiter.api.Assertions.*;

import org.junit.jupiter.api.Test;

class SteamVrStartTest {
    private static final long SECOND = 1_000_000_000L;
    private final SteamVrStart start = new SteamVrStart();

    @Test void opensOnceWhenTheHostIsReady() {
        assertTrue(start.begin(0));
        assertFalse(start.begin(SECOND));
        assertFalse(start.answer(SECOND, "starting", "", ""));
        assertFalse(start.text(SECOND).isEmpty());
        assertTrue(start.answer(60 * SECOND, "ready", "", ""));
        assertFalse(start.answer(61 * SECOND, "ready", "", ""));
        assertEquals("", start.text(61 * SECOND));
    }

    @Test void saysWhatIsMissingAndLetsTheUserTryAgain() {
        start.begin(0);
        assertFalse(start.answer(SECOND, "failed", "steamvr_missing", ""));
        assertTrue(start.text(SECOND).startsWith("SteamVR är inte installerat"));
        assertTrue(start.begin(2 * SECOND));
    }

    @Test void aLateAnswerOpensNothing() {
        start.begin(0);
        start.forget();
        assertFalse(start.answer(SECOND, "ready", "", ""));
        start.begin(0);
        assertTrue(start.text(131 * SECOND).startsWith("Datorn svarade inte"));
        assertFalse(start.answer(131 * SECOND, "ready", "", ""));
    }
}
