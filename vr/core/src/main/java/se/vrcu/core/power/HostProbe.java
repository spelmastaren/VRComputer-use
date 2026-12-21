package se.vrcu.core.power;

import java.io.IOException;
import java.net.ConnectException;
import java.net.InetSocketAddress;
import java.net.Socket;
import java.net.SocketTimeoutException;
import java.net.NoRouteToHostException;
import java.util.ArrayList;
import java.util.List;
import java.util.concurrent.ExecutorService;
import java.util.concurrent.Executors;
import java.util.concurrent.Future;
import se.vrcu.core.net.ControlClient;
import se.vrcu.core.net.HostRoute;

/** Finds out whether the computer is on, without ever guessing that it is off. */
public final class HostProbe {
    public enum Result {
        /** The host app answers. */
        READY,
        /** Something on the computer answers, or it refuses, so it is on but the host app is not running. */
        ON_WITHOUT_APP,
        /** Silence. The computer looks off, though the network can also be at fault. */
        NO_ANSWER,
        /** The headset has no network, or the address is wrong. Says nothing about the computer. */
        CANNOT_TELL
    }

    private enum Port { OPEN, REFUSED, SILENT, LOCAL_ERROR }

    /** Sunshine, file sharing, RPC and remote desktop. One of them usually answers on a Windows computer. */
    private static final int[] OTHER_PORTS = {47989, 445, 135, 3389};

    private HostProbe() {}

    public static Result check(HostRoute route, int timeoutMillis) {
        return check(route, timeoutMillis, ControlClient.PORT, OTHER_PORTS);
    }

    static Result check(HostRoute route, int timeoutMillis, int appPort, int... otherPorts) {
        ExecutorService threads = Executors.newCachedThreadPool();
        try {
            Future<Port> app = threads.submit(() -> connect(route, appPort, timeoutMillis));
            List<Future<Port>> others = new ArrayList<>();
            for (int port : otherPorts) others.add(threads.submit(() -> connect(route, port, timeoutMillis)));
            Port a = app.get();
            if (a == Port.OPEN) return Result.READY;
            if (a == Port.REFUSED) return Result.ON_WITHOUT_APP;
            for (Future<Port> f : others) {
                Port p = f.get();
                if (p == Port.OPEN || p == Port.REFUSED) return Result.ON_WITHOUT_APP;
            }
            return a == Port.LOCAL_ERROR ? Result.CANNOT_TELL : Result.NO_ANSWER;
        } catch (InterruptedException e) {
            Thread.currentThread().interrupt();
            return Result.CANNOT_TELL;
        } catch (java.util.concurrent.ExecutionException e) {
            return Result.CANNOT_TELL;
        } finally {
            threads.shutdownNow();
        }
    }

    private static Port connect(HostRoute route, int port, int timeoutMillis) {
        try (Socket socket = new Socket()) {
            HostRoute.Endpoint e = route.resolve(port);
            InetSocketAddress address = new InetSocketAddress(e.address(), e.port());
            if (address.isUnresolved()) return Port.LOCAL_ERROR;
            socket.connect(address, timeoutMillis);
            return Port.OPEN;
        } catch (SocketTimeoutException | NoRouteToHostException e) {
            // On the same network a computer that is off gives "no route", since nobody answers for its address.
            return Port.SILENT;
        } catch (ConnectException e) {
            // Android puts every other cause in this exception too, and only the text tells them apart.
            String why = String.valueOf(e.getMessage()).toLowerCase(java.util.Locale.ROOT);
            if (why.contains("refused")) return Port.REFUSED;
            return why.contains("no route to host") || why.contains("ehostunreach") || why.contains("timed out")
                    ? Port.SILENT : Port.LOCAL_ERROR;
        } catch (IOException e) {
            return Port.LOCAL_ERROR;
        }
    }
}
