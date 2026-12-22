use browser_core::{Key, KeyChord, Modifiers};
use gtk4::gdk::{Key as GdkKey, ModifierType};

/// Converts a GDK key press event into a canonical `KeyChord`.
///
/// Bare modifier presses return `None` so they never trigger bindings or clear
/// pending prefixes prematurely.
pub fn gdk_to_key_chord(keyval: GdkKey, state: ModifierType) -> Option<KeyChord> {
    if is_modifier_key(keyval) {
        return None;
    }

    let mut mods = Modifiers {
        ctrl: state.contains(ModifierType::CONTROL_MASK),
        alt: state.contains(ModifierType::ALT_MASK),
        shift: state.contains(ModifierType::SHIFT_MASK),
        super_key: state.contains(ModifierType::SUPER_MASK),
    };

    let key = match keyval {
        GdkKey::Escape => Key::Escape,
        GdkKey::Return | GdkKey::KP_Enter => Key::Return,
        GdkKey::Tab => Key::Tab,
        GdkKey::ISO_Left_Tab => {
            mods.shift = true;
            Key::Tab
        }
        GdkKey::BackSpace => Key::Backspace,
        GdkKey::Delete | GdkKey::KP_Delete => Key::Delete,
        GdkKey::space | GdkKey::KP_Space => Key::Space,
        GdkKey::Left | GdkKey::KP_Left => Key::Left,
        GdkKey::Right | GdkKey::KP_Right => Key::Right,
        GdkKey::Up | GdkKey::KP_Up => Key::Up,
        GdkKey::Down | GdkKey::KP_Down => Key::Down,
        GdkKey::Home | GdkKey::KP_Home => Key::Home,
        GdkKey::End | GdkKey::KP_End => Key::End,
        GdkKey::Page_Up | GdkKey::KP_Page_Up => Key::PageUp,
        GdkKey::Page_Down | GdkKey::KP_Page_Down => Key::PageDown,
        GdkKey::KP_Add => {
            mods.shift = false;
            Key::Char('+')
        }
        GdkKey::KP_Subtract => Key::Char('-'),
        GdkKey::KP_0 => Key::Char('0'),
        GdkKey::KP_1 => Key::Char('1'),
        GdkKey::KP_2 => Key::Char('2'),
        GdkKey::KP_3 => Key::Char('3'),
        GdkKey::KP_4 => Key::Char('4'),
        GdkKey::KP_5 => Key::Char('5'),
        GdkKey::KP_6 => Key::Char('6'),
        GdkKey::KP_7 => Key::Char('7'),
        GdkKey::KP_8 => Key::Char('8'),
        GdkKey::KP_9 => Key::Char('9'),
        GdkKey::F1 => Key::F(1),
        GdkKey::F2 => Key::F(2),
        GdkKey::F3 => Key::F(3),
        GdkKey::F4 => Key::F(4),
        GdkKey::F5 => Key::F(5),
        GdkKey::F6 => Key::F(6),
        GdkKey::F7 => Key::F(7),
        GdkKey::F8 => Key::F(8),
        GdkKey::F9 => Key::F(9),
        GdkKey::F10 => Key::F(10),
        GdkKey::F11 => Key::F(11),
        GdkKey::F12 => Key::F(12),
        other => {
            let ch = other.to_unicode()?;
            if ch.is_control() {
                return None;
            }
            // Clear shift on non-alphanumeric ASCII punctuation so layout-shifted
            // keysyms like ':' or '+' match their canonical specs.
            if ch.is_ascii_graphic() && !ch.is_ascii_alphanumeric() {
                mods.shift = false;
            }
            Key::Char(ch)
        }
    };

    Some(KeyChord::new(mods, key))
}

fn is_modifier_key(keyval: GdkKey) -> bool {
    matches!(
        keyval,
        GdkKey::Control_L
            | GdkKey::Control_R
            | GdkKey::Shift_L
            | GdkKey::Shift_R
            | GdkKey::Alt_L
            | GdkKey::Alt_R
            | GdkKey::Meta_L
            | GdkKey::Meta_R
            | GdkKey::Super_L
            | GdkKey::Super_R
            | GdkKey::Hyper_L
            | GdkKey::Hyper_R
            | GdkKey::Caps_Lock
            | GdkKey::Num_Lock
            | GdkKey::ISO_Level3_Shift
            | GdkKey::ISO_Level5_Shift
    )
}
