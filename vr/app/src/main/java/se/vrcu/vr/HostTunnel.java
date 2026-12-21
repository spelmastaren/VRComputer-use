package se.vrcu.vr;

import android.content.Context;
import android.os.Build;
import java.io.IOException;
import se.vrcu.core.net.LinkRoute;
import se.vrcu.link.VrcuLink;

/**
 * The connection library, of which only one copy may run, since it keeps its key and its paired
 * computers in a file. The ports it opens can be used from the stream processes too. All calls but
 * {@link #of} block.
 */
public final class HostTunnel implements LinkRoute.Link {
    private static HostTunnel only;

    private final String folder;
    private VrcuLink link;
    private boolean open;

    private HostTunnel(Context app) {
        VrcuLink.init(app);
        folder = app.getFilesDir().getPath();
    }

    public static synchronized HostTunnel of(Context context) {
        if (only == null) only = new HostTunnel(context.getApplicationContext());
        return only;
    }

    public synchronized void open() { open = true; }

    @Override public synchronized String command(String json) throws IOException {
        if (!open) throw new IOException("closed");
        if (link == null) link = new VrcuLink(folder, Build.MODEL);
        return link.command(json);
    }

    /** Also works while the room is open. It finds the new computer the next time it asks. */
    synchronized LinkRoute.Paired pair(String server, String code) throws IOException {
        stop();
        return LinkRoute.paired(VrcuLink.pair(folder, Build.MODEL, server, code));
    }

    public synchronized void close() {
        open = false;
        stop();
    }

    private void stop() {
        if (link != null) link.close();
        link = null;
    }
}
