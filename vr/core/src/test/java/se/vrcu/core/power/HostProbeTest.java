package se.vrcu.core.power;

import static org.junit.jupiter.api.Assertions.*;

import java.io.IOException;
import java.net.InetAddress;
import java.net.ServerSocket;
import org.junit.jupiter.api.Test;
import se.vrcu.core.net.HostRoute;
import se.vrcu.core.power.HostProbe.Result;

class HostProbeTest {
    private static final HostRoute LOCAL = HostRoute.direct("127.0.0.1");

    private static int freePort() throws IOException {
        try (ServerSocket s = new ServerSocket(0)) { return s.getLocalPort(); }
    }

    @Test void anOpenPortMeansReady() throws IOException {
        try (ServerSocket s = new ServerSocket(0, 5, InetAddress.getLoopbackAddress())) {
            assertEquals(Result.READY, HostProbe.check(LOCAL, 500, s.getLocalPort()));
        }
    }

    @Test void aRefusalMeansTheComputerIsOn() throws IOException {
        assertEquals(Result.ON_WITHOUT_APP, HostProbe.check(LOCAL, 500, freePort()));
    }

    /** A listener whose queue is full drops new connections, which looks just like a computer that is off. */
    @Test void silenceIsOffUnlessAnotherPortAnswers() throws IOException {
        try (ServerSocket full = new ServerSocket(0, 1, InetAddress.getLoopbackAddress());
             ServerSocket other = new ServerSocket(0, 5, InetAddress.getLoopbackAddress())) {
            java.util.List<java.net.Socket> fill = new java.util.ArrayList<>();
            for (int i = 0; i < 4; i++) {
                java.net.Socket s = new java.net.Socket();
                fill.add(s);
                try { s.connect(full.getLocalSocketAddress(), 200); } catch (IOException e) { break; }
            }
            assertEquals(Result.NO_ANSWER, HostProbe.check(LOCAL, 500, full.getLocalPort()));
            assertEquals(Result.ON_WITHOUT_APP, HostProbe.check(LOCAL, 500, full.getLocalPort(), other.getLocalPort()));
            for (java.net.Socket s : fill) s.close();
        }
    }

    @Test void aRouteThatCannotBeFoundSaysNothing() {
        HostRoute broken = port -> { throw new IOException("no network"); };
        assertEquals(Result.CANNOT_TELL, HostProbe.check(broken, 500, 1));
    }
}
