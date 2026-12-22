package se.vrcu.core.input;

import java.util.ArrayList;
import java.util.List;

/**
 * A full size Swedish ISO keyboard with 105 keys. Positions are in key units, where one unit is the
 * 19 mm between two letter keys on a real keyboard.
 */
public final class SwedishKeyboard {
    public static final float UNIT = 0.019f;
    public static final float COLUMNS = 22.5f, ROWS = 6.25f;

    /** Pause has no single set 1 code. The protocol names it by its first two bytes. */
    public static final int PAUSE = 0xE11D;

    public record Rect(float x, float y, float w, float h) {
        public boolean contains(float px, float py) { return px >= x && py >= y && px < x + w && py < y + h; }
    }

    /**
     * @param label the plain character or the key's name
     * @param shift the character with Shift, or empty
     * @param altGr the character with AltGr, or empty
     * @param areas one rectangle, or two for the L shaped Enter
     */
    public record Key(int scancode, String label, String shift, String altGr, List<Rect> areas) {
        public boolean contains(float x, float y) { return areas.stream().anyMatch(r -> r.contains(x, y)); }
    }

    public static final List<Key> KEYS = build();

    private SwedishKeyboard() {}

    public static Key at(float x, float y) {
        for (Key k : KEYS) if (k.contains(x, y)) return k;
        return null;
    }

    public static Key byScancode(int scancode) {
        for (Key k : KEYS) if (k.scancode == scancode) return k;
        throw new IllegalArgumentException("no key " + scancode);
    }

    private static final class Row {
        final List<Key> keys;
        final float y;
        float x;

        Row(List<Key> keys, float x, float y) {
            this.keys = keys;
            this.x = x;
            this.y = y;
        }

        Row gap(float w) {
            x += w;
            return this;
        }

        Row key(int scancode, String label, float w) { return key(scancode, label, "", "", w, 1); }

        Row key(int scancode, String label, String shift, String altGr) {
            return key(scancode, label, shift, altGr, 1, 1);
        }

        Row key(int scancode, String label, String shift, String altGr, float w, float h) {
            keys.add(new Key(scancode, label, shift, altGr, List.of(new Rect(x, y, w, h))));
            x += w;
            return this;
        }

        Row letters(int firstScancode, String letters) {
            for (int i = 0; i < letters.length(); i++) {
                key(firstScancode + i, letters.substring(i, i + 1).toUpperCase(java.util.Locale.ROOT), 1);
            }
            return this;
        }
    }

    private static List<Key> build() {
        List<Key> k = new ArrayList<>();
        float nav = 15.25f, pad = 18.5f;

        Row f = new Row(k, 0, 0).key(0x01, "Esc", 1).gap(1);
        for (int i = 0; i < 12; i++) {
            if (i == 4 || i == 8) f.gap(0.5f);
            f.key(i < 10 ? 0x3B + i : 0x57 + i - 10, "F" + (i + 1), 1);
        }
        new Row(k, nav, 0).key(0xE037, "PrtSc", 1).key(0x46, "ScrLk", 1).key(PAUSE, "Paus", 1);

        new Row(k, 0, 1.25f).key(0x29, "§", "½", "")
                .key(0x02, "1", "!", "").key(0x03, "2", "\"", "@").key(0x04, "3", "#", "£")
                .key(0x05, "4", "¤", "$").key(0x06, "5", "%", "€").key(0x07, "6", "&", "")
                .key(0x08, "7", "/", "{").key(0x09, "8", "(", "[").key(0x0A, "9", ")", "]")
                .key(0x0B, "0", "=", "}").key(0x0C, "+", "?", "\\").key(0x0D, "´", "`", "")
                .key(0x0E, "⌫", 2);
        new Row(k, nav, 1.25f).key(0xE052, "Ins", 1).key(0xE047, "Home", 1).key(0xE049, "PgUp", 1);
        new Row(k, pad, 1.25f).key(0x45, "Num", 1).key(0xE035, "/", 1).key(0x37, "*", 1).key(0x4A, "-", 1);

        new Row(k, 0, 2.25f).key(0x0F, "Tab", 1.5f).letters(0x10, "qw")
                .key(0x12, "E", "", "€").letters(0x13, "rtyuiop")
                .key(0x1A, "Å", "", "").key(0x1B, "¨", "^", "~");
        k.add(new Key(0x1C, "Enter", "", "", List.of(
                new Rect(13.5f, 2.25f, 1.5f, 1), new Rect(13.75f, 3.25f, 1.25f, 1))));
        new Row(k, nav, 2.25f).key(0xE053, "Del", 1).key(0xE04F, "End", 1).key(0xE051, "PgDn", 1);
        new Row(k, pad, 2.25f).key(0x47, "7", 1).key(0x48, "8", 1).key(0x49, "9", 1)
                .key(0x4E, "+", "", "", 1, 2);

        new Row(k, 0, 3.25f).key(0x3A, "Caps", 1.75f).letters(0x1E, "asdfghjkl")
                .key(0x27, "Ö", "", "").key(0x28, "Ä", "", "").key(0x2B, "'", "*", "");
        new Row(k, pad, 3.25f).key(0x4B, "4", 1).key(0x4C, "5", 1).key(0x4D, "6", 1);

        new Row(k, 0, 4.25f).key(0x2A, "Shift", 1.25f).key(0x56, "<", ">", "|").letters(0x2C, "zxcvbn")
                .key(0x32, "M", "", "µ").key(0x33, ",", ";", "").key(0x34, ".", ":", "")
                .key(0x35, "-", "_", "").key(0x36, "Shift", 2.75f);
        new Row(k, nav + 1, 4.25f).key(0xE048, "↑", 1);
        new Row(k, pad, 4.25f).key(0x4F, "1", 1).key(0x50, "2", 1).key(0x51, "3", 1)
                .key(0xE01C, "Enter", "", "", 1, 2);

        new Row(k, 0, 5.25f).key(0x1D, "Ctrl", 1.25f).key(0xE05B, "Win", 1.25f).key(0x38, "Alt", 1.25f)
                .key(0x39, "", 6.25f).key(0xE038, "Alt Gr", 1.25f).key(0xE05C, "Win", 1.25f)
                .key(0xE05D, "Meny", 1.25f).key(0xE01D, "Ctrl", 1.25f);
        new Row(k, nav, 5.25f).key(0xE04B, "←", 1).key(0xE050, "↓", 1).key(0xE04D, "→", 1);
        new Row(k, pad, 5.25f).key(0x52, "0", 2).key(0x53, ",", 1);
        return List.copyOf(k);
    }
}
