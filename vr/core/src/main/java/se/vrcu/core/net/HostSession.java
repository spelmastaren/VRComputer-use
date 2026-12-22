package se.vrcu.core.net;

import java.io.IOException;
import java.util.concurrent.Executors;
import java.util.concurrent.RejectedExecutionException;
import java.util.concurrent.ScheduledExecutorService;
import java.util.concurrent.ScheduledFuture;
import java.util.concurrent.TimeUnit;
import java.util.function.Supplier;

/**
 * Keeps the app connected to the host and owns the start button's rules. It checks whether the
 * computer is on, connects, reconnects when the connection drops, and lets the Bot be pressed only
 * when the computer looks off and the user has said yes. One press is never followed by another
 * unless the user goes through the same steps again.
 */
public final class HostSession {
    public enum State { CHECKING, CONNECTING, CONNECTED, LOOKS_OFF, CONFIRM_START, STARTING,
        START_TIMED_OUT, CANNOT_TELL, NO_SERVER, UDP_BLOCKED,
        NO_DIRECT_PATH, NOT_PAIRED }

    public interface Presser { void press() throws IOException; }

    /** Called from the session's own thread. */
    public interface Listener extends ControlClient.Listener {
        void onState(State state, String detail);
        /** The connection to send on, or null when there is none. */
        void onConnection(ControlClient connection);
    }

    /** Finding out that a host is off takes the network up to 20 s. */
    private static final long START_LIMIT_MS = 3 * 60_000, SEARCH_LIMIT_MS = 25_000, RETRY_MS = 1_000;

    interface Connector { ControlClient connect(HostRoute.Endpoint host, ControlClient.Listener listener); }

    private final ScheduledExecutorService thread = Executors.newSingleThreadScheduledExecutor(r -> {
        Thread t = new Thread(r, "host-session");
        t.setDaemon(true);
        return t;
    });
    private final HostRoute route;
    private final Presser presser;
    private final Listener listener;
    private final Connector connector;
    private final long startLimitMs, searchLimitMs, retryMs;

    private State state;
    private ControlClient connection;
    private ScheduledFuture<?> next, pings;
    private long startedAt, searchingSince;

    /**
     * @param credentials asked for every time, since the user can pair again while the room is open
     * @param presser     null when no Bot has been set up
     */
    public HostSession(HostRoute route, Supplier<ControlClient.Credentials> credentials, Presser presser,
                       Listener listener) {
        this(route, presser, listener, (host, l) -> ControlClient.connect(host, credentials.get(), l),
                START_LIMIT_MS, SEARCH_LIMIT_MS, RETRY_MS);
    }

    HostSession(HostRoute route, Presser presser, Listener listener, Connector connector,
                long startLimitMs, long searchLimitMs, long retryMs) {
        this.route = route;
        this.presser = presser;
        this.listener = listener;
        this.connector = connector;
        this.startLimitMs = startLimitMs;
        this.searchLimitMs = searchLimitMs;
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
                HostRoute.Reach now = route.reach();
                if (now != HostRoute.Reach.OFFLINE) {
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
            if (state != State.CONNECTED && state != State.CONNECTING) {
                set(State.CHECKING, "");
                route.hurry();
            }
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
        react(route.reach());
    }

    private void react(HostRoute.Reach reach) {
        if (reach == HostRoute.Reach.CONNECTED) {
            open();
            return;
        }
        if (state == State.STARTING) {
            if (passed(startedAt, startLimitMs)) set(State.START_TIMED_OUT, "");
        } else {
            switch (reach) {
                case OFFLINE -> {
                    if (state != State.CONFIRM_START && state != State.START_TIMED_OUT) set(State.LOOKS_OFF, "");
                }
                case NO_DIRECT_PATH -> set(State.NO_DIRECT_PATH, "");
                case UDP_BLOCKED -> set(State.UDP_BLOCKED, "");
                case NO_SERVER -> set(State.NO_SERVER, "");
                case NOT_PAIRED -> set(State.NOT_PAIRED, "");
                default -> {
                    if (state != State.CHECKING || passed(searchingSince, searchLimitMs)) set(State.CANNOT_TELL, "");
                }
            }
        }
        again();
    }

    private static boolean passed(long since, long limitMs) {
        return System.nanoTime() - since > limitMs * 1_000_000;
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
        if (s == State.CHECKING && state != State.CHECKING) searchingSince = System.nanoTime();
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
        @Override public void onSteamVr(String s, String problem, String message) {
            run(() -> listener.onSteamVr(s, problem, message));
        }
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
                    set(State.CHECKING, "");
                    again();
                }
            });
        }
    }
}
