package se.vrcu.core.net;

import java.io.IOException;

/** How to reach the host, wherever it and the headset are. Every connection attempt asks again. */
public interface HostRoute {
    enum Reach {
        CONNECTED,
        /** The server answers that the host has not been in touch. The only case where it can be off. */
        OFFLINE,
        /** The host is on, but the two networks do not let them connect directly. */
        NO_DIRECT_PATH,
        /** The headset's network only lets web traffic through. */
        UDP_BLOCKED,
        /** The host has removed this headset. */
        NOT_PAIRED,
        /** The headset cannot reach the server. Says nothing about the host. */
        NO_SERVER,
        /** Still finding out. */
        UNKNOWN
    }

    record Endpoint(String address, int port) {}

    Reach reach();

    /** Where to connect for the service that uses this port on the host. May block. */
    Endpoint resolve(int hostPort) throws IOException;

    /** The user is waiting, or the network has changed: try to reach the host at once. */
    void hurry();
}
