package se.vrcu.core.input;

import java.util.HashMap;
import java.util.HashSet;
import java.util.LinkedHashSet;
import java.util.Map;
import java.util.Set;

/**
 * Touches on the keyboard become key presses. Shift, Ctrl, Alt and AltGr stay down after a short tap
 * until the next key, so shortcuts work with one finger. They can also be held as on a real keyboard,
 * and a second tap lets go. The Windows key is never latched, since a tap of it opens the start menu.
 * A held key is sent once, and the host repeats it.
 */
public final class VirtualKeyboard {
    private static final Set<Integer> LATCHING = Set.of(0x2A, 0x36, 0x1D, 0xE01D, 0x38, 0xE038);

    private final InputSink sink;
    private final Map<Integer, Integer> keyOfFinger = new HashMap<>();
    private final Set<Integer> latched = new LinkedHashSet<>();
    /** Held modifiers that another key was pressed with, or that were latched before the touch. */
    private final Set<Integer> spent = new HashSet<>();

    public VirtualKeyboard(InputSink sink) { this.sink = sink; }

    public void onTouch(TouchSurface.Touch t) {
        switch (t.phase()) {
            case DOWN -> {
                SwedishKeyboard.Key key = SwedishKeyboard.at(
                        t.u() / SwedishKeyboard.UNIT, t.v() / SwedishKeyboard.UNIT);
                if (key != null && !keyOfFinger.containsValue(key.scancode())) press(t.finger(), key.scancode());
            }
            case UP -> {
                Integer code = keyOfFinger.remove(t.finger());
                if (code != null) release(code);
            }
            case MOVE -> { }
        }
    }

    private void press(int finger, int code) {
        keyOfFinger.put(finger, code);
        if (LATCHING.contains(code)) {
            if (latched.remove(code)) spent.add(code);
            else sink.key(code, true);
            return;
        }
        for (int held : keyOfFinger.values()) if (LATCHING.contains(held)) spent.add(held);
        sink.key(code, true);
    }

    private void release(int code) {
        if (LATCHING.contains(code) && !spent.remove(code)) {
            latched.add(code);
            return;
        }
        sink.key(code, false);
        // Latched modifiers cover the whole press, so games and shortcuts see a normal combination.
        if (!LATCHING.contains(code)) {
            latched.forEach(m -> sink.key(m, false));
            latched.clear();
        }
    }

    public void clear() {
        keyOfFinger.values().forEach(c -> sink.key(c, false));
        latched.forEach(c -> sink.key(c, false));
        keyOfFinger.clear();
        latched.clear();
        spent.clear();
    }

    /** Scan codes to draw as pressed. */
    public Set<Integer> lit() {
        Set<Integer> all = new HashSet<>(keyOfFinger.values());
        all.addAll(latched);
        return all;
    }
}
