package se.vrcu.vr.stream;

import android.app.Service;
import android.content.Intent;
import android.os.Bundle;
import android.os.Handler;
import android.os.HandlerThread;
import android.os.IBinder;
import android.os.Message;
import android.os.Messenger;
import android.os.Process;
import android.os.RemoteException;
import android.util.Log;
import android.view.Surface;

/**
 * Receives and decodes one monitor in a process of its own, and shows it on a surface that belongs to
 * the room. {@link ScreenStream} is the other end.
 */
public abstract class StreamService extends Service {
    public static final class Screen0 extends StreamService {}
    public static final class Screen1 extends StreamService {}
    public static final class Screen2 extends StreamService {}
    public static final class Screen3 extends StreamService {}
    public static final class Screen4 extends StreamService {}
    public static final class Screen5 extends StreamService {}

    static final Class<?>[] SCREENS = {Screen0.class, Screen1.class, Screen2.class, Screen3.class,
            Screen4.class, Screen5.class};

    static final int START = 1, SHOWING = 2, LOST = 3;
    static final String SURFACE = "surface", MESSAGE = "message";

    private static final long STOP_LIMIT_MS = 3000;

    private HandlerThread thread;
    private Messenger inbox;
    private MonitorConnection connection;

    @Override public void onCreate() {
        thread = new HandlerThread("stream", Process.THREAD_PRIORITY_DISPLAY);
        thread.start();
        inbox = new Messenger(new Handler(thread.getLooper(), this::receive));
    }

    @Override public IBinder onBind(Intent intent) { return inbox.getBinder(); }

    private boolean receive(Message m) {
        if (m.what != START) return false;
        if (connection != null) connection.stop();
        Bundle data = m.getData();
        data.setClassLoader(Surface.class.getClassLoader());
        Messenger room = m.replyTo;
        connection = new MonitorConnection(this, StreamRequest.from(data), data.getParcelable(SURFACE),
                new MonitorConnection.Listener() {
                    @Override public void onShowing() { tell(room, SHOWING, ""); }
                    @Override public void onLost(String why) { tell(room, LOST, why); }
                });
        connection.start();
        return true;
    }

    private static void tell(Messenger room, int what, String text) {
        Message m = Message.obtain(null, what);
        Bundle data = new Bundle();
        data.putString(MESSAGE, text);
        m.setData(data);
        try {
            room.send(m);
        } catch (RemoteException e) {
            Log.i("vrcu", "the room has closed");
        }
    }

    /** The process ends with the stream, which also gives back a decoder that has stopped answering. */
    @Override public void onDestroy() {
        new Handler(thread.getLooper()).post(() -> {
            if (connection != null) connection.stop();
            thread.quit();
        });
        new Thread(() -> {
            try {
                thread.join(STOP_LIMIT_MS);
            } catch (InterruptedException e) {
                Thread.currentThread().interrupt();
            }
            Process.killProcess(Process.myPid());
        }).start();
    }
}
