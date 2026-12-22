package se.vrcu.vr.stream;

import android.content.ComponentName;
import android.content.Context;
import android.content.Intent;
import android.content.ServiceConnection;
import android.os.Bundle;
import android.os.Handler;
import android.os.IBinder;
import android.os.Looper;
import android.os.Message;
import android.os.Messenger;
import android.os.RemoteException;
import android.util.Log;
import android.view.Surface;
import java.security.cert.X509Certificate;
import java.util.concurrent.ExecutorService;
import java.util.function.Supplier;
import se.vrcu.core.layout.Monitor;
import se.vrcu.core.layout.StreamPlan;
import se.vrcu.core.net.ControlClient;
import se.vrcu.core.net.HostRoute;
import se.vrcu.vr.Settings;

/**
 * Keeps one monitor's stream alive from the room's side. Every new try looks up the host again, so a
 * change of network only costs the time it takes to reconnect.
 */
public final class ScreenStream {
    public static final int MOST = StreamService.SCREENS.length;
    private static final long RETRY_MS = 2000;

    /** Called on the main thread. An empty text means that the picture is showing. */
    public interface Listener { void onStatus(String monitor, String text); }

    private final Context context;
    private final Settings settings;
    private final HostRoute route;
    private final Monitor monitor;
    private final StreamPlan plan;
    private final Surface surface;
    /** Gives the control connection, or null while there is none. */
    private final Supplier<ControlClient> control;
    private final ExecutorService pairing;
    private final Listener listener;
    private final Handler main = new Handler(Looper.getMainLooper());
    private final Messenger inbox = new Messenger(new Handler(Looper.getMainLooper(), this::receive));
    private Messenger service;
    private boolean closed;

    /**
     * @param slot    which of the stream processes to use, 0 to {@link #MOST} - 1
     * @param pairing one shared thread, since Moonlight pairs with one instance at a time
     */
    public ScreenStream(Context context, Settings settings, HostRoute route, int slot, Monitor monitor,
                        StreamPlan plan, Surface surface, Supplier<ControlClient> control, ExecutorService pairing, Listener listener) {
        this.context = context;
        this.settings = settings;
        this.route = route;
        this.monitor = monitor;
        this.plan = plan;
        this.surface = surface;
        this.control = control;
        this.pairing = pairing;
        this.listener = listener;
        main.post(() -> {
            if (!closed) context.bindService(new Intent(context, StreamService.SCREENS[slot]), binding,
                    Context.BIND_AUTO_CREATE | Context.BIND_IMPORTANT);
        });
    }

    private final ServiceConnection binding = new ServiceConnection() {
        @Override public void onServiceConnected(ComponentName name, IBinder binder) {
            service = new Messenger(binder);
            prepare();
        }

        /** The process crashed. Android starts it again by itself, and the stream follows. */
        @Override public void onServiceDisconnected(ComponentName name) { service = null; }
    };

    private void prepare() {
        if (closed || service == null) return;
        ControlClient connection = control.get();
        if (connection == null) {
            again();
            return;
        }
        listener.onStatus(monitor.id(), "ansluter");
        pairing.execute(() -> {
            try {
                X509Certificate certificate = SunshinePairing.ensure(context, settings, route,
                        monitor.sunshinePort(), connection);
                HostRoute.Endpoint host = route.resolve(monitor.sunshinePort());
                StreamRequest request = new StreamRequest(host.address(), host.port(), certificate.getEncoded(),
                        monitor.width(), monitor.height(), plan.fps(), plan.kbps(), monitor.primary());
                main.post(() -> start(request));
            } catch (java.io.IOException | java.security.cert.CertificateEncodingException e) {
                Log.w("vrcu", "monitor " + monitor.id(), e);
                main.post(() -> lost(String.valueOf(e.getMessage())));
            }
        });
    }

    private void start(StreamRequest request) {
        if (closed || service == null) return;
        Message m = Message.obtain(null, StreamService.START);
        Bundle data = request.toBundle();
        data.putParcelable(StreamService.SURFACE, surface);
        m.setData(data);
        m.replyTo = inbox;
        try {
            service.send(m);
        } catch (RemoteException e) {
            service = null;  // onServiceConnected follows when the process is back
        }
    }

    private boolean receive(Message m) {
        if (closed) return true;
        if (m.what == StreamService.SHOWING) listener.onStatus(monitor.id(), "");
        else if (m.what == StreamService.LOST) lost(m.getData().getString(StreamService.MESSAGE));
        return true;
    }

    private void lost(String why) {
        if (closed) return;
        listener.onStatus(monitor.id(), why);
        again();
    }

    private void again() { main.postDelayed(this::prepare, RETRY_MS); }

    public void close() {
        main.post(() -> {
            if (closed) return;
            closed = true;
            context.unbindService(binding);
        });
    }
}
