package se.vrcu.link;

import java.io.IOException;

/**
 * Connection to the host from any network. Copy this file into the app and load
 * libvrcu_link.so built with the "jni" feature. All calls block: do not use the main thread.
 *
 * Returned text is JSON: the result, or {"error": "..."}. Commands are listed in src/ffi.rs.
 */
public final class VrcuLink implements AutoCloseable {
    static {
        System.loadLibrary("vrcu_link");
    }

    private long handle;

    /** Call once at app start, with the application context. */
    public static void init(Object applicationContext) {
        nativeInit(applicationContext);
    }

    /** Hosts on the local network: [{"id", "name"}]. Needs a WifiManager.MulticastLock. */
    public static String discover(String dir, int seconds) {
        return nativeDiscover(dir, seconds);
    }

    /** Pairs once, before the first start. place is the server's address, and code the host's 10 digits. */
    public static String pair(String dir, String name, String place, String code) {
        return nativePair(dir, name, place, code);
    }

    /** dir is a private folder, such as context.getFilesDir(). It holds this device's key. */
    public VrcuLink(String dir, String name) throws IOException {
        handle = nativeStart(dir, name, false);
    }

    /** Runs a command, for example {"cmd":"status"} or {"cmd":"network_changed"}. */
    public synchronized String command(String json) {
        return nativeCommand(handle, json);
    }

    @Override
    public synchronized void close() {
        long h = handle;
        handle = 0;
        nativeStop(h);
    }

    private static native void nativeInit(Object context);
    private static native String nativeDiscover(String dir, int seconds);
    private static native String nativePair(String dir, String name, String place, String code);
    private static native long nativeStart(String dir, String name, boolean host) throws IOException;
    private static native String nativeCommand(long handle, String json);
    private static native void nativeStop(long handle);
}
