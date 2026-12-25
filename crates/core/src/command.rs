use std::error::Error;
use std::fmt;

use crate::action::{ClearTarget, HintMode, PermAction, SessionAction, ShieldArg, SidebarKind};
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
    Session(SessionAction),
    Sidebar(SidebarKind),
    Hint(HintMode),
    Perm(PermAction),
    Bookmark,
    Source,
    Reader,
    ToggleSpellcheck,
    ToggleMute,
    TogglePlayback,
    DeleteMarks(String),
    ListJumps,
    ImportFirefox(Option<String>),
    Hibernate,
    TogglePin,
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

macro_rules! builtin_commands {
    ($($variant:ident => $name:literal $(| $alias:literal)*, $description:literal;)+) => {
        #[derive(Clone, Copy, Debug, PartialEq, Eq)]
        pub(crate) enum Builtin { $($variant,)+ }

        impl Builtin {
            pub(crate) fn parse(name: &str) -> Option<Self> {
                match name {
                    $($name $(| $alias)* => Some(Self::$variant),)+
                    _ => None,
                }
            }
        }

        pub(crate) const COMMANDS: &[(&str, &[&str], &str)] = &[
            $(($name, &[$($alias),*], $description),)+
        ];
    };
}

builtin_commands! {
    Back => "back", "Go back";
    Bookmark => "bookmark", "Save this page";
    Bookmarks => "bookmarks", "Show bookmarks";
    Cache => "cache", "Clear the cache";
    Clear => "clear", "Clear selected browsing data";
    Container => "container", "Switch container";
    Cookies => "cookies", "Clear cookies";
    DelMarks => "delmarks", "Delete named marks";
    DevTools => "devtools", "Toggle developer tools";
    Downloads => "downloads", "Show downloads";
    Find => "find", "Find text on the page";
    Forward => "forward", "Go forward";
    HardReload => "hardreload", "Reload without cache";
    Hibernate => "hibernate", "Unload idle background tabs";
    History => "history", "Show history or clear visits";
    Import => "import", "Import bookmarks and history from Firefox";
    Js => "js", "Control JavaScript for this site";
    Jumps => "jumps", "List jump history";
    Map => "map", "Create a key binding";
    Marks => "marks", "Find and jump to a mark";
    Mode => "mode", "Switch mode";
    Mute => "mute", "Toggle tab audio";
    Open => "open" | "o", "Open a URL or search";
    Perm => "perm", "Manage site permissions";
    Pick => "pick" | "picker", "Search tabs, bookmarks and history";
    Pin => "pin", "Pin or unpin this tab";
    Play => "play", "Play or pause media";
    Pw => "pw" | "passwords", "Manage logins and passwords";
    Quit => "quit" | "q", "Quit the browser";
    Reader => "reader", "Toggle reader mode";
    Reload => "reload", "Reload the page";
    Session => "session", "Manage or clear saved sessions";
    SessionClear => "session-clear", "Clear the saved session";
    Shield => "shield", "Control content blocking";
    Sidebar => "sidebar", "Toggle a sidebar";
    Source => "source" | "reload-config", "Reload Lua configuration";
    Spell => "spell", "Toggle spellchecking";
    Stop => "stop", "Stop loading";
    TabClose => "tabclose" | "tc", "Close this tab";
    TabNew => "tabnew" | "t", "Open a new tab";
    Unmap => "unmap", "Remove a key binding";
    WhichKey => "which-key" | "whichkey" | "wk" | "keymaps" | "help", "Show keyboard shortcuts";
    YankHint => "yank-hint" | "yh", "Copy text using hints";
    YankLink => "yank-link" | "yl", "Copy a link using hints";
    Zoom => "zoom", "Change page zoom";
}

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

    let Some(command) = Builtin::parse(&name) else {
        return Ok(ParsedCommand::Custom { name, args: split_args(rest) });
    };
    match command {
        Builtin::Open => {
            if rest.is_empty() {
                return Err(CommandParseError::MissingArg("open"));
            }
            Ok(ParsedCommand::Open(rest.to_string()))
        }
        Builtin::TabNew => Ok(ParsedCommand::TabNew(if rest.is_empty() {
            None
        } else {
            Some(rest.to_string())
        })),
        Builtin::TabClose => Ok(ParsedCommand::TabClose),
        Builtin::Reload => Ok(ParsedCommand::Reload),
        Builtin::HardReload => Ok(ParsedCommand::HardReload),
        Builtin::Back => Ok(ParsedCommand::Back),
        Builtin::Forward => Ok(ParsedCommand::Forward),
        Builtin::Stop => Ok(ParsedCommand::Stop),
        Builtin::Container => {
            if rest.is_empty() {
                return Err(CommandParseError::MissingArg("container"));
            }
            let id = ContainerId::new(rest).map_err(|e| CommandParseError::InvalidArg {
                cmd: "container",
                detail: e.to_string(),
            })?;
            Ok(ParsedCommand::Container(id))
        }
        Builtin::Quit => Ok(ParsedCommand::Quit),
        Builtin::Mode => {
            if rest.is_empty() {
                return Err(CommandParseError::MissingArg("mode"));
            }
            let mode = Mode::parse(rest).ok_or_else(|| CommandParseError::InvalidArg {
                cmd: "mode",
                detail: format!("unknown mode '{rest}'"),
            })?;
            Ok(ParsedCommand::Mode(mode))
        }
        Builtin::Map => {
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
        Builtin::Unmap => {
            let parts = split_args(rest);
            if parts.len() != 2 {
                return Err(CommandParseError::MissingArg("unmap <modes> <lhs>"));
            }
            Ok(ParsedCommand::Unmap {
                modes: parts[0].clone(),
                lhs: parts[1].clone(),
            })
        }
        Builtin::Find => Ok(ParsedCommand::Find(rest.to_string())),
        Builtin::Zoom => match rest.to_ascii_lowercase().as_str() {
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
        Builtin::Js => match rest.to_ascii_lowercase().as_str() {
            "on" | "true" | "enable" | "1" => Ok(ParsedCommand::Js(true)),
            "off" | "false" | "disable" | "0" => Ok(ParsedCommand::Js(false)),
            _ => Err(CommandParseError::InvalidArg {
                cmd: "js",
                detail: format!("expected on or off (got '{rest}')"),
            }),
        },
        Builtin::Shield => match rest.to_ascii_lowercase().as_str() {
            "" | "toggle" => Ok(ParsedCommand::Shield(ShieldArg::Toggle)),
            "on" | "true" | "enable" | "1" => Ok(ParsedCommand::Shield(ShieldArg::On)),
            "off" | "false" | "disable" | "0" => Ok(ParsedCommand::Shield(ShieldArg::Off)),
            "update" | "refresh" => Ok(ParsedCommand::ShieldUpdate),
            _ => Err(CommandParseError::InvalidArg {
                cmd: "shield",
                detail: format!("expected on, off, toggle, or update (got '{rest}')"),
            }),
        },
        Builtin::Pick => Ok(ParsedCommand::Pick),
        Builtin::History => {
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
        Builtin::Cookies => {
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
        Builtin::Cache => {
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
        Builtin::Clear => {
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
        Builtin::Bookmarks => Ok(ParsedCommand::Sidebar(SidebarKind::Bookmarks)),
        Builtin::Session => {
            let parts = split_args(rest);
            match parts.as_slice() {
                [] => Err(CommandParseError::MissingArg(
                    "session <clear|save|load|list|delete>",
                )),
                [sub] if sub.eq_ignore_ascii_case("clear") => {
                    Ok(ParsedCommand::ClearData(ClearTarget::Session))
                }
                [sub] if sub.eq_ignore_ascii_case("list") => {
                    Ok(ParsedCommand::Session(SessionAction::List))
                }
                [sub, name]
                    if matches!(
                        sub.to_ascii_lowercase().as_str(),
                        "save" | "load" | "delete"
                    ) =>
                {
                    if !crate::history::is_valid_session_name(name) {
                        return Err(CommandParseError::InvalidArg {
                            cmd: "session",
                            detail: format!("invalid session name '{name}'"),
                        });
                    }
                    let action = match sub.to_ascii_lowercase().as_str() {
                        "save" => SessionAction::Save(name.clone()),
                        "load" => SessionAction::Load(name.clone()),
                        "delete" => SessionAction::Delete(name.clone()),
                        _ => unreachable!(),
                    };
                    Ok(ParsedCommand::Session(action))
                }
                _ => Err(CommandParseError::InvalidArg {
                    cmd: "session",
                    detail: format!(
                        "expected 'clear', 'list', or 'save|load|delete <name>' (got '{rest}')"
                    ),
                }),
            }
        }
        Builtin::SessionClear => Ok(ParsedCommand::ClearData(ClearTarget::Session)),
        Builtin::YankHint => Ok(ParsedCommand::Hint(HintMode::YankText)),
        Builtin::YankLink => Ok(ParsedCommand::Hint(HintMode::YankLink)),
        Builtin::Downloads => Ok(ParsedCommand::Sidebar(SidebarKind::Downloads)),
        Builtin::Sidebar => match rest.to_ascii_lowercase().as_str() {
            "bookmarks" | "bookmark" | "b" => Ok(ParsedCommand::Sidebar(SidebarKind::Bookmarks)),
            "history" | "hist" | "h" => Ok(ParsedCommand::Sidebar(SidebarKind::History)),
            "passwords" | "password" | "pw" | "p" => {
                Ok(ParsedCommand::Sidebar(SidebarKind::Passwords))
            }
            "downloads" | "download" | "dl" | "d" => {
                Ok(ParsedCommand::Sidebar(SidebarKind::Downloads))
            }
            "marks" | "mark" | "m" => Ok(ParsedCommand::Sidebar(SidebarKind::Marks)),
            _ => Err(CommandParseError::InvalidArg {
                cmd: "sidebar",
                detail: format!(
                    "expected bookmarks, history, passwords, or downloads (got '{rest}')"
                ),
            }),
        },
        Builtin::Perm => {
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
        Builtin::Bookmark => {
            if rest.is_empty() {
                Ok(ParsedCommand::Bookmark)
            } else {
                Err(CommandParseError::InvalidArg {
                    cmd: "bookmark",
                    detail: format!("unexpected argument '{rest}'"),
                })
            }
        }
        Builtin::Source => Ok(ParsedCommand::Source),
        Builtin::Reader => {
            if rest.is_empty() {
                Ok(ParsedCommand::Reader)
            } else {
                Err(CommandParseError::InvalidArg {
                    cmd: "reader",
                    detail: format!("unexpected argument '{rest}'"),
                })
            }
        }
        Builtin::Spell if rest.is_empty() => Ok(ParsedCommand::ToggleSpellcheck),
        Builtin::Spell => Err(CommandParseError::InvalidArg { cmd: "spell", detail: "expected no arguments".into() }),
        Builtin::Mute if rest.is_empty() => Ok(ParsedCommand::ToggleMute),
        Builtin::Mute => Err(CommandParseError::InvalidArg { cmd: "mute", detail: "expected no arguments".into() }),
        Builtin::Play if rest.is_empty() => Ok(ParsedCommand::TogglePlayback),
        Builtin::Play => Err(CommandParseError::InvalidArg { cmd: "play", detail: "expected no arguments".into() }),
        Builtin::Marks if rest.is_empty() => Ok(ParsedCommand::Sidebar(SidebarKind::Marks)),
        Builtin::Marks => Err(CommandParseError::InvalidArg {
            cmd: "marks",
            detail: "expected no arguments".into(),
        }),
        Builtin::Jumps if rest.is_empty() => Ok(ParsedCommand::ListJumps),
        Builtin::Jumps => Err(CommandParseError::InvalidArg {
            cmd: "jumps",
            detail: "expected no arguments".into(),
        }),
        Builtin::Import => {
            if rest.is_empty() {
                return Err(CommandParseError::MissingArg("import firefox [path]"));
            }
            let (source, path_raw) = match rest.find(char::is_whitespace) {
                Some(pos) => (&rest[..pos], rest[pos..].trim()),
                None => (rest, ""),
            };
            if source.eq_ignore_ascii_case("firefox") {
                Ok(ParsedCommand::ImportFirefox(
                    (!path_raw.is_empty()).then(|| path_raw.to_string()),
                ))
            } else {
                Err(CommandParseError::InvalidArg {
                    cmd: "import",
                    detail: format!("expected 'firefox [path]' (got '{rest}')"),
                })
            }
        }
        Builtin::DelMarks => {
            if rest.is_empty() {
                return Err(CommandParseError::MissingArg("delmarks"));
            }
            let names: String = rest.split_whitespace().collect();
            if !names.bytes().all(|b| b.is_ascii_alphabetic()) {
                return Err(CommandParseError::InvalidArg {
                    cmd: "delmarks",
                    detail: "expected mark letters a-z or A-Z".into(),
                });
            }
            Ok(ParsedCommand::DeleteMarks(names))
        }
        Builtin::Hibernate if rest.is_empty() => Ok(ParsedCommand::Hibernate),
        Builtin::Hibernate => Err(CommandParseError::InvalidArg {
            cmd: "hibernate",
            detail: "expected no arguments".into(),
        }),
        Builtin::Pin if rest.is_empty() => Ok(ParsedCommand::TogglePin),
        Builtin::Pin => Err(CommandParseError::InvalidArg { cmd: "pin", detail: "expected no arguments".into() }),
        Builtin::DevTools => {
            if rest.is_empty() {
                Ok(ParsedCommand::DevTools)
            } else {
                Err(CommandParseError::InvalidArg {
                    cmd: "devtools",
                    detail: format!("unexpected argument '{rest}'"),
                })
            }
        }
        Builtin::Pw => {
            let parts = split_args(rest);
            match parts.as_slice() {
                [sub] if sub.eq_ignore_ascii_case("otp") => Ok(ParsedCommand::Password(PasswordMode::Otp)),
                [sub, arg] if sub.eq_ignore_ascii_case("otp") && arg.eq_ignore_ascii_case("copy") => {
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
        Builtin::WhichKey => Ok(ParsedCommand::WhichKey),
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
            parse_command(":sidebar marks").unwrap(),
            ParsedCommand::Sidebar(SidebarKind::Marks)
        );
        assert_eq!(
            parse_command(":marks").unwrap(),
            ParsedCommand::Sidebar(SidebarKind::Marks)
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
