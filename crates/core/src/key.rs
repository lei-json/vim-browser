use std::error::Error;
use std::fmt;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default)]
pub struct Modifiers {
    pub ctrl: bool,
    pub alt: bool,
    pub shift: bool,
    pub super_key: bool,
}

impl Modifiers {
    pub const fn none() -> Self {
        Self {
            ctrl: false,
            alt: false,
            shift: false,
            super_key: false,
        }
    }

    pub const fn is_empty(self) -> bool {
        !self.ctrl && !self.alt && !self.shift && !self.super_key
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub enum Key {
    Char(char),
    Escape,
    Return,
    Tab,
    Backspace,
    Delete,
    Space,
    Left,
    Right,
    Up,
    Down,
    Home,
    End,
    PageUp,
    PageDown,
    F(u8),
    Named(String),
}

impl fmt::Display for Key {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Key::Char(c) => write!(f, "{c}"),
            Key::Escape => f.write_str("Escape"),
            Key::Return => f.write_str("Return"),
            Key::Tab => f.write_str("Tab"),
            Key::Backspace => f.write_str("Backspace"),
            Key::Delete => f.write_str("Delete"),
            Key::Space => f.write_str("Space"),
            Key::Left => f.write_str("Left"),
            Key::Right => f.write_str("Right"),
            Key::Up => f.write_str("Up"),
            Key::Down => f.write_str("Down"),
            Key::Home => f.write_str("Home"),
            Key::End => f.write_str("End"),
            Key::PageUp => f.write_str("PageUp"),
            Key::PageDown => f.write_str("PageDown"),
            Key::F(n) => write!(f, "F{n}"),
            Key::Named(name) => f.write_str(name),
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub struct KeyChord {
    pub mods: Modifiers,
    pub key: Key,
}

impl KeyChord {
    /// Constructs a canonicalized key chord.
    ///
    /// ASCII uppercase characters normalize to lowercase with `shift = true`,
    /// `' '` normalizes to `Key::Space`, and `'+'` clears `shift` so `<C-+>`,
    /// `Ctrl++`, `<C-Plus>`, and GDK's shifted `plus` keysym all match.
    pub fn new(mut mods: Modifiers, key: Key) -> Self {
        let key = match key {
            Key::Char(' ') => Key::Space,
            Key::Char('+') => {
                mods.shift = false;
                Key::Char('+')
            }
            Key::Char(c) if c.is_ascii_uppercase() => {
                mods.shift = true;
                Key::Char(c.to_ascii_lowercase())
            }
            other => other,
        };
        Self { mods, key }
    }

    pub fn plain(key: Key) -> Self {
        Self::new(Modifiers::none(), key)
    }
}

impl fmt::Display for KeyChord {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        if self.mods.is_empty() {
            return match &self.key {
                Key::Char(c) => write!(f, "{c}"),
                other => write!(f, "{other}"),
            };
        }

        if self.mods.ctrl {
            f.write_str("Ctrl+")?;
        }
        if self.mods.alt {
            f.write_str("Alt+")?;
        }
        if self.mods.super_key {
            f.write_str("Super+")?;
        }

        match &self.key {
            Key::Char(c) if self.mods.shift && c.is_ascii_lowercase() => {
                if !self.mods.ctrl && !self.mods.alt && !self.mods.super_key {
                    write!(f, "{}", c.to_ascii_uppercase())
                } else {
                    write!(f, "Shift+{}", c.to_ascii_uppercase())
                }
            }
            other => {
                if self.mods.shift {
                    f.write_str("Shift+")?;
                }
                write!(f, "{other}")
            }
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub struct KeySeq(pub Vec<KeyChord>);

impl KeySeq {
    pub fn chords(&self) -> &[KeyChord] {
        &self.0
    }

    pub fn is_empty(&self) -> bool {
        self.0.is_empty()
    }
}

impl fmt::Display for KeySeq {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let all_simple = self.0.iter().all(|c| {
            matches!(c.key, Key::Char(_))
                && !c.mods.ctrl
                && !c.mods.alt
                && !c.mods.super_key
        });
        if all_simple {
            for chord in &self.0 {
                if let Key::Char(ch) = chord.key {
                    let rendered = if chord.mods.shift && ch.is_ascii_lowercase() {
                        ch.to_ascii_uppercase()
                    } else {
                        ch
                    };
                    write!(f, "{rendered}")?;
                }
            }
            return Ok(());
        }

        for (i, chord) in self.0.iter().enumerate() {
            if i > 0 {
                f.write_str(" ")?;
            }
            write!(f, "{chord}")?;
        }
        Ok(())
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum KeyParseError {
    Empty,
    UnclosedAngle,
    EmptyToken,
    UnknownKey(String),
    UnknownModifier(String),
    InvalidLeader(String),
}

impl fmt::Display for KeyParseError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            KeyParseError::Empty => f.write_str("empty key sequence"),
            KeyParseError::UnclosedAngle => f.write_str("unclosed '<' in key sequence"),
            KeyParseError::EmptyToken => f.write_str("empty key token"),
            KeyParseError::UnknownKey(k) => write!(f, "unknown key '{k}'"),
            KeyParseError::UnknownModifier(m) => write!(f, "unknown modifier '{m}'"),
            KeyParseError::InvalidLeader(l) => write!(f, "invalid leader '{l}'"),
        }
    }
}

impl Error for KeyParseError {}

pub fn parse_key_seq(spec: &str, leader: &str) -> Result<KeySeq, KeyParseError> {
    parse_key_seq_inner(spec, leader, false)
}

fn parse_key_seq_inner(spec: &str, leader: &str, in_leader: bool) -> Result<KeySeq, KeyParseError> {
    if spec.is_empty() {
        return Err(KeyParseError::Empty);
    }

    if !spec.contains('<') && looks_like_chord_notation(spec) {
        let mut chords = Vec::new();
        for part in spec.split_whitespace() {
            chords.push(parse_plus_chord(part)?);
        }
        if chords.is_empty() {
            return Err(KeyParseError::Empty);
        }
        return Ok(KeySeq(chords));
    }

    let mut chords = Vec::new();
    let mut chars = spec.char_indices().peekable();
    while let Some((idx, ch)) = chars.next() {
        if ch == '<' {
            let start = idx + ch.len_utf8();
            let mut end = None;
            for (next_idx, next_ch) in chars.by_ref() {
                if next_ch == '>' {
                    end = Some(next_idx);
                    break;
                }
            }
            let Some(end_idx) = end else {
                return Err(KeyParseError::UnclosedAngle);
            };
            let token = &spec[start..end_idx];
            if token.is_empty() {
                return Err(KeyParseError::EmptyToken);
            }
            if token.eq_ignore_ascii_case("leader") {
                if in_leader {
                    return Err(KeyParseError::InvalidLeader(leader.to_string()));
                }
                if leader.is_empty() {
                    return Err(KeyParseError::InvalidLeader(leader.to_string()));
                }
                let expanded = parse_key_seq_inner(leader, leader, true)?;
                chords.extend(expanded.0);
            } else {
                chords.push(parse_angle_token(token)?);
            }
        } else {
            chords.push(KeyChord::plain(Key::Char(ch)));
        }
    }

    if chords.is_empty() {
        return Err(KeyParseError::Empty);
    }
    Ok(KeySeq(chords))
}

fn looks_like_chord_notation(spec: &str) -> bool {
    let trimmed = spec.trim();
    if trimmed.is_empty() {
        return false;
    }
    let parts: Vec<&str> = trimmed.split_whitespace().collect();
    parts.iter().all(|part| {
        if part.len() == 1 {
            return false;
        }
        if part.contains('+') {
            return true;
        }
        // Keep `<lt>`/`<gt>` working in angle-bracket syntax without hijacking
        // two-key Vim sequences like `gt` and `gT`.
        if matches!(part.to_ascii_lowercase().as_str(), "lt" | "gt") {
            return false;
        }
        parse_named_key(part).is_some()
    })
}

fn parse_angle_token(token: &str) -> Result<KeyChord, KeyParseError> {
    if token == "-" {
        return Ok(KeyChord::plain(Key::Char('-')));
    }

    let (mods_slice, key_token) = split_delimited_chord(token, '-');
    let mut mods = Modifiers::none();
    for m in mods_slice {
        apply_modifier(&mut mods, m)?;
    }
    let key = parse_key_atom(key_token)?;
    Ok(KeyChord::new(mods, key))
}

fn parse_plus_chord(token: &str) -> Result<KeyChord, KeyParseError> {
    if token == "+" {
        return Ok(KeyChord::plain(Key::Char('+')));
    }

    let (mods_slice, key_token) = split_delimited_chord(token, '+');
    let mut mods = Modifiers::none();
    for m in mods_slice {
        apply_modifier(&mut mods, m)?;
    }
    let key = parse_key_atom(key_token)?;
    Ok(KeyChord::new(mods, key))
}

/// Splits a modifier-delimited chord while keeping a trailing delimiter as the key atom.
///
/// Examples:
/// - `"C-S-t"` with `'-'` -> `(["C", "S"], "t")`
/// - `"C--"` with `'-'` -> `(["C"], "-")`
/// - `"Ctrl++"` with `'+'` -> `(["Ctrl"], "+")`
fn split_delimited_chord(token: &str, sep: char) -> (Vec<&str>, &str) {
    let sep_str = if sep == '-' { "-" } else { "+" };
    let mut parts: Vec<&str> = token.split(sep).collect();

    // A trailing separator like `Ctrl++` or `C--` splits into [..., "", ""].
    if parts.len() >= 2 && parts[parts.len() - 1].is_empty() && parts[parts.len() - 2].is_empty() {
        parts.pop();
        parts.pop();
        return (parts, sep_str);
    }

    let Some(last) = parts.pop() else {
        return (Vec::new(), "");
    };
    (parts, last)
}

fn apply_modifier(mods: &mut Modifiers, token: &str) -> Result<(), KeyParseError> {
    match token.to_ascii_lowercase().as_str() {
        "c" | "ctrl" | "control" => mods.ctrl = true,
        "a" | "alt" | "m" | "meta" => mods.alt = true,
        "s" | "shift" => mods.shift = true,
        "d" | "super" | "cmd" | "win" => mods.super_key = true,
        other => return Err(KeyParseError::UnknownModifier(other.to_string())),
    }
    Ok(())
}

fn parse_key_atom(token: &str) -> Result<Key, KeyParseError> {
    if token.is_empty() {
        return Err(KeyParseError::EmptyToken);
    }
    if let Some(named) = parse_named_key(token) {
        return Ok(named);
    }
    let mut chars = token.chars();
    if let Some(ch) = chars.next()
        && chars.next().is_none()
    {
        return Ok(Key::Char(ch));
    }
    Err(KeyParseError::UnknownKey(token.to_string()))
}

fn parse_named_key(token: &str) -> Option<Key> {
    let lower = token.to_ascii_lowercase();
    if let Some(rest) = lower.strip_prefix('f')
        && !rest.is_empty()
        && rest.bytes().all(|b| b.is_ascii_digit())
        && let Ok(n) = rest.parse::<u8>()
        && (1..=12).contains(&n)
    {
        return Some(Key::F(n));
    }

    match lower.as_str() {
        "esc" | "escape" => Some(Key::Escape),
        "cr" | "enter" | "return" => Some(Key::Return),
        "tab" => Some(Key::Tab),
        "bs" | "backspace" => Some(Key::Backspace),
        "del" | "delete" => Some(Key::Delete),
        "space" => Some(Key::Space),
        "left" => Some(Key::Left),
        "right" => Some(Key::Right),
        "up" => Some(Key::Up),
        "down" => Some(Key::Down),
        "home" => Some(Key::Home),
        "end" => Some(Key::End),
        "pageup" | "pgup" | "page_up" => Some(Key::PageUp),
        "pagedown" | "pgdn" | "page_down" => Some(Key::PageDown),
        "plus" => Some(Key::Char('+')),
        "minus" => Some(Key::Char('-')),
        "lt" => Some(Key::Char('<')),
        "gt" => Some(Key::Char('>')),
        "bar" => Some(Key::Char('|')),
        "bslash" => Some(Key::Char('\\')),
        _ => None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn normalizes_equivalent_ctrl_shift_t_notations() {
        let vim = parse_key_seq("<C-S-t>", " ").unwrap();
        let chord = parse_key_seq("Ctrl+Shift+T", " ").unwrap();
        let upper = parse_key_seq("<C-T>", " ").unwrap();

        let expected = KeySeq(vec![KeyChord {
            mods: Modifiers {
                ctrl: true,
                alt: false,
                shift: true,
                super_key: false,
            },
            key: Key::Char('t'),
        }]);

        assert_eq!(vim, expected);
        assert_eq!(chord, expected);
        assert_eq!(upper, expected);
        assert_eq!(vim.to_string(), "Ctrl+Shift+T");
    }

    #[test]
    fn normalizes_zoom_plus_and_minus_variants() {
        let a = parse_key_seq("<C-+>", " ").unwrap();
        let b = parse_key_seq("Ctrl++", " ").unwrap();
        let c = parse_key_seq("<C-Plus>", " ").unwrap();
        let d = parse_key_seq("<C-S-+>", " ").unwrap();
        assert_eq!(a, b);
        assert_eq!(b, c);
        assert_eq!(c, d);
        assert_eq!(a.0[0].key, Key::Char('+'));
        assert!(!a.0[0].mods.shift);

        let m1 = parse_key_seq("<C-->", " ").unwrap();
        let m2 = parse_key_seq("Ctrl+-", " ").unwrap();
        let m3 = parse_key_seq("<C-Minus>", " ").unwrap();
        assert_eq!(m1, m2);
        assert_eq!(m2, m3);
        assert_eq!(m1.0[0].key, Key::Char('-'));
    }

    #[test]
    fn expands_leader_and_rejects_recursive_leader() {
        let seq = parse_key_seq("<Leader>w", " ").unwrap();
        assert_eq!(
            seq.0,
            vec![KeyChord::plain(Key::Space), KeyChord::plain(Key::Char('w'))]
        );

        assert_eq!(
            parse_key_seq("gt", " ").unwrap().0,
            vec![
                KeyChord::plain(Key::Char('g')),
                KeyChord::plain(Key::Char('t')),
            ]
        );
        assert_eq!(
            parse_key_seq("gT", " ").unwrap().0,
            vec![
                KeyChord::plain(Key::Char('g')),
                KeyChord::plain(Key::Char('T')),
            ]
        );
        assert_eq!(
            parse_key_seq("<gt>", " ").unwrap().0,
            vec![KeyChord::plain(Key::Char('>'))]
        );
        let comma = parse_key_seq("<leader>f", ",").unwrap();
        assert_eq!(
            comma.0,
            vec![
                KeyChord::plain(Key::Char(',')),
                KeyChord::plain(Key::Char('f'))
            ]
        );

        assert_eq!(
            parse_key_seq("<Leader>w", "<Leader>"),
            Err(KeyParseError::InvalidLeader("<Leader>".to_string()))
        );
    }

    #[test]
    fn parses_sequences_and_special_keys() {
        assert_eq!(
            parse_key_seq("gg", " ").unwrap().0,
            vec![
                KeyChord::plain(Key::Char('g')),
                KeyChord::plain(Key::Char('g'))
            ]
        );
        assert_eq!(
            parse_key_seq("G", " ").unwrap().0,
            vec![KeyChord {
                mods: Modifiers {
                    shift: true,
                    ..Modifiers::none()
                },
                key: Key::Char('g'),
            }]
        );
        assert_eq!(
            parse_key_seq("F5", " ").unwrap().0,
            vec![KeyChord::plain(Key::F(5))]
        );
        assert_eq!(
            parse_key_seq("<M-1>", " ").unwrap(),
            parse_key_seq("Alt+1", " ").unwrap()
        );
        assert_eq!(
            parse_key_seq("<A-Left>", " ").unwrap().to_string(),
            "Alt+Left"
        );
        assert_eq!(
            parse_key_seq("<C-S-Del>", " ").unwrap().to_string(),
            "Ctrl+Shift+Delete"
        );
    }

    #[test]
    fn rejects_invalid_specs() {
        assert_eq!(parse_key_seq("", " "), Err(KeyParseError::Empty));
        assert_eq!(parse_key_seq("<C-t", " "), Err(KeyParseError::UnclosedAngle));
        assert_eq!(parse_key_seq("<>", " "), Err(KeyParseError::EmptyToken));
        assert!(matches!(
            parse_key_seq("<Z-t>", " "),
            Err(KeyParseError::UnknownModifier(_))
        ));
        assert!(matches!(
            parse_key_seq("<C-F13>", " "),
            Err(KeyParseError::UnknownKey(_))
        ));
    }
}
