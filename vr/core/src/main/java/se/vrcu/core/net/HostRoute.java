package se.vrcu.core.net;

import java.io.IOException;

/** How to reach the host, wherever it and the headset are. Every connection attempt asks again. */
public interface HostRoute {
    enum Presence {
        ONLINE,
        /** The host has been silent for a while although the headset's own network works. */
        OFFLINE,
        /** Not known yet, or the headset's own network is at fault. Says nothing about the host. */
        UNKNOWN
    }

    record Endpoint(String address, int port) {}

    Presence presence();

    /** Where to connect for the service that uses this port on the host. May block. */
    Endpoint resolve(int hostPort) throws IOException;

    /** The user is waiting, or the network has changed: try to reach the host at once. */
    void hurry();
}
