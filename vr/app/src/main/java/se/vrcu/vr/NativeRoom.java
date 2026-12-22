package se.vrcu.vr;

import android.app.Activity;
import android.view.Surface;

/** The native OpenXR loop. All calls but {@link #requestExit} belong inside its callbacks. */
final class NativeRoom {
    static final int HEAD_FLOATS = 8, TIP_FLOATS = 5, TIPS = 10, PLACEMENT_FLOATS = 9;

    interface Callbacks {
        void onStart();
        /** The room comes in front, or gives way to another app. No frames come while it is away. */
        void onShown(boolean shown);
        /** @param data head position, rotation and a valid flag, then x, y, z, radius and valid per fingertip */
        void onFrame(long nanoTime, float[] data);
    }

    static { System.loadLibrary("vrcu"); }

    private NativeRoom() {}

    /** Returns when the user leaves. @return what went wrong, or null */
    static native String run(Activity activity, Callbacks callbacks);
    static native void requestExit();

    /** @return the surface to draw or decode into, or null if the headset could not make one */
    static native Surface createLayer(int id, int width, int height);
    static native void destroyLayer(int id);
    /** Shows the layer once per placement: position, rotation, width and height. None hides it. */
    static native void placeLayer(int id, int order, float[] placements, int count);
    static native void showSurroundings(boolean show);
}
