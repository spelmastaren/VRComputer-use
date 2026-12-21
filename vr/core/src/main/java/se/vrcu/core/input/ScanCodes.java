package se.vrcu.core.input;

import java.util.Map;

/** Linux key codes, which Android reports for physical keyboards, as Windows set 1 scan codes. */
public final class ScanCodes {
    private static final Map<Integer, Integer> EXTENDED = Map.ofEntries(
            Map.entry(96, 0xE01C), Map.entry(97, 0xE01D), Map.entry(98, 0xE035), Map.entry(99, 0xE037),
            Map.entry(100, 0xE038), Map.entry(102, 0xE047), Map.entry(103, 0xE048), Map.entry(104, 0xE049),
            Map.entry(105, 0xE04B), Map.entry(106, 0xE04D), Map.entry(107, 0xE04F), Map.entry(108, 0xE050),
            Map.entry(109, 0xE051), Map.entry(110, 0xE052), Map.entry(111, 0xE053), Map.entry(113, 0xE020),
            Map.entry(114, 0xE02E), Map.entry(115, 0xE030), Map.entry(119, SwedishKeyboard.PAUSE),
            Map.entry(125, 0xE05B), Map.entry(126, 0xE05C), Map.entry(127, 0xE05D), Map.entry(163, 0xE019),
            Map.entry(164, 0xE022), Map.entry(165, 0xE010), Map.entry(166, 0xE024));

    private ScanCodes() {}

    /** @return 0 for keys Windows has no code for */
    public static int fromLinux(int code) {
        // Linux took the numbering of the main block straight from set 1.
        if (code >= 1 && code <= 83 || code >= 86 && code <= 88) return code;
        return EXTENDED.getOrDefault(code, 0);
    }
}
