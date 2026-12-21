package se.vrcu.core.net;

import static org.junit.jupiter.api.Assertions.*;

import java.io.IOException;
import java.util.concurrent.BlockingQueue;
import java.util.concurrent.LinkedBlockingQueue;
import java.util.concurrent.TimeUnit;
import java.util.concurrent.atomic.AtomicInteger;
import org.junit.jupiter.api.*;
import se.vrcu.core.net.HostRoute.Presence;
import se.vrcu.core.net.HostSession.State;

class HostSessionTest {
    private final BlockingQueue<State> states = new LinkedBlockingQueue<>();
    private final AtomicInteger presses = new AtomicInteger(), hurries = new AtomicInteger();
    private volatile Presence host = Presence.OFFLINE;
    private volatile String detail;
    private volatile IOException botError;
    private HostSession session;

    private void start(long startLimitMs) {
        HostSession.Listener listener = new HostSession.Listener() {
            @Override public void onState(State s, String d) { detail = d; states.add(s); }
            @Override public void onConnection(ControlClient c) {}
        };
        HostRoute route = new HostRoute() {
            @Override public Presence presence() { return host; }
            @Override public Endpoint resolve(int port) { return new Endpoint("host", port); }
            @Override public void hurry() { hurries.incrementAndGet(); }
        };
        session = new HostSession(route, () -> {
            presses.incrementAndGet();
            if (botError != null) throw botError;
        }, listener, (h, l) -> null, startLimitMs, 200, 15);
        session.start();
    }

    @AfterEach void stop() { session.stop(); }

    private void expect(State s) throws InterruptedException { assertEquals(s, states.poll(3, TimeUnit.SECONDS)); }

    @Test void pressesOnceAfterConfirmationAndThenConnects() throws Exception {
        start(60_000);
        expect(State.CHECKING);
        expect(State.LOOKS_OFF);
        Thread.sleep(100);
        assertEquals(0, presses.get());
        session.pressStart();
        expect(State.CONFIRM_START);
        Thread.sleep(100);
        assertEquals(0, presses.get(), "asking is not pressing");
        assertTrue(states.isEmpty(), "checks in the background leave the question alone");
        session.pressStart();
        expect(State.STARTING);
        session.pressStart();
        host = Presence.UNKNOWN;
        Thread.sleep(100);
        assertTrue(states.isEmpty(), "a network that comes and goes does not end the wait");
        host = Presence.ONLINE;
        expect(State.CONNECTING);
        assertEquals(1, presses.get());
    }

    @Test void doesNotPressWhenTheComputerCameOnBeforeTheAnswer() throws Exception {
        start(60_000);
        expect(State.CHECKING);
        expect(State.LOOKS_OFF);
        session.pressStart();
        expect(State.CONFIRM_START);
        host = Presence.ONLINE;
        session.pressStart();
        expect(State.CONNECTING);
        assertEquals(0, presses.get());
    }

    @Test void neverOffersToPressWhenOnlyTheNetworkIsAtFault() throws Exception {
        host = Presence.UNKNOWN;
        start(60_000);
        expect(State.CHECKING);
        Thread.sleep(80);
        assertTrue(states.isEmpty(), "finding out takes a while");
        expect(State.CANNOT_TELL);
        session.pressStart();
        session.pressStart();
        Thread.sleep(80);
        assertEquals(0, presses.get());
        session.retry();
        expect(State.CHECKING);
        host = Presence.OFFLINE;
        expect(State.LOOKS_OFF);
        assertEquals(1, hurries.get());
    }

    @Test void givesUpWithoutASecondPress() throws Exception {
        start(80);
        expect(State.CHECKING);
        expect(State.LOOKS_OFF);
        session.pressStart();
        session.pressStart();
        expect(State.CONFIRM_START);
        expect(State.STARTING);
        expect(State.START_TIMED_OUT);
        Thread.sleep(100);
        session.pressStart();
        assertTrue(states.isEmpty());
        assertEquals(1, presses.get());
        session.retry();
        expect(State.CHECKING);
        expect(State.LOOKS_OFF);
    }

    @Test void aBotThatFailsIsExplained() throws Exception {
        botError = new IOException("Boten är inte ansluten.");
        start(60_000);
        expect(State.CHECKING);
        expect(State.LOOKS_OFF);
        session.pressStart();
        session.pressStart();
        expect(State.CONFIRM_START);
        expect(State.LOOKS_OFF);
        assertEquals("Boten är inte ansluten.", detail);
    }

    @Test void noticesAComputerTurnedOnByHand() throws Exception {
        start(60_000);
        expect(State.CHECKING);
        expect(State.LOOKS_OFF);
        host = Presence.ONLINE;
        expect(State.CONNECTING);
    }
}
