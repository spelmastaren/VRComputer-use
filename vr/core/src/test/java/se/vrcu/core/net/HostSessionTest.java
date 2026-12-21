package se.vrcu.core.net;

import static org.junit.jupiter.api.Assertions.*;

import java.io.IOException;
import java.util.concurrent.BlockingQueue;
import java.util.concurrent.LinkedBlockingQueue;
import java.util.concurrent.TimeUnit;
import java.util.concurrent.atomic.AtomicInteger;
import org.junit.jupiter.api.*;
import se.vrcu.core.net.HostSession.State;
import se.vrcu.core.power.HostProbe.Result;

class HostSessionTest {
    private final BlockingQueue<State> states = new LinkedBlockingQueue<>();
    private final AtomicInteger presses = new AtomicInteger();
    private volatile Result network = Result.NO_ANSWER;
    private volatile String detail;
    private volatile IOException botError;
    private HostSession session;

    private void start(long startLimitMs) {
        HostSession.Listener listener = new HostSession.Listener() {
            @Override public void onState(State s, String d) { detail = d; states.add(s); }
            @Override public void onConnection(ControlClient c) {}
        };
        session = new HostSession(HostRoute.direct("host"), () -> {
            presses.incrementAndGet();
            if (botError != null) throw botError;
        }, listener, route -> network, (host, l) -> null, startLimitMs, 15);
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
        network = Result.ON_WITHOUT_APP;
        Thread.sleep(100);
        assertTrue(states.isEmpty(), "Windows is up before the host app");
        network = Result.READY;
        expect(State.CONNECTING);
        assertEquals(1, presses.get());
    }

    @Test void doesNotPressWhenTheComputerCameOnBeforeTheAnswer() throws Exception {
        start(60_000);
        expect(State.CHECKING);
        expect(State.LOOKS_OFF);
        network = Result.ON_WITHOUT_APP;
        session.pressStart();
        session.pressStart();
        State last = null;
        for (State s; (s = states.poll(200, TimeUnit.MILLISECONDS)) != null; ) last = s;
        assertEquals(State.APP_MISSING, last);
        session.pressStart();
        assertEquals(0, presses.get());
    }

    @Test void refusesToPressUnlessTheComputerLooksOff() throws Exception {
        for (Result r : new Result[] {Result.ON_WITHOUT_APP, Result.CANNOT_TELL}) {
            states.clear();
            network = r;
            start(60_000);
            session.pressStart();
            session.pressStart();
            Thread.sleep(80);
            assertEquals(0, presses.get(), r.name());
            session.stop();
        }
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
        network = Result.READY;
        expect(State.CONNECTING);
    }
}
