package se.vrcu.core.net;

import java.io.IOException;

/**
 * How to reach the host right now. Every connection attempt asks again, because either side can
 * change network at any time. A saved address is one implementation, and a peer-to-peer tunnel can
 * be another that hands out local ports.
 */
public interface HostRoute {
    record Endpoint(String address, int port) {}

    /** May block while a path is being set up. */
    Endpoint resolve(int hostPort) throws IOException;

    static HostRoute direct(String address) {
        return port -> new Endpoint(address, port);
    }
}
