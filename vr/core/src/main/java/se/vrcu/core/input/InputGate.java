package se.vrcu.core.input;

import java.util.LinkedHashSet;
import java.util.Set;

/**
 * The single way out for input. It is open while the host is connected and has given input to the
 * headset, so nothing leaks through while the desktop client is in control. Keys and buttons that
 * are held when it closes are forgotten, and their release is not sent later.
 */
public final class InputGate implements InputSink {
    private final InputSink host;
    private final Set<Integer> keys = new LinkedHashSet<>();
    private final Set<String> buttons = new LinkedHashSet<>();
    private boolean open;

    public InputGate(InputSink host) { this.host = host; }

    public synchronized void setOpen(boolean open) {
        if (!open) {
            keys.clear();
            buttons.clear();
        }
        this.open = open;
    }

    @Override public synchronized void key(int scancode, boolean down) {
        if (!open) return;
        if (down ? keys.add(scancode) : keys.remove(scancode)) host.key(scancode, down);
    }

    @Override public synchronized void moveMouse(int dx, int dy) {
        if (open && (dx != 0 || dy != 0)) host.moveMouse(dx, dy);
    }

    @Override public synchronized void mouseButton(String button, boolean down) {
        if (!open) return;
        if (down ? buttons.add(button) : buttons.remove(button)) host.mouseButton(button, down);
    }

    @Override public synchronized void wheel(int dx, int dy) {
        if (open && (dx != 0 || dy != 0)) host.wheel(dx, dy);
    }

    /** Lets go of everything that is held, for when a device is unplugged or the app loses focus. */
    public synchronized void releaseAll() {
        for (int key : Set.copyOf(keys)) key(key, false);
        for (String button : Set.copyOf(buttons)) mouseButton(button, false);
    }
}
