use std::fmt;
use std::ops::BitOr;

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
#[repr(u8)]
pub enum Mode {
    Normal = 0,
    Insert = 1,
    Command = 2,
    Find = 3,
    Passthrough = 4,
    Hint = 5,
}

impl Mode {
    pub const ALL: [Mode; 6] = [
        Mode::Normal,
        Mode::Insert,
        Mode::Command,
        Mode::Find,
        Mode::Passthrough,
        Mode::Hint,
    ];

    pub const fn index(self) -> usize {
        self as usize
    }

    pub const fn bit(self) -> u8 {
        1u8 << (self as u8)
    }

    pub const fn short_label(self) -> &'static str {
        match self {
            Mode::Normal => "N",
            Mode::Insert => "I",
            Mode::Command => "C",
            Mode::Find => "F",
            Mode::Passthrough => "P",
            Mode::Hint => "H",
        }
    }

    pub const fn name(self) -> &'static str {
        match self {
            Mode::Normal => "normal",
            Mode::Insert => "insert",
            Mode::Command => "command",
            Mode::Find => "find",
            Mode::Passthrough => "passthrough",
            Mode::Hint => "hint",
        }
    }

    pub fn parse(spec: &str) -> Option<Self> {
        match spec.trim().to_ascii_lowercase().as_str() {
            "n" | "normal" => Some(Mode::Normal),
            "i" | "insert" => Some(Mode::Insert),
            "c" | "cmd" | "command" => Some(Mode::Command),
            "f" | "find" => Some(Mode::Find),
            "p" | "pass" | "passthrough" => Some(Mode::Passthrough),
            "h" | "hint" => Some(Mode::Hint),
            _ => None,
        }
    }
}

impl fmt::Display for Mode {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.name())
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default)]
pub struct ModeMask(u8);

impl ModeMask {
    pub const NONE: Self = Self(0);
    pub const ALL: Self = Self(
        Mode::Normal.bit()
            | Mode::Insert.bit()
            | Mode::Command.bit()
            | Mode::Find.bit()
            | Mode::Passthrough.bit()
            | Mode::Hint.bit(),
    );
    pub const NORMAL: Self = Self(Mode::Normal.bit());
    pub const INSERT: Self = Self(Mode::Insert.bit());
    pub const COMMAND: Self = Self(Mode::Command.bit());
    pub const FIND: Self = Self(Mode::Find.bit());
    pub const PASSTHROUGH: Self = Self(Mode::Passthrough.bit());
    pub const HINT: Self = Self(Mode::Hint.bit());
    pub const NORMAL_INSERT: Self = Self(Mode::Normal.bit() | Mode::Insert.bit());

    pub const fn from_mode(mode: Mode) -> Self {
        Self(mode.bit())
    }

    pub const fn contains(self, mode: Mode) -> bool {
        (self.0 & mode.bit()) != 0
    }

    pub fn insert(&mut self, mode: Mode) {
        self.0 |= mode.bit();
    }

    pub const fn union(self, other: Self) -> Self {
        Self(self.0 | other.0)
    }

    pub const fn is_empty(self) -> bool {
        self.0 == 0
    }

    pub fn iter(self) -> impl Iterator<Item = Mode> {
        Mode::ALL.into_iter().filter(move |m| self.contains(*m))
    }

    pub fn parse(spec: &str) -> Option<Self> {
        let trimmed = spec.trim();
        if trimmed.is_empty() {
            return None;
        }
        if trimmed == "*" || trimmed.eq_ignore_ascii_case("all") {
            return Some(Self::ALL);
        }
        if let Some(single) = Mode::parse(trimmed) {
            return Some(Self::from_mode(single));
        }
        let mut mask = Self::NONE;
        for ch in trimmed.chars() {
            let mode = match ch.to_ascii_lowercase() {
                'n' => Mode::Normal,
                'i' => Mode::Insert,
                'c' => Mode::Command,
                'f' => Mode::Find,
                'p' => Mode::Passthrough,
                'h' => Mode::Hint,
                _ => return None,
            };
            mask.insert(mode);
        }
        if mask.is_empty() { None } else { Some(mask) }
    }

    pub fn parse_list<I, S>(items: I) -> Option<Self>
    where
        I: IntoIterator<Item = S>,
        S: AsRef<str>,
    {
        let mut mask = Self::NONE;
        for item in items {
            mask = mask.union(Self::parse(item.as_ref())?);
        }
        if mask.is_empty() { None } else { Some(mask) }
    }
}

impl BitOr for ModeMask {
    type Output = Self;

    fn bitor(self, rhs: Self) -> Self::Output {
        self.union(rhs)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_single_combined_wildcard_and_list_modes() {
        assert_eq!(ModeMask::parse("n"), Some(ModeMask::NORMAL));
        assert_eq!(ModeMask::parse("ni"), Some(ModeMask::NORMAL_INSERT));
        assert_eq!(ModeMask::parse("*"), Some(ModeMask::ALL));
        assert_eq!(
            ModeMask::parse_list(["normal", "f", "p"]),
            Some(ModeMask::NORMAL | ModeMask::FIND | ModeMask::PASSTHROUGH)
        );
        assert_eq!(Mode::parse("h"), Some(Mode::Hint));
        assert_eq!(Mode::parse("hint"), Some(Mode::Hint));
        assert_eq!(Mode::Hint.short_label(), "H");
        assert_eq!(Mode::Hint.name(), "hint");
        assert_eq!(ModeMask::parse("h"), Some(ModeMask::HINT));
        assert_eq!(
            ModeMask::parse("nh"),
            Some(ModeMask::NORMAL | ModeMask::HINT)
        );
        assert!(ModeMask::ALL.contains(Mode::Hint));
        assert_eq!(ModeMask::parse("z"), None);
        assert_eq!(ModeMask::parse(""), None);
    }
}
