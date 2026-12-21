package se.vrcu.core.net;

import java.io.IOException;
import java.util.concurrent.Executors;
import java.util.concurrent.RejectedExecutionException;
import java.util.concurrent.ScheduledExecutorService;
import java.util.concurrent.ScheduledFuture;
import java.util.concurrent.TimeUnit;
import se.vrcu.core.power.HostProbe;

/**
 * Keeps the app connected to the host and owns the start button's rules. It checks whether the
 * computer is on, connects, reconnects when the connection drops, and lets the Bot be pressed only
 * when the computer looks off and the user has said yes. One press is never followed by another
 * unless the user goes through the same steps again.
 */
public final class HostSession {
    public enum State { CHECKING, CONNECTING, CONNECTED, LOOKS_OFF, CONFIRM_START, STARTING,
        START_TIMED_OUT, APP_MISSING, CANNOT_TELL, NOT_PAIRED }

    public interface Presser { void press() throws IOException; }

    /** Called from the session's own thread. */
    public interface Listener extends ControlClient.Listener {
        void onState(State state, String detail);
        /** The connection to send on, or null when there is none. */
        void onConnection(ControlClient connection);
    }

    private static final long START_LIMIT_MS = 3 * 60_000, RETRY_MS = 1_000;

    interface Prober { HostProbe.Result check(HostRoute route); }
    interface Connector { ControlClient connect(HostRoute.Endpoint host, ControlClient.Listener listener); }

    private final ScheduledExecutorService thread = Executors.newSingleThreadScheduledExecutor(r -> {
        Thread t = new Thread(r, "host-session");
        t.setDaemon(true);
        return t;
    });
    private final HostRoute route;
    private final Presser presser;
    private final Listener listener;
    private final Prober prober;
    private final Connector connector;
    private final long startLimitMs, retryMs;

    private State state;
    private ControlClient connection;
    private ScheduledFuture<?> next, pings;
    private long startedAt;

    /** @param presser null when no Bot has been set up */
    public HostSession(HostRoute route, ControlClient.Credentials credentials, Presser presser, Listener listener) {
        this(route, presser, listener, r -> HostProbe.check(r, 3000),
                (host, l) -> ControlClient.connect(host, credentials, l), START_LIMIT_MS, RETRY_MS);
    }

    HostSession(HostRoute route, Presser presser, Listener listener, Prober prober, Connector connector,
                long startLimitMs, long retryMs) {
        this.route = route;
        this.presser = presser;
        this.listener = listener;
        this.prober = prober;
        this.connector = connector;
        this.startLimitMs = startLimitMs;
        this.retryMs = retryMs;
    }

    public void start() { run(this::check); }

    /** The start button, and also its confirmation. */
    public void pressStart() {
        run(() -> {
            if (presser == null) return;
            if (state == State.LOOKS_OFF) {
                set(State.CONFIRM_START, "");
            } else if (state == State.CONFIRM_START) {
                // The answer can be minutes old, and someone may have turned the computer on since.
                HostProbe.Result now = prober.check(route);
                if (now != HostProbe.Result.NO_ANSWER) {
                    react(now);
                    return;
                }
                try {
                    presser.press();
                } catch (IOException e) {
                    set(State.LOOKS_OFF, e.getMessage());
                    return;
                }
                startedAt = System.nanoTime();
                set(State.STARTING, "");
                again();
            }
        });
    }

    public void cancelStart() { run(() -> { if (state == State.CONFIRM_START) set(State.LOOKS_OFF, ""); }); }

    public void retry() {
        run(() -> {
            if (state == State.STARTING) return;
            if (state != State.CONNECTED && state != State.CONNECTING) set(State.CHECKING, "");
            check();
        });
    }

    public void stop() {
        run(() -> {
            if (connection != null) connection.close();
            thread.shutdownNow();
        });
    }

    /** Also runs by itself every few seconds, so the app notices a computer someone else turned on. */
    private void check() {
        if (next != null) next.cancel(false);
        if (state == State.CONNECTED || state == State.CONNECTING || state == State.NOT_PAIRED) return;
        if (state == null) set(State.CHECKING, "");
        react(prober.check(route));
    }

    private void react(HostProbe.Result result) {
        if (result == HostProbe.Result.READY) {
            open();
            return;
        }
        boolean starting = state == State.STARTING;
        boolean late = System.nanoTime() - startedAt > startLimitMs * 1_000_000;
        // Windows answers on other ports well before the host app has started.
        if (!starting || late) {
            switch (result) {
                case ON_WITHOUT_APP -> set(State.APP_MISSING, "");
                case CANNOT_TELL -> set(State.CANNOT_TELL, "");
                default -> {
                    if (starting) set(State.START_TIMED_OUT, "");
                    else if (state != State.LOOKS_OFF && state != State.CONFIRM_START
                            && state != State.START_TIMED_OUT) set(State.LOOKS_OFF, "");
                }
            }
        }
        again();
    }

    private void open() {
        set(State.CONNECTING, "");
        try {
            connection = connector.connect(route.resolve(ControlClient.PORT), new Relay());
        } catch (IOException e) {
            set(State.CANNOT_TELL, e.getMessage());
            again();
        }
    }

    private void again() {
        if (next != null) next.cancel(false);
        next = thread.schedule(guard(this::check), retryMs, TimeUnit.MILLISECONDS);
    }

    private void set(State s, String detail) {
        if (s == state && detail.isEmpty()) return;
        state = s;
        listener.onState(s, detail);
    }

    private void run(Runnable r) {
        try {
            thread.execute(guard(r));
        } catch (RejectedExecutionException e) {
            // stopped
        }
    }

    private static Runnable guard(Runnable r) {
        return () -> {
            try {
                r.run();
            } catch (RejectedExecutionException e) {
                // stopped while running
            }
        };
    }

    /** Moves the connection's callbacks to the session's thread. */
    private final class Relay implements ControlClient.Listener {
        @Override public void onLayout(java.util.List<se.vrcu.core.layout.Monitor> monitors) {
            run(() -> {
                // The first layout is the host's answer to hello.
                if (state == State.CONNECTING) {
                    set(State.CONNECTED, "");
                    listener.onConnection(connection);
                    pings = thread.scheduleWithFixedDelay(connection::ping, 0, 1, TimeUnit.SECONDS);
                }
                listener.onLayout(monitors);
            });
        }
        @Override public void onPointerLocked(boolean locked) { run(() -> listener.onPointerLocked(locked)); }
        @Override public void onInputOwner(boolean headset) { run(() -> listener.onInputOwner(headset)); }
        @Override public void onLatency(int millis) { run(() -> listener.onLatency(millis)); }
        @Override public void onSunshinePaired(int port, boolean ok, String message) {
            run(() -> listener.onSunshinePaired(port, ok, message));
        }
        @Override public void onClosed(String code, String message) {
            run(() -> {
                if (pings != null) pings.cancel(false);
                connection = null;
                listener.onConnection(null);
                if ("auth_failed".equals(code)) {
                    set(State.NOT_PAIRED, "");
                } else {
                    set(State.CHECKING, message);
                    again();
                }
            });
        }
    }
}
