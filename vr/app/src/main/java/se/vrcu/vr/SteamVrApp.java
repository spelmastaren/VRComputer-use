package se.vrcu.vr;

import android.content.ActivityNotFoundException;
import android.content.Context;
import android.content.Intent;
import android.net.Uri;

/** ALVR, the separate app that shows SteamVR in the headset. The manifest has to name its packages too. */
final class SteamVrApp {
    /** From ALVR's own releases, and from the Meta store. */
    private static final String[] PACKAGES = {"alvr.client.stable", "alvr.client"};
    private static final String STORE = "https://www.meta.com/experiences/alvr/7674846229245715/";

    private SteamVrApp() {}

    static boolean installed(Context context) { return launcher(context) != null; }

    /** The connection stays up behind it, since all of its traffic goes that way. */
    static void open(Context context) {
        Intent app = launcher(context);
        if (app != null) context.startActivity(app);
    }

    static void openStore(Context context) {
        try {
            context.startActivity(new Intent(Intent.ACTION_VIEW, Uri.parse(STORE)).addFlags(Intent.FLAG_ACTIVITY_NEW_TASK));
        } catch (ActivityNotFoundException e) {
            // No browser. The panel still says what is missing.
        }
    }

    private static Intent launcher(Context context) {
        for (String name : PACKAGES) {
            Intent app = context.getPackageManager().getLaunchIntentForPackage(name);
            if (app != null) return app;
        }
        return null;
    }
}
