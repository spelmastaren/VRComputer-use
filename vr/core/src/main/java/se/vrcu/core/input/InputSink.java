package se.vrcu.core.input;

/** Input on its way to the host. */
public interface InputSink {
    /** Windows set 1 scan code, with extended keys as 0xE0xx. */
    void key(int scancode, boolean down);
    void moveMouse(int dx, int dy);
    /** left, right, middle, x1 or x2. */
    void mouseButton(String button, boolean down);
    /** 120 per notch. Positive is up and right. */
    void wheel(int dx, int dy);
}
