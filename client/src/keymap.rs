//! Translates Linux key codes to Windows set 1 scancodes.
//!
//! Both describe the position of a key, not its character, so å, ä, ö and the key next to
//! left shift need no special handling: the host's Swedish layout picks the character.

pub fn scancode(linux: u32) -> Option<u32> {
    Some(match linux {
        // The main block, function keys and number pad have the same numbers in both.
        1..=83 | 86..=88 => linux,
        96 => 0xE01C,            // number pad Enter
        97 => 0xE01D,            // right Ctrl
        98 => 0xE035,            // number pad /
        99 => 0xE037,            // Print Screen
        100 => 0xE038,           // Alt Gr
        102 => 0xE047,           // Home
        103 => 0xE048,           // up
        104 => 0xE049,           // Page Up
        105 => 0xE04B,           // left
        106 => 0xE04D,           // right
        107 => 0xE04F,           // End
        108 => 0xE050,           // down
        109 => 0xE051,           // Page Down
        110 => 0xE052,           // Insert
        111 => 0xE053,           // Delete
        113 => 0xE020,           // mute
        114 => 0xE02E,           // volume down
        115 => 0xE030,           // volume up
        117 => 0x59,             // number pad =
        119 => 0xE11D,           // Pause
        121 => 0x7E,             // number pad comma
        125 => 0xE05B,           // left Windows
        126 => 0xE05C,           // right Windows
        127 => 0xE05D,           // menu
        140 => 0xE021,           // calculator
        163 => 0xE019,           // next track
        164 => 0xE022,           // play or pause
        165 => 0xE010,           // previous track
        166 => 0xE024,           // stop
        183..=193 => linux - 83, // F13 to F23
        194 => 0x76,             // F24
        _ => return None,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn swedish_keys_keep_their_positions() {
        // Linux names on the left: LEFTBRACE, APOSTROPHE, SEMICOLON, 102ND, EQUAL, GRAVE.
        for (linux, windows, key) in [
            (26, 0x1A, "å"),
            (40, 0x28, "ä"),
            (39, 0x27, "ö"),
            (86, 0x56, "< > |"),
            (13, 0x0D, "´ `"),
            (41, 0x29, "§ ½"),
            (100, 0xE038, "Alt Gr"),
        ] {
            assert_eq!(scancode(linux), Some(windows), "{key}");
        }
    }

    #[test]
    fn no_two_keys_share_a_scancode() {
        let mut seen = std::collections::HashMap::new();
        for linux in 0..768 {
            if let Some(code) = scancode(linux) {
                assert_eq!(seen.insert(code, linux), None, "scancode {code:#x}");
            }
        }
        assert_eq!((scancode(183), scancode(193)), (Some(0x64), Some(0x6E)));
        assert_eq!(scancode(0), None);
    }
}
