use std::error::Error;
use std::fmt;

use crate::action::{ClearTarget, HintMode, PermAction, ShieldArg, SidebarKind};
use crate::config::ContainerId;
use crate::mode::Mode;
use crate::passwords::PasswordMode;
use crate::permissions::PermissionKind;

pub const MIN_ZOOM: f64 = 0.25;
pub const MAX_ZOOM: f64 = 5.0;

#[derive(Debug, Clone, PartialEq)]
pub enum ZoomArg {
    In,
    Out,
    Reset,
    Set(f64),
}

#[derive(Debug, Clone, PartialEq)]
pub enum ParsedCommand {
    Open(String),
    TabNew(Option<String>),
    TabClose,
    Reload,
    HardReload,
    Back,
    Forward,
    Stop,
    Container(ContainerId),
    Quit,
    Mode(Mode),
    Map {
        modes: String,
        lhs: String,
        rhs: String,
    },
    Unmap {
        modes: String,
        lhs: String,
    },
    Find(String),
    Zoom(ZoomArg),
    Js(bool),
    Shield(ShieldArg),
    ShieldUpdate,
    Pick,
    ClearData(ClearTarget),
    Sidebar(SidebarKind),
    Hint(HintMode),
    Perm(PermAction),
    Bookmark,
    Source,
    Reader,
    ToggleSpellcheck,
    ToggleMute,
    TogglePlayback,
    TogglePin,
    ToggleBookmarkBar,
    OpenLibrary,
    DevTools,
    Password(PasswordMode),
    WhichKey,
    Custom {
        name: String,
        args: Vec<String>,
    },
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum CommandParseError {
    Empty,
    MissingArg(&'static str),
    InvalidArg { cmd: &'static str, detail: String },
}

impl fmt::Display for CommandParseError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            CommandParseError::Empty => f.write_str("empty command"),
            CommandParseError::MissingArg(cmd) => write!(f, ":{cmd} requires an argument"),
            CommandParseError::InvalidArg { cmd, detail } => {
                write!(f, "invalid argument for :{cmd}: {detail}")
            }
        }
    }
}

impl Error for CommandParseError {}

pub fn parse_command(line: &str) -> Result<ParsedCommand, CommandParseError> {
    let line = line.trim();
    let trimmed = line.strip_prefix(':').unwrap_or(line).trim();
    if trimmed.is_empty() {
        return Err(CommandParseError::Empty);
    }

    let (raw_name, rest) = match trimmed.find(char::is_whitespace) {
        Some(pos) => (&trimmed[..pos], trimmed[pos..].trim()),
        None => (trimmed, ""),
    };
    let name = raw_name.to_ascii_lowercase();

    match name.as_str() {
        "open" | "o" => {
            if rest.is_empty() {
                return Err(CommandParseError::MissingArg("open"));
            }
            Ok(ParsedCommand::Open(rest.to_string()))
        }
        "tabnew" | "t" => Ok(ParsedCommand::TabNew(if rest.is_empty() {
            None
        } else {
            Some(rest.to_string())
        })),
        "tabclose" | "tc" => Ok(ParsedCommand::TabClose),
        "reload" => Ok(ParsedCommand::Reload),
        "hardreload" => Ok(ParsedCommand::HardReload),
        "back" => Ok(ParsedCommand::Back),
        "forward" => Ok(ParsedCommand::Forward),
        "stop" => Ok(ParsedCommand::Stop),
        "container" => {
            if rest.is_empty() {
                return Err(CommandParseError::MissingArg("container"));
            }
            let id = ContainerId::new(rest).map_err(|e| CommandParseError::InvalidArg {
                cmd: "container",
                detail: e.to_string(),
            })?;
            Ok(ParsedCommand::Container(id))
        }
        "quit" | "q" => Ok(ParsedCommand::Quit),
        "mode" => {
            if rest.is_empty() {
                return Err(CommandParseError::MissingArg("mode"));
            }
            let mode = Mode::parse(rest).ok_or_else(|| CommandParseError::InvalidArg {
                cmd: "mode",
                detail: format!("unknown mode '{rest}'"),
            })?;
            Ok(ParsedCommand::Mode(mode))
        }
        "map" => {
            let parts = split_args(rest);
            if parts.len() < 3 {
                return Err(CommandParseError::MissingArg("map <modes> <lhs> <rhs>"));
            }
            Ok(ParsedCommand::Map {
                modes: parts[0].clone(),
                lhs: parts[1].clone(),
                rhs: parts[2..].join(" "),
            })
        }
        "unmap" => {
            let parts = split_args(rest);
            if parts.len() != 2 {
                return Err(CommandParseError::MissingArg("unmap <modes> <lhs>"));
            }
            Ok(ParsedCommand::Unmap {
                modes: parts[0].clone(),
                lhs: parts[1].clone(),
            })
        }
        "find" => Ok(ParsedCommand::Find(rest.to_string())),
        "zoom" => match rest.to_ascii_lowercase().as_str() {
            "" | "reset" | "1" | "100%" => Ok(ParsedCommand::Zoom(ZoomArg::Reset)),
            "in" | "+" => Ok(ParsedCommand::Zoom(ZoomArg::In)),
            "out" | "-" => Ok(ParsedCommand::Zoom(ZoomArg::Out)),
            other => {
                let factor = if let Some(pct) = other.strip_suffix('%') {
                    pct.parse::<f64>().ok().map(|v| v / 100.0)
                } else {
                    other.parse::<f64>().ok()
                };
                match factor {
                    Some(v) if v.is_finite() && (MIN_ZOOM..=MAX_ZOOM).contains(&v) => {
                        Ok(ParsedCommand::Zoom(ZoomArg::Set(v)))
                    }
                    _ => Err(CommandParseError::InvalidArg {
                        cmd: "zoom",
                        detail: format!(
                            "expected in, out, reset, or {MIN_ZOOM:.2}..{MAX_ZOOM:.1} (got '{rest}')"
                        ),
                    }),
                }
            }
        },
        "js" => match rest.to_ascii_lowercase().as_str() {
            "on" | "true" | "enable" | "1" => Ok(ParsedCommand::Js(true)),
            "off" | "false" | "disable" | "0" => Ok(ParsedCommand::Js(false)),
            _ => Err(CommandParseError::InvalidArg {
                cmd: "js",
                detail: format!("expected on or off (got '{rest}')"),
            }),
        },
        "shield" => match rest.to_ascii_lowercase().as_str() {
            "" | "toggle" => Ok(ParsedCommand::Shield(ShieldArg::Toggle)),
            "on" | "true" | "enable" | "1" => Ok(ParsedCommand::Shield(ShieldArg::On)),
            "off" | "false" | "disable" | "0" => Ok(ParsedCommand::Shield(ShieldArg::Off)),
            "update" | "refresh" => Ok(ParsedCommand::ShieldUpdate),
            _ => Err(CommandParseError::InvalidArg {
                cmd: "shield",
                detail: format!("expected on, off, toggle, or update (got '{rest}')"),
            }),
        },
        "pick" | "picker" => Ok(ParsedCommand::Pick),
        "history" => {
            if rest.is_empty() {
                Ok(ParsedCommand::Sidebar(SidebarKind::History))
            } else if rest.eq_ignore_ascii_case("clear") {
                Ok(ParsedCommand::ClearData(ClearTarget::History))
            } else {
                Err(CommandParseError::InvalidArg {
                    cmd: "history",
                    detail: format!("expected 'clear' (got '{rest}')"),
                })
            }
        }
        "cookies" => {
            if rest.eq_ignore_ascii_case("clear") {
                Ok(ParsedCommand::ClearData(ClearTarget::Cookies))
            } else if rest.is_empty() {
                Err(CommandParseError::MissingArg("cookies <clear>"))
            } else {
                Err(CommandParseError::InvalidArg {
                    cmd: "cookies",
                    detail: format!("expected 'clear' (got '{rest}')"),
                })
            }
        }
        "cache" => {
            if rest.eq_ignore_ascii_case("clear") {
                Ok(ParsedCommand::ClearData(ClearTarget::Cache))
            } else if rest.is_empty() {
                Err(CommandParseError::MissingArg("cache <clear>"))
            } else {
                Err(CommandParseError::InvalidArg {
                    cmd: "cache",
                    detail: format!("expected 'clear' (got '{rest}')"),
                })
            }
        }
        "clear" => {
            if rest.is_empty() {
                Err(CommandParseError::MissingArg(
                    "clear <history|cookies|cache|session|all>",
                ))
            } else {
                let target =
                    ClearTarget::parse(rest).ok_or_else(|| CommandParseError::InvalidArg {
                        cmd: "clear",
                        detail: format!(
                            "expected history, cookies, cache, session, or all (got '{rest}')"
                        ),
                    })?;
                Ok(ParsedCommand::ClearData(target))
            }
        }
        "bookmarks" => Ok(ParsedCommand::Sidebar(SidebarKind::Bookmarks)),
        "session" => {
            if rest.eq_ignore_ascii_case("clear") {
                Ok(ParsedCommand::ClearData(ClearTarget::Session))
            } else if rest.is_empty() {
                Err(CommandParseError::MissingArg("session <clear>"))
            } else {
                Err(CommandParseError::InvalidArg {
                    cmd: "session",
                    detail: format!("expected 'clear' (got '{rest}')"),
                })
            }
        }
        "session-clear" => Ok(ParsedCommand::ClearData(ClearTarget::Session)),
        "yank-hint" | "yh" => Ok(ParsedCommand::Hint(HintMode::YankText)),
        "yank-link" | "yl" => Ok(ParsedCommand::Hint(HintMode::YankLink)),
        "downloads" => Ok(ParsedCommand::Sidebar(SidebarKind::Downloads)),
        "sidebar" => match rest.to_ascii_lowercase().as_str() {
            "bookmarks" | "bookmark" | "b" => Ok(ParsedCommand::Sidebar(SidebarKind::Bookmarks)),
            "history" | "hist" | "h" => Ok(ParsedCommand::Sidebar(SidebarKind::History)),
            "passwords" | "password" | "pw" | "p" => {
                Ok(ParsedCommand::Sidebar(SidebarKind::Passwords))
            }
            "downloads" | "download" | "dl" | "d" => {
                Ok(ParsedCommand::Sidebar(SidebarKind::Downloads))
            }
            _ => Err(CommandParseError::InvalidArg {
                cmd: "sidebar",
                detail: format!(
                    "expected bookmarks, history, passwords, or downloads (got '{rest}')"
                ),
            }),
        },
        "perm" => {
            let parts = split_args(rest);
            match parts.as_slice() {
                [] => Ok(ParsedCommand::Perm(PermAction::List)),
                [sub] if sub.eq_ignore_ascii_case("list") => {
                    Ok(ParsedCommand::Perm(PermAction::List))
                }
                [sub] if sub.eq_ignore_ascii_case("allow") => {
                    Ok(ParsedCommand::Perm(PermAction::Allow(None)))
                }
                [sub, kind_raw] if sub.eq_ignore_ascii_case("allow") => {
                    let kind = PermissionKind::parse(kind_raw).ok_or_else(|| {
                        CommandParseError::InvalidArg {
                            cmd: "perm",
                            detail: format!("unknown permission '{kind_raw}'"),
                        }
                    })?;
                    Ok(ParsedCommand::Perm(PermAction::Allow(Some(kind))))
                }
                [sub] if sub.eq_ignore_ascii_case("deny") => {
                    Ok(ParsedCommand::Perm(PermAction::Deny(None)))
                }
                [sub, kind_raw] if sub.eq_ignore_ascii_case("deny") => {
                    let kind = PermissionKind::parse(kind_raw).ok_or_else(|| {
                        CommandParseError::InvalidArg {
                            cmd: "perm",
                            detail: format!("unknown permission '{kind_raw}'"),
                        }
                    })?;
                    Ok(ParsedCommand::Perm(PermAction::Deny(Some(kind))))
                }
                _ => Err(CommandParseError::InvalidArg {
                    cmd: "perm",
                    detail: format!("expected allow [kind], deny [kind], or list (got '{rest}')"),
                }),
            }
        }
        "bookmark" => {
            if rest.is_empty() {
                Ok(ParsedCommand::Bookmark)
            } else {
                Err(CommandParseError::InvalidArg {
                    cmd: "bookmark",
                    detail: format!("unexpected argument '{rest}'"),
                })
            }
        }
        "source" | "reload-config" => Ok(ParsedCommand::Source),
        "reader" => {
            if rest.is_empty() {
                Ok(ParsedCommand::Reader)
            } else {
                Err(CommandParseError::InvalidArg {
                    cmd: "reader",
                    detail: format!("unexpected argument '{rest}'"),
                })
            }
        }
        "spell" if rest.is_empty() => Ok(ParsedCommand::ToggleSpellcheck),
        "spell" => Err(CommandParseError::InvalidArg { cmd: "spell", detail: "expected no arguments".into() }),
        "mute" if rest.is_empty() => Ok(ParsedCommand::ToggleMute),
        "mute" => Err(CommandParseError::InvalidArg { cmd: "mute", detail: "expected no arguments".into() }),
        "play" if rest.is_empty() => Ok(ParsedCommand::TogglePlayback),
        "play" => Err(CommandParseError::InvalidArg { cmd: "play", detail: "expected no arguments".into() }),
        "pin" if rest.is_empty() => Ok(ParsedCommand::TogglePin),
        "pin" => Err(CommandParseError::InvalidArg { cmd: "pin", detail: "expected no arguments".into() }),
        "bookmarkbar" if rest.is_empty() => Ok(ParsedCommand::ToggleBookmarkBar),
        "bookmarkbar" => Err(CommandParseError::InvalidArg { cmd: "bookmarkbar", detail: "expected no arguments".into() }),
        "library" if rest.is_empty() => Ok(ParsedCommand::OpenLibrary),
        "library" => Err(CommandParseError::InvalidArg { cmd: "library", detail: "expected no arguments".into() }),
        "devtools" => {
            if rest.is_empty() {
                Ok(ParsedCommand::DevTools)
            } else {
                Err(CommandParseError::InvalidArg {
                    cmd: "devtools",
                    detail: format!("unexpected argument '{rest}'"),
                })
            }
        }
        "pw" | "passwords" => {
            let parts = split_args(rest);
            match parts.as_slice() {
                [sub] if sub == "otp" => Ok(ParsedCommand::Password(PasswordMode::Otp)),
                [sub, arg] if sub == "otp" && arg == "copy" => {
                    Ok(ParsedCommand::Password(PasswordMode::OtpCopy))
                }
                [sub] if sub == "save" => Ok(ParsedCommand::Password(PasswordMode::Save)),
                [sub] if sub == "update" => Ok(ParsedCommand::Password(PasswordMode::Update)),
                [] => Ok(ParsedCommand::Password(PasswordMode::Fill)),
                [sub] if sub.eq_ignore_ascii_case("fill") => {
                    Ok(ParsedCommand::Password(PasswordMode::Fill))
                }
                [sub] if sub.eq_ignore_ascii_case("user") => {
                    Ok(ParsedCommand::Password(PasswordMode::User))
                }
                [sub] if sub.eq_ignore_ascii_case("copy") || sub.eq_ignore_ascii_case("pass") => {
                    Ok(ParsedCommand::Password(PasswordMode::Copy))
                }
                [sub]
                    if sub.eq_ignore_ascii_case("list") || sub.eq_ignore_ascii_case("status") =>
                {
                    Ok(ParsedCommand::Password(PasswordMode::List))
                }
                [sub]
                    if sub.eq_ignore_ascii_case("gen") || sub.eq_ignore_ascii_case("generate") =>
                {
                    Ok(ParsedCommand::Password(PasswordMode::Generate(None)))
                }
                [sub, len_raw]
                    if sub.eq_ignore_ascii_case("gen") || sub.eq_ignore_ascii_case("generate") =>
                {
                    let len = len_raw.parse::<usize>().ok().filter(|&n| n > 0).ok_or_else(
                        || CommandParseError::InvalidArg {
                            cmd: "pw",
                            detail: format!("expected positive length (got '{len_raw}')"),
                        },
                    )?;
                    Ok(ParsedCommand::Password(PasswordMode::Generate(Some(len))))
                }
                _ => Err(CommandParseError::InvalidArg {
                    cmd: "pw",
                    detail: format!(
                        "expected fill, user, copy, save, update, otp [copy], or gen [len] (got '{rest}')"
                    ),
                }),
            }
        }
        "which-key" | "whichkey" | "wk" | "keymaps" | "help" => Ok(ParsedCommand::WhichKey),
        _ => Ok(ParsedCommand::Custom {
            name,
            args: split_args(rest),
        }),
    }
}

fn split_args(input: &str) -> Vec<String> {
    let mut args = Vec::new();
    let mut current = String::new();
    let mut quote: Option<char> = None;
    let mut escaped = false;

    for ch in input.chars() {
        if escaped {
            current.push(ch);
            escaped = false;
            continue;
        }
        if ch == '\\' && quote != Some('\'') {
            escaped = true;
            continue;
        }
        match quote {
            Some(q) if ch == q => quote = None,
            Some(_) => current.push(ch),
            None if ch == '"' || ch == '\'' => quote = Some(ch),
            None if ch.is_whitespace() => {
                if !current.is_empty() {
                    args.push(std::mem::take(&mut current));
                }
            }
            None => current.push(ch),
        }
    }
    if !current.is_empty() {
        args.push(current);
    }
    args
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_builtin_and_custom_commands() {
        assert_eq!(
            parse_command(":o https://example.com").unwrap(),
            ParsedCommand::Open("https://example.com".into())
        );
        assert_eq!(parse_command(":t").unwrap(), ParsedCommand::TabNew(None));
        assert_eq!(
            parse_command("tabnew rust lang").unwrap(),
            ParsedCommand::TabNew(Some("rust lang".into()))
        );
        assert_eq!(parse_command(":tc").unwrap(), ParsedCommand::TabClose);
        assert_eq!(
            parse_command(":container work").unwrap(),
            ParsedCommand::Container(ContainerId::new("work").unwrap())
        );
        assert_eq!(parse_command(":q").unwrap(), ParsedCommand::Quit);
        assert_eq!(parse_command(":mode p").unwrap(), ParsedCommand::Mode(Mode::Passthrough));
        assert_eq!(
            parse_command(":map n <C-k> focus_search").unwrap(),
            ParsedCommand::Map {
                modes: "n".into(),
                lhs: "<C-k>".into(),
                rhs: "focus_search".into(),
            }
        );
        assert_eq!(
            parse_command(":unmap ni <C-q>").unwrap(),
            ParsedCommand::Unmap {
                modes: "ni".into(),
                lhs: "<C-q>".into(),
            }
        );
        assert_eq!(parse_command(":zoom 125%").unwrap(), ParsedCommand::Zoom(ZoomArg::Set(1.25)));
        assert_eq!(parse_command(":js off").unwrap(), ParsedCommand::Js(false));
        assert_eq!(
            parse_command(":shield").unwrap(),
            ParsedCommand::Shield(ShieldArg::Toggle)
        );
        assert_eq!(
            parse_command(":shield on").unwrap(),
            ParsedCommand::Shield(ShieldArg::On)
        );
        assert_eq!(
            parse_command(":shield off").unwrap(),
            ParsedCommand::Shield(ShieldArg::Off)
        );
        assert_eq!(
            parse_command(":shield update").unwrap(),
            ParsedCommand::ShieldUpdate
        );
        assert_eq!(parse_command(":pick").unwrap(), ParsedCommand::Pick);
        assert_eq!(parse_command(":picker").unwrap(), ParsedCommand::Pick);
        assert_eq!(
            parse_command(":history").unwrap(),
            ParsedCommand::Sidebar(SidebarKind::History)
        );
        assert_eq!(
            parse_command(":history clear").unwrap(),
            ParsedCommand::ClearData(ClearTarget::History)
        );
        assert_eq!(
            parse_command(":history   CLEAR").unwrap(),
            ParsedCommand::ClearData(ClearTarget::History)
        );
        assert_eq!(
            parse_command(":cookies clear").unwrap(),
            ParsedCommand::ClearData(ClearTarget::Cookies)
        );
        assert_eq!(
            parse_command(":cache clear").unwrap(),
            ParsedCommand::ClearData(ClearTarget::Cache)
        );
        assert_eq!(
            parse_command(":clear history").unwrap(),
            ParsedCommand::ClearData(ClearTarget::History)
        );
        assert_eq!(
            parse_command(":clear cookies").unwrap(),
            ParsedCommand::ClearData(ClearTarget::Cookies)
        );
        assert_eq!(
            parse_command(":clear cache").unwrap(),
            ParsedCommand::ClearData(ClearTarget::Cache)
        );
        assert_eq!(
            parse_command(":clear session").unwrap(),
            ParsedCommand::ClearData(ClearTarget::Session)
        );
        assert_eq!(
            parse_command(":clear all").unwrap(),
            ParsedCommand::ClearData(ClearTarget::All)
        );
        assert_eq!(
            parse_command(":bookmarks").unwrap(),
            ParsedCommand::Sidebar(SidebarKind::Bookmarks)
        );
        assert_eq!(
            parse_command(":session clear").unwrap(),
            ParsedCommand::ClearData(ClearTarget::Session)
        );
        assert_eq!(
            parse_command(":session-clear").unwrap(),
            ParsedCommand::ClearData(ClearTarget::Session)
        );
        assert_eq!(
            parse_command(":downloads").unwrap(),
            ParsedCommand::Sidebar(SidebarKind::Downloads)
        );
        assert_eq!(
            parse_command(":sidebar bookmarks").unwrap(),
            ParsedCommand::Sidebar(SidebarKind::Bookmarks)
        );
        assert_eq!(
            parse_command(":sidebar history").unwrap(),
            ParsedCommand::Sidebar(SidebarKind::History)
        );
        assert_eq!(
            parse_command(":sidebar passwords").unwrap(),
            ParsedCommand::Sidebar(SidebarKind::Passwords)
        );
        assert_eq!(
            parse_command(":sidebar downloads").unwrap(),
            ParsedCommand::Sidebar(SidebarKind::Downloads)
        );
        assert_eq!(
            parse_command(":yank-hint").unwrap(),
            ParsedCommand::Hint(HintMode::YankText)
        );
        assert_eq!(
            parse_command(":yh").unwrap(),
            ParsedCommand::Hint(HintMode::YankText)
        );
        assert_eq!(
            parse_command(":yank-link").unwrap(),
            ParsedCommand::Hint(HintMode::YankLink)
        );
        assert_eq!(
            parse_command(":yl").unwrap(),
            ParsedCommand::Hint(HintMode::YankLink)
        );
        assert_eq!(
            parse_command(":perm").unwrap(),
            ParsedCommand::Perm(PermAction::List)
        );
        assert_eq!(
            parse_command(":perm list").unwrap(),
            ParsedCommand::Perm(PermAction::List)
        );
        assert_eq!(
            parse_command(":perm allow").unwrap(),
            ParsedCommand::Perm(PermAction::Allow(None))
        );
        assert_eq!(
            parse_command(":perm allow notifications").unwrap(),
            ParsedCommand::Perm(PermAction::Allow(Some(PermissionKind::Notifications)))
        );
        assert_eq!(
            parse_command(":perm deny media").unwrap(),
            ParsedCommand::Perm(PermAction::Deny(Some(PermissionKind::Media)))
        );
        assert_eq!(parse_command(":reload-config").unwrap(), ParsedCommand::Source);
        assert_eq!(parse_command(":reader").unwrap(), ParsedCommand::Reader);
        assert_eq!(parse_command(":devtools").unwrap(), ParsedCommand::DevTools);
        assert_eq!(
            parse_command(":pw").unwrap(),
            ParsedCommand::Password(PasswordMode::Fill)
        );
        assert_eq!(
            parse_command(":pw fill").unwrap(),
            ParsedCommand::Password(PasswordMode::Fill)
        );
        assert_eq!(
            parse_command(":pw user").unwrap(),
            ParsedCommand::Password(PasswordMode::User)
        );
        assert_eq!(
            parse_command(":pw copy").unwrap(),
            ParsedCommand::Password(PasswordMode::Copy)
        );
        assert_eq!(
            parse_command(":pw pass").unwrap(),
            ParsedCommand::Password(PasswordMode::Copy)
        );
        assert_eq!(
            parse_command(":passwords copy").unwrap(),
            ParsedCommand::Password(PasswordMode::Copy)
        );
        assert_eq!(
            parse_command(":pw gen").unwrap(),
            ParsedCommand::Password(PasswordMode::Generate(None))
        );
        assert_eq!(
            parse_command(":pw generate 24").unwrap(),
            ParsedCommand::Password(PasswordMode::Generate(Some(24)))
        );
        assert_eq!(
            parse_command(":pw list").unwrap(),
            ParsedCommand::Password(PasswordMode::List)
        );
        assert_eq!(
            parse_command(":pw status").unwrap(),
            ParsedCommand::Password(PasswordMode::List)
        );
        assert_eq!(parse_command(":help").unwrap(), ParsedCommand::WhichKey);
        assert_eq!(
            parse_command(":which-key").unwrap(),
            ParsedCommand::WhichKey
        );
        assert_eq!(parse_command(":wk").unwrap(), ParsedCommand::WhichKey);
        assert_eq!(parse_command(":keymaps").unwrap(), ParsedCommand::WhichKey);
        assert_eq!(
            parse_command(":work docs \"rust book\"").unwrap(),
            ParsedCommand::Custom {
                name: "work".into(),
                args: vec!["docs".into(), "rust book".into()],
            }
        );
    }

    #[test]
    fn rejects_invalid_commands() {
        assert!(parse_command("   ").is_err());
        assert!(parse_command(":open").is_err());
        assert!(parse_command(":container ../escape").is_err());
        assert!(parse_command(":js maybe").is_err());
        assert!(parse_command(":shield maybe").is_err());
        assert!(parse_command(":session").is_err());
        assert!(parse_command(":session save").is_err());
        assert!(parse_command(":history extra").is_err());
        assert!(parse_command(":history clear extra").is_err());
        assert!(parse_command(":cookies").is_err());
        assert!(parse_command(":cookies list").is_err());
        assert!(parse_command(":cookies clear extra").is_err());
        assert!(parse_command(":cache").is_err());
        assert!(parse_command(":cache list").is_err());
        assert!(parse_command(":cache clear extra").is_err());
        assert_eq!(
            parse_command(":clear"),
            Err(CommandParseError::MissingArg(
                "clear <history|cookies|cache|session|all>"
            ))
        );
        assert!(parse_command(":clear bogus").is_err());
        assert!(parse_command(":clear history extra").is_err());
        assert!(parse_command(":reader extra").is_err());
        assert_eq!(
            parse_command(":devtools extra"),
            Err(CommandParseError::InvalidArg {
                cmd: "devtools",
                detail: "unexpected argument 'extra'".into(),
            })
        );
        assert!(parse_command(":pw foo").is_err());
        assert!(parse_command(":pw gen 0").is_err());
        assert!(parse_command(":pw gen abc").is_err());
        assert!(parse_command(":pw fill extra").is_err());
        assert!(parse_command(":perm bogus").is_err());
        assert!(parse_command(":perm allow bogus").is_err());
        assert!(parse_command(":perm deny bogus").is_err());
        assert!(parse_command(":perm allow notifications extra").is_err());
        assert!(parse_command(":zoom 99").is_err());
    }
}
