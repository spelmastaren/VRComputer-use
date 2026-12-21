package com.limelight.utils;

import android.content.Context;
import android.hardware.display.DisplayManager;
import android.view.Display;

/** The one helper Moonlight's decoder needs, without requiring an activity. */
public class UiHelper {
    public static Display getDisplay(Context context) {
        return context.getSystemService(DisplayManager.class).getDisplay(Display.DEFAULT_DISPLAY);
    }
}
