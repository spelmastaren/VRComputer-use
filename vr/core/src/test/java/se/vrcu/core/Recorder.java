package se.vrcu.core;

import java.util.ArrayList;
import java.util.List;
import se.vrcu.core.input.InputSink;

/** Writes down what would have been sent to the host. */
public class Recorder implements InputSink {
    public final List<String> log = new ArrayList<>();
    public int mouseX, mouseY, wheelX, wheelY;

    @Override public void key(int scancode, boolean down) { log.add((down ? "+" : "-") + Integer.toHexString(scancode)); }
    @Override public void moveMouse(int dx, int dy) { mouseX += dx; mouseY += dy; }
    @Override public void mouseButton(String button, boolean down) { log.add((down ? "+" : "-") + button); }
    @Override public void wheel(int dx, int dy) { wheelX += dx; wheelY += dy; }
}
