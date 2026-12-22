package com.limelight.preferences;

/**
 * Replaces Moonlight's settings screen class. The decoder only reads these fields, and
 * they are filled in per monitor by the caller.
 */
public class PreferenceConfiguration {
    public enum FormatOption { AUTO, FORCE_AV1, FORCE_HEVC, FORCE_H264 }

    public static final int FRAME_PACING_MIN_LATENCY = 0;
    public static final int FRAME_PACING_BALANCED = 1;
    public static final int FRAME_PACING_CAP_FPS = 2;
    public static final int FRAME_PACING_MAX_SMOOTHNESS = 3;

    public int width, height, fps, bitrate;
    public FormatOption videoFormat = FormatOption.AUTO;
    public int framePacing = FRAME_PACING_MIN_LATENCY;
    public boolean fullRange;
    public boolean enablePerfOverlay;
}
