use crate::command::{Builtin, COMMANDS};
use crate::{Mode, Options, PickerItem, PickerKind, parse_origin, rank_picker_items};
use std::collections::HashSet;

#[derive(Debug, PartialEq, Eq)]
pub struct Completion {
    pub line: String,
    pub label: String,
    pub detail: String,
}

fn parts(line: &str) -> (&str, Option<&str>) {
    let trimmed = line.trim_start();
    let input = trimmed.strip_prefix(':').unwrap_or(trimmed).trim_start();
    match input.split_once(char::is_whitespace) {
        Some((name, rest)) => (name, Some(rest.trim_start())),
        None => (input, None),
    }
}

pub fn needs_pages(line: &str) -> bool {
    let (name, rest) = parts(line);
    matches!(
        Builtin::parse(&name.to_ascii_lowercase()),
        Some(Builtin::Open | Builtin::TabNew)
    ) && rest.is_some_and(|q| !q.starts_with('!'))
}

pub(crate) fn complete<'a>(
    line: &str,
    custom: impl Iterator<Item = &'a String>,
    options: &Options,
    pages: &[PickerItem],
    containers: &[String],
) -> Vec<Completion> {
    let (name, rest) = parts(line);
    let lower = name.to_ascii_lowercase();
    let Some(rest) = rest else {
        let prefix = &line[..line.len() - name.len()];
        let mut rows = Vec::new();
        for &(name, aliases, detail) in COMMANDS {
            let label = if name.starts_with(&lower) {
                name
            } else if let Some(alias) = aliases.iter().find(|a| a.starts_with(&lower)) {
                alias
            } else {
                continue;
            };
            rows.push(choice(prefix, label, detail));
        }
        for name in custom {
            if name.starts_with(&lower)
                && Builtin::parse(name).is_none()
                && !name.contains(char::is_whitespace)
                && !name.contains(char::is_control)
            {
                rows.push(choice(prefix, name, "Lua command"));
            }
        }
        let exact = Builtin::parse(&lower);
        let rank = |row: &Completion| exact.is_some() && Builtin::parse(&row.label) != exact;
        rows.sort_by(|a, b| rank(a).cmp(&rank(b)).then_with(|| a.label.cmp(&b.label)));
        return rows;
    };

    let Some(cmd) = Builtin::parse(&lower) else {
        return Vec::new();
    };
    if matches!(cmd, Builtin::Open | Builtin::TabNew) {
        return destinations(line, rest, options, pages);
    }
    let (before, word) = rest.rsplit_once(char::is_whitespace).unwrap_or(("", rest));
    let prefix = &line[..line.len() - word.len()];
    let query = word.to_ascii_lowercase();
    let matches = |label: &&str| label.starts_with(&query);
    let values: &[&str] = match (cmd, before.trim().to_ascii_lowercase().as_str()) {
        (Builtin::Clear, "") => &["history", "cookies", "cache", "session", "all"],
        (Builtin::Cache | Builtin::Cookies | Builtin::History, "") => &["clear"],
        (Builtin::Session, "") => &["clear", "save", "load", "list", "delete"],
        (Builtin::Import, "") => &["firefox"],
        (Builtin::Js, "") => &["on", "off"],
        (Builtin::Shield, "") => &["on", "off", "toggle", "update"],
        (Builtin::Zoom, "") => &["in", "out", "reset"],
        (Builtin::Sidebar, "") => &["bookmarks", "history", "passwords", "downloads"],
        (Builtin::Perm, "") => &["allow", "deny", "list"],
        (Builtin::Perm, "allow" | "deny") => &[
            "notifications",
            "geolocation",
            "media",
            "clipboard",
            "device-info",
            "pointer-lock",
            "javascript",
        ],
        (Builtin::Pw, "") => &[
            "fill", "user", "copy", "save", "update", "otp", "gen", "list",
        ],
        (Builtin::Pw, "otp") => &["copy"],
        (Builtin::Pw, "gen" | "generate") => &["16", "20", "24", "32"],
        (Builtin::Mode | Builtin::Map | Builtin::Unmap, "") => &Mode::ALL.map(Mode::name),
        (Builtin::Container, "") => {
            return containers
                .iter()
                .filter(|c| c.to_ascii_lowercase().starts_with(&query))
                .map(|c| choice(prefix, c, "Container"))
                .collect();
        }
        _ => return Vec::new(),
    };
    values
        .iter()
        .copied()
        .filter(matches)
        .map(|label| choice(prefix, label, name))
        .collect()
}

fn choice(prefix: &str, label: &str, detail: &str) -> Completion {
    Completion {
        line: format!("{prefix}{label}"),
        label: label.to_owned(),
        detail: detail.to_owned(),
    }
}

fn destinations(
    line: &str,
    query: &str,
    options: &Options,
    pages: &[PickerItem],
) -> Vec<Completion> {
    let prefix = &line[..line.len() - query.len()];
    if let Some(bang) = query.strip_prefix('!')
        && !bang.contains(char::is_whitespace)
    {
        let bang = bang.to_ascii_lowercase();
        return options
            .search_bangs
            .keys()
            .filter(|key| key.starts_with(&bang))
            .map(|key| choice(prefix, &format!("!{key} "), "Search shortcut"))
            .collect();
    }
    let mut seen = HashSet::new();
    let mut rows = Vec::new();
    for hit in rank_picker_items(query, pages) {
        let item = &pages[hit.index];
        let kind = match item.kind {
            PickerKind::Bookmark => "Bookmark",
            PickerKind::History => "History",
            PickerKind::Tab => "Tab",
            PickerKind::Mark(_) | PickerKind::Jump(_) | PickerKind::Account => continue,
        };
        if !seen.insert(item.url.as_str())
            || parse_origin(&item.url).is_none()
            || item.url.split_once("://").is_none_or(|(_, rest)| {
                rest.split(['/', '?', '#'])
                    .next()
                    .unwrap_or_default()
                    .contains('@')
            })
        {
            continue;
        }
        rows.push(choice(
            prefix,
            &item.url,
            &format!("{kind}  {}", item.title),
        ));
        if rows.len() == 50 {
            break;
        }
    }
    if !query.is_empty() && !seen.contains(query) {
        rows.push(Completion {
            line: line.to_owned(),
            label: query.to_owned(),
            detail: if crate::url::direct_url(query.trim()).is_some() {
                "Open URL"
            } else {
                "Search"
            }
            .into(),
        });
    }
    rows
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{ParsedCommand, parse_command};

    fn lines(line: &str) -> Vec<String> {
        complete(line, std::iter::empty(), &Options::default(), &[], &[])
            .into_iter()
            .map(|row| row.line)
            .collect()
    }

    #[test]
    fn command_names_aliases_and_argument_boundaries() {
        assert_eq!(lines(":bo"), [":bookmark", ":bookmarks"]);
        assert_eq!(lines(":t"), [":tabnew", ":tabclose"]);
        assert_eq!(lines("  :PASSW"), ["  :passwords"]);
        assert_eq!(lines("pw otp c"), ["pw otp copy"]);
        assert_eq!(
            lines("passwords  gen 2"),
            ["passwords  gen 20", "passwords  gen 24"]
        );
        assert_eq!(lines("perm deny  cl"), ["perm deny  clipboard"]);
        assert_eq!(
            lines("clear "),
            [
                "clear history",
                "clear cookies",
                "clear cache",
                "clear session",
                "clear all"
            ]
        );
        assert_eq!(lines("o !gh"), ["o !gh "]);
        assert!(lines("pw copy ").is_empty());
        assert!(lines("find bo").is_empty());
        assert!(lines("unknown ").is_empty());
        assert!(needs_pages(":t "));
        assert!(!needs_pages(":open !mdn"));
    }

    #[test]
    fn suggestions_parse_as_the_actions_they_advertise() {
        for &(name, aliases, _) in COMMANDS {
            let parsed = parse_command(name);
            assert!(!matches!(parsed, Ok(ParsedCommand::Custom { .. })));
            for alias in aliases {
                assert_eq!(parse_command(alias), parsed);
            }
        }
        for prompt in [
            "clear ",
            "session ",
            "cache ",
            "cookies ",
            "history ",
            "perm ",
            "perm allow ",
            "perm deny ",
            "pw ",
            "pw otp ",
            "pw OTP ",
            "pw gen ",
            "pw GEN ",
            "js ",
            "shield ",
            "sidebar ",
            "mode ",
            "zoom ",
        ] {
            let results = lines(prompt);
            assert!(!results.is_empty());
            for line in results {
                if matches!(
                    line.as_str(),
                    "session save" | "session load" | "session delete"
                ) {
                    assert!(parse_command(&line).is_err(), "{line}");
                    assert!(parse_command(&format!("{line} work")).is_ok(), "{line} work");
                } else {
                    assert!(parse_command(&line).is_ok(), "{line}");
                }
            }
        }
    }

    #[test]
    fn urls_use_local_titles_and_keep_the_original_search() {
        let pages = [
            (PickerKind::History, "https://example.org/"),
            (PickerKind::Bookmark, "https://example.org/"),
            (PickerKind::History, "https://user:pass@example.org/"),
            (PickerKind::History, "file:///tmp/private"),
            (PickerKind::Account, "https://vault.example/"),
        ]
        .map(|(kind, url)| PickerItem {
            kind,
            title: "Rust docs".into(),
            url: url.into(),
            tab_id: None,
        });
        let rows = complete(
            "tabnew Rust d",
            std::iter::empty(),
            &Options::default(),
            &pages,
            &[],
        );
        assert_eq!(rows.len(), 2);
        assert_eq!(rows[0].line, "tabnew https://example.org/");
        assert!(rows[0].detail.starts_with("Bookmark"));
        assert_eq!(rows[1].line, "tabnew Rust d");
        assert_eq!(rows[1].detail, "Search");
        assert_eq!(lines("open 日本語"), ["open 日本語"]);
    }
}
