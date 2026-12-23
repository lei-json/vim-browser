use std::fmt;
use std::fs::File;
use std::io::{self, Read};

use crate::downloads::sanitize_filename;
use crate::filters::host_from_url;

const KNOWN_SAVE_EXTENSIONS: &[&str] = &[".html", ".htm", ".xhtml", ".txt", ".xml", ".json"];

pub const DEFAULT_PASSWORD_LEN: usize = 16;
const MIN_PASSWORD_LEN: usize = 8;
const MAX_PASSWORD_LEN: usize = 128;

const PW_LOWER: &[u8] = b"abcdefghijklmnopqrstuvwxyz";
const PW_UPPER: &[u8] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZ";
const PW_DIGITS: &[u8] = b"0123456789";
const PW_SYMBOLS: &[u8] = b"!@#$%^&*-_=+";
const PW_ALL: &[u8] =
    b"abcdefghijklmnopqrstuvwxyzABCDEFGHIJKLMNOPQRSTUVWXYZ0123456789!@#$%^&*-_=+";

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum PasswordProvider {
    Auto,
    Rbw,
    Bw,
    Pass,
    Keepassxc,
    SecretTool,
    Custom,
}

impl PasswordProvider {
    pub fn parse(raw: &str) -> Option<Self> {
        let normalized = raw.trim().to_ascii_lowercase().replace('_', "-");
        match normalized.as_str() {
            "auto" => Some(Self::Auto),
            "rbw" => Some(Self::Rbw),
            "bw" | "bitwarden" => Some(Self::Bw),
            "pass" | "password-store" => Some(Self::Pass),
            "keepassxc" | "keepassxc-cli" => Some(Self::Keepassxc),
            "secret-tool" | "secrettool" | "libsecret" => Some(Self::SecretTool),
            "custom" => Some(Self::Custom),
            _ => None,
        }
    }

    pub fn as_str(&self) -> &'static str {
        match self {
            Self::Auto => "auto",
            Self::Rbw => "rbw",
            Self::Bw => "bw",
            Self::Pass => "pass",
            Self::Keepassxc => "keepassxc",
            Self::SecretTool => "secret-tool",
            Self::Custom => "custom",
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum PasswordMode {
    Fill,
    User,
    Copy,
    Generate(Option<usize>),
    List,
}

struct UrandomRng {
    file: File,
    buf: [u8; 64],
    pos: usize,
    filled: usize,
}

impl UrandomRng {
    fn open() -> io::Result<Self> {
        Ok(Self {
            file: File::open("/dev/urandom")?,
            buf: [0u8; 64],
            pos: 0,
            filled: 0,
        })
    }

    fn next_byte(&mut self) -> io::Result<u8> {
        if self.pos >= self.filled {
            self.filled = self.file.read(&mut self.buf)?;
            self.pos = 0;
            if self.filled == 0 {
                return Err(io::Error::new(
                    io::ErrorKind::UnexpectedEof,
                    "/dev/urandom returned EOF",
                ));
            }
        }
        let b = self.buf[self.pos];
        self.pos += 1;
        Ok(b)
    }

    fn next_index(&mut self, bound: usize) -> io::Result<usize> {
        debug_assert!(bound > 0 && bound <= 256);
        if bound <= 1 {
            return Ok(0);
        }
        let limit = 256usize - (256usize % bound);
        loop {
            let b = usize::from(self.next_byte()?);
            if b < limit {
                return Ok(b % bound);
            }
        }
    }
}

/// Generates a CSPRNG password from `/dev/urandom` using rejection sampling
/// and Fisher-Yates shuffling. Guarantees at least one lowercase letter,
/// uppercase letter, digit, and safe symbol (`!@#$%^&*-_=+`).
///
/// `len` is clamped to `8..=128`.
pub fn generate_password(len: usize) -> io::Result<String> {
    let target_len = len.clamp(MIN_PASSWORD_LEN, MAX_PASSWORD_LEN);
    let mut rng = UrandomRng::open()?;
    let mut out = Vec::with_capacity(target_len);

    out.push(PW_LOWER[rng.next_index(PW_LOWER.len())?]);
    out.push(PW_UPPER[rng.next_index(PW_UPPER.len())?]);
    out.push(PW_DIGITS[rng.next_index(PW_DIGITS.len())?]);
    out.push(PW_SYMBOLS[rng.next_index(PW_SYMBOLS.len())?]);

    while out.len() < target_len {
        out.push(PW_ALL[rng.next_index(PW_ALL.len())?]);
    }

    for i in (1..out.len()).rev() {
        let j = rng.next_index(i + 1)?;
        out.swap(i, j);
    }

    Ok(String::from_utf8(out).expect("password alphabet is pure ASCII"))
}

#[derive(Clone, PartialEq, Eq)]
pub struct PasswordEntry {
    pub username: String,
    pub password: String,
}

impl fmt::Debug for PasswordEntry {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("PasswordEntry")
            .field("username", &self.username)
            .field("password", &"[REDACTED]")
            .finish()
    }
}

/// Parses credential output from CLI password managers without trimming
/// significant whitespace inside passwords.
///
/// Supported formats:
/// - Single-line password (`secret`)
/// - `pass` / `rbw get --full` style (`secret\nusername: alice` or `user:`/`login:`)
/// - Key-value header style (`user: alice\npassword: secret`, `Title: ...\nUserName: ...\nPassword: ...`)
pub fn parse_credential_output(raw: &str) -> Option<PasswordEntry> {
    let mut lines: Vec<&str> = raw
        .split('\n')
        .map(|line| line.strip_suffix('\r').unwrap_or(line))
        .collect();

    while lines.last().is_some_and(|line| line.is_empty()) {
        lines.pop();
    }
    let start = lines.iter().position(|line| !line.is_empty())?;
    let lines = &lines[start..];

    let mut kv_user: Option<String> = None;
    let mut kv_pass_idx: Option<usize> = None;
    let mut kv_pass: Option<String> = None;
    let mut first_user: Option<String> = None;

    for (idx, line) in lines.iter().enumerate() {
        let Some((key, value)) = line.split_once(':') else {
            continue;
        };
        let key_norm = key.trim().to_ascii_lowercase();
        match key_norm.as_str() {
            "username" | "user" | "login" => {
                if first_user.is_none() {
                    let trimmed = value.trim();
                    if !trimmed.is_empty() {
                        first_user = Some(trimmed.to_string());
                    }
                }
                if kv_user.is_none() {
                    let trimmed = value.trim();
                    if !trimmed.is_empty() {
                        kv_user = Some(trimmed.to_string());
                    }
                }
            }
            "password" if kv_pass.is_none() => {
                let stripped = value
                    .strip_prefix(' ')
                    .or_else(|| value.strip_prefix('\t'))
                    .unwrap_or(value);
                kv_pass_idx = Some(idx);
                kv_pass = Some(stripped.to_string());
            }
            _ => {}
        }
    }

    if let (Some(pass_idx), Some(pass_val)) = (kv_pass_idx, kv_pass) {
        let preceded_by_headers = lines[..pass_idx].iter().all(|l| {
            let trimmed = l.trim();
            if trimmed.is_empty() {
                return true;
            }
            let Some((key, _)) = trimmed.split_once(':') else {
                return false;
            };
            is_known_credential_header_key(key)
        });
        if kv_user.is_some() || pass_idx == 0 || preceded_by_headers {
            if pass_val.is_empty() {
                return None;
            }
            return Some(PasswordEntry {
                username: kv_user.unwrap_or_default(),
                password: pass_val,
            });
        }
    }

    let first_line = lines[0];
    if first_line.is_empty() {
        return None;
    }

    Some(PasswordEntry {
        username: first_user.unwrap_or_default(),
        password: first_line.to_string(),
    })
}

fn is_known_credential_header_key(raw_key: &str) -> bool {
    matches!(
        raw_key.trim().to_ascii_lowercase().as_str(),
        "username"
            | "user"
            | "login"
            | "title"
            | "url"
            | "uri"
            | "host"
            | "hostname"
            | "site"
            | "notes"
            | "note"
            | "email"
            | "id"
            | "uuid"
            | "totp"
            | "otp"
            | "folder"
            | "tags"
            | "group"
            | "created"
            | "updated"
            | "modified"
            | "autotype"
            | "icon"
    )
}

/// Builds a sanitized save filename, appending `.html` when no recognized text
/// or markup extension is present.
pub fn suggest_save_filename(title: &str, url: &str) -> String {
    let trimmed_title = title.trim();
    let candidate = if !trimmed_title.is_empty() {
        trimmed_title.to_string()
    } else if let Some(segment) = last_url_path_segment(url) {
        segment
    } else if let Some(host) = host_from_url(url) {
        host
    } else {
        "page".to_string()
    };

    let sanitized = sanitize_filename(&candidate);
    let lower = sanitized.to_ascii_lowercase();
    if KNOWN_SAVE_EXTENSIONS.iter().any(|ext| lower.ends_with(ext)) {
        sanitized
    } else {
        sanitize_filename(&format!("{sanitized}.html"))
    }
}

fn last_url_path_segment(url: &str) -> Option<String> {
    let trimmed = url.trim();
    let without_suffix = trimmed.split(['?', '#']).next().unwrap_or(trimmed);
    let path = if let Some((_, after_scheme)) = without_suffix.split_once("://") {
        let slash = after_scheme.find('/')?;
        &after_scheme[slash..]
    } else {
        return None;
    };
    path.rsplit('/')
        .find(|seg| !seg.is_empty())
        .map(ToString::to_string)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_password_provider_names_and_roundtrips() {
        for (raw, expected) in [
            ("auto", PasswordProvider::Auto),
            ("RBW", PasswordProvider::Rbw),
            ("bw", PasswordProvider::Bw),
            ("bitwarden", PasswordProvider::Bw),
            ("pass", PasswordProvider::Pass),
            ("keepassxc", PasswordProvider::Keepassxc),
            ("keepassxc-cli", PasswordProvider::Keepassxc),
            ("secret-tool", PasswordProvider::SecretTool),
            ("secret_tool", PasswordProvider::SecretTool),
            ("custom", PasswordProvider::Custom),
        ] {
            assert_eq!(PasswordProvider::parse(raw), Some(expected), "raw={raw}");
        }
        assert_eq!(PasswordProvider::SecretTool.as_str(), "secret-tool");
        assert_eq!(PasswordProvider::Keepassxc.as_str(), "keepassxc");
        assert_eq!(PasswordProvider::parse("firefox"), None);
    }

    #[test]
    fn debug_output_redacts_password() {
        let entry = PasswordEntry {
            username: "alice".to_string(),
            password: "hunter2".to_string(),
        };
        let rendered = format!("{entry:?}");
        assert!(!rendered.contains("hunter2"));
        assert!(rendered.contains("[REDACTED]"));
        assert!(rendered.contains("alice"));
    }

    #[test]
    fn parses_credential_output_variants_without_trimming_secret_spaces() {
        assert_eq!(
            parse_credential_output("hunter2\n"),
            Some(PasswordEntry {
                username: String::new(),
                password: "hunter2".to_string(),
            })
        );
        assert_eq!(
            parse_credential_output("  secret  \r\nuser: alice\r\n"),
            Some(PasswordEntry {
                username: "alice".to_string(),
                password: "  secret  ".to_string(),
            })
        );
        assert_eq!(
            parse_credential_output("secret\nUsername: bob\nURI: https://example.com\n"),
            Some(PasswordEntry {
                username: "bob".to_string(),
                password: "secret".to_string(),
            })
        );
        assert_eq!(
            parse_credential_output("user: alice\npassword: secret\n"),
            Some(PasswordEntry {
                username: "alice".to_string(),
                password: "secret".to_string(),
            })
        );
        assert_eq!(
            parse_credential_output("Title: Example\nUserName: carol\nPassword:  leadspace\n"),
            Some(PasswordEntry {
                username: "carol".to_string(),
                password: " leadspace".to_string(),
            })
        );
        assert_eq!(
            parse_credential_output("my:colon:pass\nlogin: dave\n"),
            Some(PasswordEntry {
                username: "dave".to_string(),
                password: "my:colon:pass".to_string(),
            })
        );
        assert_eq!(
            parse_credential_output("my:pass\nPassword: hint\n"),
            Some(PasswordEntry {
                username: String::new(),
                password: "my:pass".to_string(),
            })
        );
        assert_eq!(
            parse_credential_output("foo:bar\nbaz\nPassword: hint\n"),
            Some(PasswordEntry {
                username: String::new(),
                password: "foo:bar".to_string(),
            })
        );
        assert_eq!(
            parse_credential_output("secret\nURL: https://example.com\nPassword: other\n"),
            Some(PasswordEntry {
                username: String::new(),
                password: "secret".to_string(),
            })
        );
        assert_eq!(parse_credential_output(""), None);
        assert_eq!(parse_credential_output("\r\n\n"), None);
        assert_eq!(parse_credential_output("user: alice\npassword: \n"), None);
    }

    #[test]
    fn suggests_clean_save_filenames() {
        assert_eq!(
            suggest_save_filename("Rust Guide", "https://example.com/guide"),
            "Rust Guide.html"
        );
        assert_eq!(
            suggest_save_filename("notes.txt", "https://example.com/notes"),
            "notes.txt"
        );
        assert_eq!(
            suggest_save_filename("data.JSON", "https://example.com/api"),
            "data.JSON"
        );
        assert_eq!(
            suggest_save_filename("", "https://example.com/docs/intro.html?v=1#top"),
            "intro.html"
        );
        assert_eq!(
            suggest_save_filename("   ", "https://example.com/docs/intro"),
            "intro.html"
        );
        assert_eq!(
            suggest_save_filename("", "https://example.com/"),
            "example.com.html"
        );
        assert_eq!(suggest_save_filename("", "about:blank"), "page.html");
        assert_eq!(
            suggest_save_filename("../../etc/passwd", "https://example.com/"),
            "passwd.html"
        );
    }

    #[test]
    fn generates_strong_passwords_with_all_classes_and_clamping() {
        let default_pw = generate_password(DEFAULT_PASSWORD_LEN).unwrap();
        let other_pw = generate_password(DEFAULT_PASSWORD_LEN).unwrap();
        assert_eq!(default_pw.len(), DEFAULT_PASSWORD_LEN);
        assert_eq!(other_pw.len(), DEFAULT_PASSWORD_LEN);
        assert_ne!(default_pw, other_pw);

        for (req, expected) in [(1, MIN_PASSWORD_LEN), (DEFAULT_PASSWORD_LEN, DEFAULT_PASSWORD_LEN), (500, MAX_PASSWORD_LEN)] {
            let pw = generate_password(req).unwrap();
            assert_eq!(pw.len(), expected);
            assert!(pw.bytes().all(|b| PW_ALL.contains(&b)));
            assert!(pw.bytes().any(|b| PW_LOWER.contains(&b)));
            assert!(pw.bytes().any(|b| PW_UPPER.contains(&b)));
            assert!(pw.bytes().any(|b| PW_DIGITS.contains(&b)));
            assert!(pw.bytes().any(|b| PW_SYMBOLS.contains(&b)));
        }
    }
}
