package se.vrcu.vr;

import android.app.Notification;
import android.app.NotificationChannel;
import android.app.NotificationManager;
import android.app.PendingIntent;
import android.app.Service;
import android.content.Intent;
import android.content.pm.ServiceInfo;
import android.net.ConnectivityManager;
import android.net.LinkProperties;
import android.net.Network;
import android.net.wifi.WifiManager;
import android.os.IBinder;
import java.io.IOException;
import java.util.concurrent.ExecutorService;
import java.util.concurrent.Executors;

/**
 * Keeps the connection to the computer up while the room is open, also when another app is in front,
 * and tells it when the headset changes network.
 */
public final class LinkService extends Service {
    private static final String CHANNEL = "connection";

    private final ExecutorService work = Executors.newSingleThreadExecutor();
    private WifiManager.WifiLock quickWifi;
    private WifiManager.MulticastLock findAtHome;

    private final ConnectivityManager.NetworkCallback network = new ConnectivityManager.NetworkCallback() {
        @Override public void onAvailable(Network n) { changed(); }
        @Override public void onLost(Network n) { changed(); }
        @Override public void onLinkPropertiesChanged(Network n, LinkProperties p) { changed(); }
    };

    @Override public void onCreate() {
        getSystemService(NotificationManager.class).createNotificationChannel(
                new NotificationChannel(CHANNEL, "Anslutning", NotificationManager.IMPORTANCE_LOW));
        Intent room = new Intent(this, RoomActivity.class).addCategory("com.oculus.intent.category.VR")
                .addFlags(Intent.FLAG_ACTIVITY_NEW_TASK);
        startForeground(1, new Notification.Builder(this, CHANNEL)
                .setSmallIcon(R.drawable.icon)
                .setContentTitle("Ansluten till datorn")
                .setContentIntent(PendingIntent.getActivity(this, 0, room, PendingIntent.FLAG_IMMUTABLE))
                .build(), ServiceInfo.FOREGROUND_SERVICE_TYPE_CONNECTED_DEVICE);

        WifiManager wifi = getSystemService(WifiManager.class);
        quickWifi = wifi.createWifiLock(WifiManager.WIFI_MODE_FULL_LOW_LATENCY, "vrcu");
        quickWifi.acquire();
        // Android otherwise drops the messages that find the computer at home when the internet is down.
        findAtHome = wifi.createMulticastLock("vrcu");
        findAtHome.acquire();
        getSystemService(ConnectivityManager.class).registerDefaultNetworkCallback(network);
    }

    private void changed() {
        work.execute(() -> {
            try {
                HostTunnel.of(this).command("{\"cmd\":\"network_changed\"}");
            } catch (IOException e) {
                // Not running, so there is nothing to tell.
            }
        });
    }

    @Override public int onStartCommand(Intent intent, int flags, int id) { return START_NOT_STICKY; }

    @Override public IBinder onBind(Intent intent) { return null; }

    @Override public void onDestroy() {
        getSystemService(ConnectivityManager.class).unregisterNetworkCallback(network);
        quickWifi.release();
        findAtHome.release();
        // Not shutdown(), which would make a callback that is already on its way fail.
        work.execute(work::shutdown);
    }
}
