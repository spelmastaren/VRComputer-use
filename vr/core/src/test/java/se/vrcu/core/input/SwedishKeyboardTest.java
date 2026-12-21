package se.vrcu.core.input;

import static org.junit.jupiter.api.Assertions.*;

import java.util.HashSet;
import java.util.Set;
import org.junit.jupiter.api.Test;
import se.vrcu.core.input.SwedishKeyboard.*;

class SwedishKeyboardTest {
    @Test void hasAll105KeysOfAFullSizeSwedishKeyboard() {
        assertEquals(105, SwedishKeyboard.KEYS.size());
        Set<Integer> codes = new HashSet<>();
        SwedishKeyboard.KEYS.forEach(k -> assertTrue(codes.add(k.scancode()), k.label() + " is there twice"));
    }

    @Test void keysDoNotOverlapAndStayOnTheKeyboard() {
        for (float y = 0.05f; y < SwedishKeyboard.ROWS; y += 0.1f) {
            for (float x = 0.05f; x < SwedishKeyboard.COLUMNS; x += 0.1f) {
                float px = x, py = y;
                assertTrue(SwedishKeyboard.KEYS.stream().filter(k -> k.contains(px, py)).count() <= 1, x + "," + y);
            }
        }
        for (Key k : SwedishKeyboard.KEYS) for (Rect r : k.areas()) {
            assertTrue(r.x() + r.w() <= SwedishKeyboard.COLUMNS && r.y() + r.h() <= SwedishKeyboard.ROWS, k.label());
        }
    }

    @Test void mainBlockHasNoHoles() {
        for (float y = 1.3f; y < SwedishKeyboard.ROWS; y += 0.1f) {
            for (float x = 0.05f; x < 15; x += 0.1f) assertNotNull(SwedishKeyboard.at(x, y), x + "," + y);
        }
    }

    /** Set 1 codes of the keys that make the keyboard Swedish, by their place on an ISO keyboard. */
    @Test void swedishKeysHaveTheRightCodesAndCharacters() {
        check(0x29, "§", "½", "");
        check(0x03, "2", "\"", "@");
        check(0x05, "4", "¤", "$");
        check(0x08, "7", "/", "{");
        check(0x0B, "0", "=", "}");
        check(0x0C, "+", "?", "\\");
        check(0x0D, "´", "`", "");
        check(0x1A, "Å", "", "");
        check(0x1B, "¨", "^", "~");
        check(0x27, "Ö", "", "");
        check(0x28, "Ä", "", "");
        check(0x2B, "'", "*", "");
        check(0x56, "<", ">", "|");
        check(0x12, "E", "", "€");
        check(0x19, "P", "", "");
        check(0x26, "L", "", "");
        check(0x31, "N", "", "");
        assertEquals("F12", SwedishKeyboard.byScancode(0x58).label());
        assertEquals("F10", SwedishKeyboard.byScancode(0x44).label());
    }

    private static void check(int code, String label, String shift, String altGr) {
        Key k = SwedishKeyboard.byScancode(code);
        assertEquals(label + " " + shift + " " + altGr, k.label() + " " + k.shift() + " " + k.altGr());
    }

    @Test void linuxCodesOfAPhysicalKeyboardMapToEveryKeyOnTheVirtualOne() {
        Set<Integer> reached = new HashSet<>();
        for (int i = 0; i < 256; i++) reached.add(ScanCodes.fromLinux(i));
        for (Key k : SwedishKeyboard.KEYS) assertTrue(reached.contains(k.scancode()), k.label());
        assertEquals(0, ScanCodes.fromLinux(0));
        assertEquals(0, ScanCodes.fromLinux(142));
    }
}
