use std::collections::{BTreeMap, HashSet};

const MAX_LINK_DEPTH: usize = VALID_HIGHLIGHT_GROUPS.len();

pub const VALID_HIGHLIGHT_GROUPS: &[&str] = &[
    "Normal",
    "ModeNormal",
    "ModeInsert",
    "ModeCommand",
    "ModeFind",
    "ModeHint",
    "ModePassthrough",
    "StatusLine",
    "TabLine",
    "TabLineSel",
    "ContainerPill",
    "ShieldOff",
    "CommandPrefix",
    "FindPrefix",
    "HintClick",
    "HintNewTab",
    "HintYankText",
    "HintYankLink",
    "LinkFindMatch",
    "LinkFindActive",
];

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Highlight {
    pub fg: Option<String>,
    pub bg: Option<String>,
    pub border: Option<String>,
    pub bold: Option<bool>,
    pub radius: Option<u16>,
    pub font_size: Option<u16>,
    pub font_family: Option<String>,
    pub link: Option<String>,
}

impl Highlight {
    pub fn validate(&self) -> Result<(), String> {
        for (field, val) in [
            ("fg", self.fg.as_deref()),
            ("bg", self.bg.as_deref()),
            ("border", self.border.as_deref()),
        ] {
            if let Some(color) = val
                && !is_valid_hex_color(color)
            {
                return Err(format!(
                    "invalid {field} color '{color}' (expected #rgb, #rrggbb, or #rrggbbaa)"
                ));
            }
        }
        if let Some(radius) = self.radius
            && radius > 24
        {
            return Err(format!("invalid radius {radius} (expected 0..=24)"));
        }
        if let Some(size) = self.font_size
            && !(8..=32).contains(&size)
        {
            return Err(format!("invalid font_size {size} (expected 8..=32)"));
        }
        if let Some(ref family) = self.font_family
            && !is_valid_font_family(family)
        {
            return Err(format!(
                "invalid font_family '{family}' (allowed: letters, digits, space, -, _, ., ,)"
            ));
        }
        if let Some(ref target) = self.link
            && !is_valid_group(target)
        {
            return Err(format!("unknown highlight link target '{target}'"));
        }
        Ok(())
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Highlights {
    groups: BTreeMap<String, Highlight>,
}

impl Default for Highlights {
    fn default() -> Self {
        Self::with_defaults()
    }
}

impl Highlights {
    pub fn with_defaults() -> Self {
        let mut groups = BTreeMap::new();
        let insert = |map: &mut BTreeMap<String, Highlight>, name: &str, hl: Highlight| {
            map.insert(name.to_string(), hl);
        };

        // Base chrome & bars (Mathias Neovim palette)
        insert(
            &mut groups,
            "Normal",
            Highlight {
                fg: Some("#bbbbbb".to_string()),
                bg: Some("#000000".to_string()),
                font_size: Some(14),
                font_family: Some("JetBrainsMono Nerd Font Mono, JetBrainsMono Nerd Font, monospace".to_string()),
                ..Highlight::default()
            },
        );
        insert(
            &mut groups,
            "ModeNormal",
            Highlight {
                fg: Some("#000000".to_string()),
                bg: Some("#67d9f0".to_string()),
                bold: Some(true),
                ..Highlight::default()
            },
        );
        insert(
            &mut groups,
            "ModeInsert",
            Highlight {
                fg: Some("#000000".to_string()),
                bg: Some("#a6e32d".to_string()),
                bold: Some(true),
                ..Highlight::default()
            },
        );
        insert(
            &mut groups,
            "ModeCommand",
            Highlight {
                fg: Some("#000000".to_string()),
                bg: Some("#fc951e".to_string()),
                bold: Some(true),
                ..Highlight::default()
            },
        );
        insert(
            &mut groups,
            "ModeFind",
            Highlight {
                fg: Some("#000000".to_string()),
                bg: Some("#c48dff".to_string()),
                bold: Some(true),
                ..Highlight::default()
            },
        );
        insert(
            &mut groups,
            "ModeHint",
            Highlight {
                fg: Some("#000000".to_string()),
                bg: Some("#fa2573".to_string()),
                bold: Some(true),
                ..Highlight::default()
            },
        );
        insert(
            &mut groups,
            "ModePassthrough",
            Highlight {
                fg: Some("#000000".to_string()),
                bg: Some("#e52222".to_string()),
                bold: Some(true),
                ..Highlight::default()
            },
        );
        insert(
            &mut groups,
            "StatusLine",
            Highlight {
                fg: Some("#bbbbbb".to_string()),
                bg: Some("#000000".to_string()),
                ..Highlight::default()
            },
        );
        insert(
            &mut groups,
            "TabLine",
            Highlight {
                fg: Some("#6e6e6e".to_string()),
                bg: Some("#000000".to_string()),
                ..Highlight::default()
            },
        );
        insert(
            &mut groups,
            "TabLineSel",
            Highlight {
                fg: Some("#f2f2f2".to_string()),
                bg: Some("#1a1a1a".to_string()),
                border: Some("#67d9f0".to_string()),
                bold: Some(true),
                ..Highlight::default()
            },
        );
        insert(
            &mut groups,
            "ContainerPill",
            Highlight {
                fg: Some("#c48dff".to_string()),
                bg: Some("#1a1a1a".to_string()),
                bold: Some(true),
                ..Highlight::default()
            },
        );
        insert(
            &mut groups,
            "ShieldOff",
            Highlight {
                fg: Some("#ff6b6b".to_string()),
                bg: Some("#3a1216".to_string()),
                bold: Some(true),
                ..Highlight::default()
            },
        );
        insert(
            &mut groups,
            "CommandPrefix",
            Highlight {
                fg: Some("#fc951e".to_string()),
                bold: Some(true),
                ..Highlight::default()
            },
        );
        insert(
            &mut groups,
            "FindPrefix",
            Highlight {
                fg: Some("#c48dff".to_string()),
                bold: Some(true),
                ..Highlight::default()
            },
        );

        // Page hint overlays
        insert(
            &mut groups,
            "HintClick",
            Highlight {
                fg: Some("#f2f2f2".to_string()),
                bg: Some("#000000".to_string()),
                border: Some("#f2f2f2".to_string()),
                bold: Some(true),
                radius: Some(0),
                font_size: Some(11),
                font_family: Some("JetBrainsMono Nerd Font Mono, JetBrainsMono Nerd Font, ui-monospace, monospace".to_string()),
                link: None,
            },
        );
        insert(
            &mut groups,
            "HintNewTab",
            Highlight {
                link: Some("HintClick".to_string()),
                ..Highlight::default()
            },
        );
        insert(
            &mut groups,
            "HintYankText",
            Highlight {
                fg: Some("#000000".to_string()),
                bg: Some("#67d9f0".to_string()),
                border: Some("#000000".to_string()),
                bold: Some(true),
                radius: Some(0),
                font_size: Some(11),
                font_family: Some("JetBrainsMono Nerd Font Mono, JetBrainsMono Nerd Font, ui-monospace, monospace".to_string()),
                link: None,
            },
        );
        insert(
            &mut groups,
            "HintYankLink",
            Highlight {
                fg: Some("#000000".to_string()),
                bg: Some("#a6e32d".to_string()),
                border: Some("#000000".to_string()),
                bold: Some(true),
                radius: Some(0),
                font_size: Some(11),
                font_family: Some("JetBrainsMono Nerd Font Mono, JetBrainsMono Nerd Font, ui-monospace, monospace".to_string()),
                link: None,
            },
        );

        // Link-only quick find (')
        insert(
            &mut groups,
            "LinkFindMatch",
            Highlight {
                fg: Some("#111111".to_string()),
                bg: Some("#ffe066".to_string()),
                border: Some("#d97706".to_string()),
                ..Highlight::default()
            },
        );
        insert(
            &mut groups,
            "LinkFindActive",
            Highlight {
                fg: Some("#111111".to_string()),
                bg: Some("#ff922b".to_string()),
                border: Some("#c2410c".to_string()),
                ..Highlight::default()
            },
        );

        Self { groups }
    }

    pub fn set(&mut self, name: &str, mut hl: Highlight) -> Result<(), String> {
        if !is_valid_group(name) {
            return Err(format!(
                "unknown highlight group '{name}' (valid: {})",
                VALID_HIGHLIGHT_GROUPS.join(", ")
            ));
        }
        hl.validate()?;
        if let Some(ref target) = hl.link {
            if self.would_cycle(name, target) {
                return Err(format!("highlight link cycle: '{name}' -> '{target}'"));
            }
            self.groups.insert(name.to_string(), hl);
            return Ok(());
        }

        // Normalize hex colors to lowercase for consistency.
        hl.fg = hl.fg.map(|s| s.to_ascii_lowercase());
        hl.bg = hl.bg.map(|s| s.to_ascii_lowercase());
        hl.border = hl.border.map(|s| s.to_ascii_lowercase());

        // Merge over current resolved definition so partial updates like
        // `b.set_hl("HintClick", { bg = "#67d9f0" })` keep existing fields.
        let mut merged = self.resolve(name);
        merged.link = None;
        if hl.fg.is_some() {
            merged.fg = hl.fg;
        }
        if hl.bg.is_some() {
            merged.bg = hl.bg;
        }
        if hl.border.is_some() {
            merged.border = hl.border;
        }
        if hl.bold.is_some() {
            merged.bold = hl.bold;
        }
        if hl.radius.is_some() {
            merged.radius = hl.radius;
        }
        if hl.font_size.is_some() {
            merged.font_size = hl.font_size;
        }
        if hl.font_family.is_some() {
            merged.font_family = hl.font_family;
        }
        self.groups.insert(name.to_string(), merged);
        Ok(())
    }

    pub fn resolve(&self, name: &str) -> Highlight {
        let mut current = name;
        let mut seen = HashSet::new();
        for _ in 0..=MAX_LINK_DEPTH {
            if !seen.insert(current) {
                break;
            }
            let Some(hl) = self.groups.get(current) else {
                break;
            };
            if let Some(ref target) = hl.link {
                current = target;
            } else {
                return hl.clone();
            }
        }
        Highlight::default()
    }

    fn would_cycle(&self, source: &str, target: &str) -> bool {
        let mut current = target;
        let mut seen = HashSet::new();
        seen.insert(source);
        for _ in 0..=MAX_LINK_DEPTH {
            if !seen.insert(current) {
                return true;
            }
            match self.groups.get(current).and_then(|h| h.link.as_deref()) {
                Some(next) => current = next,
                None => return false,
            }
        }
        true
    }
}

fn is_valid_group(name: &str) -> bool {
    VALID_HIGHLIGHT_GROUPS.contains(&name)
}

fn is_valid_hex_color(raw: &str) -> bool {
    let Some(hex) = raw.strip_prefix('#') else {
        return false;
    };
    matches!(hex.len(), 3 | 6 | 8) && hex.bytes().all(|b| b.is_ascii_hexdigit())
}

fn is_valid_font_family(raw: &str) -> bool {
    let trimmed = raw.trim();
    !trimmed.is_empty()
        && trimmed.len() <= 128
        && trimmed.bytes().all(|b| {
            b.is_ascii_alphanumeric() || matches!(b, b' ' | b'-' | b'_' | b',' | b'.')
        })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn merges_links_and_rejects_invalid_highlights() {
        let mut hls = Highlights::with_defaults();
        assert_eq!(hls.resolve("HintClick").bg.as_deref(), Some("#000000"));
        assert_eq!(hls.resolve("HintNewTab").bg.as_deref(), Some("#000000"));

        // Partial override updates linked HintNewTab automatically.
        hls.set(
            "HintClick",
            Highlight {
                bg: Some("#67D9F0".to_string()),
                fg: Some("#000000".to_string()),
                ..Highlight::default()
            },
        )
        .unwrap();
        let resolved = hls.resolve("HintNewTab");
        assert_eq!(resolved.bg.as_deref(), Some("#67d9f0"));
        assert_eq!(resolved.fg.as_deref(), Some("#000000"));
        assert_eq!(resolved.border.as_deref(), Some("#f2f2f2"));

        // Direct link cycle is rejected.
        assert!(
            hls.set(
                "HintClick",
                Highlight {
                    link: Some("HintNewTab".to_string()),
                    ..Highlight::default()
                }
            )
            .is_err()
        );
        // Invalid colors, font injection, and unknown groups fail loudly.
        assert!(hls.set("NopeGroup", Highlight::default()).is_err());
        assert!(
            hls.set(
                "HintClick",
                Highlight {
                    bg: Some("red; background:url(x)".to_string()),
                    ..Highlight::default()
                }
            )
            .is_err()
        );
        assert!(
            hls.set(
                "Normal",
                Highlight {
                    font_family: Some("Mono\"; } body { display:none".to_string()),
                    ..Highlight::default()
                }
            )
            .is_err()
        );

        // Acyclic link chains longer than 8 hops still resolve consistently.
        let mut chain = Highlights::with_defaults();
        for pair in VALID_HIGHLIGHT_GROUPS[..11].windows(2) {
            chain
                .set(
                    pair[0],
                    Highlight {
                        link: Some(pair[1].to_string()),
                        ..Highlight::default()
                    },
                )
                .unwrap();
        }
        assert_eq!(
            chain.resolve(VALID_HIGHLIGHT_GROUPS[0]),
            chain.resolve(VALID_HIGHLIGHT_GROUPS[10])
        );
    }
}
