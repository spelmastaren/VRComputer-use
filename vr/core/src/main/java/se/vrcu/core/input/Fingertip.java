package se.vrcu.core.input;

import se.vrcu.core.math.Vec3;

/** Where a fingertip is in one frame. Ids are 0-4 for the left thumb to little finger, 5-9 for the right. */
public record Fingertip(int id, Vec3 position, float radius) {
    public static final int LEFT_INDEX = 1, RIGHT_INDEX = 6;

    /** Thumb, index and middle finger. The others rest on the table and would press by accident. */
    public boolean mayTouch() { return id % 5 <= 2; }
}
