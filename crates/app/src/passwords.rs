use std::env;
use std::fs;
use std::io::{Read, Write};
use std::os::unix::fs::PermissionsExt;
use std::path::Path;
use std::process::{Command, Stdio};
use std::thread;
use std::time::{Duration, Instant};

use browser_core::{PasswordEntry, PasswordMode, PasswordProvider, parse_credential_output};

use crate::hints::js_string_literal;

const CLI_TIMEOUT: Duration = Duration::from_secs(10);

/// Resolves the configured password manager provider. When set to `"auto"`,
/// probes `PATH` without invoking a shell or touching browser profiles.
pub fn resolve_provider(configured: &str) -> Option<PasswordProvider> {
    let parsed = PasswordProvider::parse(configured)?;
    if parsed != PasswordProvider::Auto {
        return Some(parsed);
    }
    for (bin, provider) in [
        ("rbw", PasswordProvider::Rbw),
        ("keepassxc-cli", PasswordProvider::Keepassxc),
        ("pass", PasswordProvider::Pass),
        ("secret-tool", PasswordProvider::SecretTool),
        ("bw", PasswordProvider::Bw),
    ] {
        if find_executable_in_path(bin) {
            return Some(provider);
        }
    }
    None
}

#[derive(Clone)]
pub struct Lookup {
    pub tab_id: u64,
    pub generation: u64,
    pub origin: String,
    pub host: String,
    pub mode: PasswordMode,
    pub provider: PasswordProvider,
    pub db: Option<String>,
    pub command: Option<String>,
}

pub enum Reply {
    Accounts(Vec<String>),
    Login(PasswordEntry),
    Otp(String),
}

fn pass_root() -> Result<std::path::PathBuf, String> {
    env::var_os("PASSWORD_STORE_DIR")
        .filter(|v| !v.is_empty())
        .map(std::path::PathBuf::from)
        .or_else(|| env::var_os("HOME").map(|v| Path::new(&v).join(".password-store")))
        .ok_or_else(|| "No password store directory".into())
}

fn pass_accounts(host: &str) -> Result<Vec<String>, String> {
    let dir = pass_root()?.join(host);
    match dir.symlink_metadata() {
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(Vec::new()),
        Ok(meta) if meta.is_dir() => {}
        _ => return Err("Invalid pass account directory".into()),
    }
    let mut names = Vec::new();
    for file in fs::read_dir(dir).map_err(|_| "Cannot list pass accounts")? {
        let file = file.map_err(|_| "Cannot read pass account")?;
        if !file.file_type().is_ok_and(|t| t.is_file()) {
            continue;
        }
        let name = file.file_name();
        if let Some(user) = name.to_str().and_then(|s| s.strip_suffix(".gpg"))
            && valid_account(user)
        {
            names.push(user.to_owned());
            if names.len() > 256 {
                return Err("Too many pass accounts for this site".into());
            }
        }
    }
    names.sort();
    Ok(names)
}

fn valid_account(name: &str) -> bool {
    !name.is_empty()
        && name.len() <= 255
        && name.trim() == name
        && !name.starts_with('.')
        && !name.contains(['/', '\\'])
        && !name.chars().any(|c| {
            c.is_control() || matches!(c, '\u{061c}' | '\u{200e}' | '\u{200f}' | '\u{202a}'..='\u{202e}' | '\u{2066}'..='\u{2069}')
        })
}

fn check_host(host: &str) -> Result<(), String> {
    if host.starts_with('.')
        || host.is_empty()
        || host.starts_with('-')
        || host.contains("..")
        || !host
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'.' | b'-' | b'_' | b':' | b'[' | b']'))
    {
        return Err("Invalid host for password lookup".to_string());
    }

    Ok(())
}

pub fn capture_js(origin: &str) -> String {
    let origin = js_string_literal(origin);
    format!(
        r#"(function() {{
{PASSWORD_FORM_HELPERS_JS}
  if (!matchesExpectedOrigin({origin})) return null;
  var inputs = Array.from(docQueryAll.call(document, "input")).filter(isVisible);
  var passwords = inputs.filter(el => el.type === "password" && !hasPurpose(el, "one-time-code") && el.value);
  var pw = passwords.find(el => hasPurpose(el, "new-password")) || passwords[0];
  if (!pw || hasCrossOriginFormAction(pw) || !getOwnerForm(pw)) return null;
  var form = getOwnerForm(pw);
  if (passwords.some(el => getOwnerForm(el) !== form ||
      (!hasPurpose(el, "current-password") && el.value !== pw.value))) return null;
  var users = inputs.filter(el => getOwnerForm(el) === form && el.value &&
    ["text", "email", "tel"].includes(el.type) && !hasPurpose(el, "one-time-code"));
  var user = users.find(el => hasPurpose(el, "username")) || (users.length === 1 && users[0]);
  if (!user || user.value.length > 255 || pw.value.length > 1024) return null;
  return JSON.stringify([user.value, pw.value]);
}})();"#
    )
}

fn is_otp_uri(value: &str) -> bool {
    value
        .trim_start()
        .split_once(':')
        .is_some_and(|(scheme, _)| {
            scheme.eq_ignore_ascii_case("otpauth")
                || scheme.eq_ignore_ascii_case("otpauth-migration")
        })
}

fn parse_pass_entry(raw: &str, account: Option<&str>) -> Option<PasswordEntry> {
    let mut lines = raw.lines();
    let password = lines.next()?;
    if password.is_empty() || is_otp_uri(password) {
        return None;
    }
    let username = lines.find_map(|line| {
        let (key, value) = line.split_once(':')?;
        let value = value.trim();
        (["username", "user", "login"]
            .iter()
            .any(|k| key.trim().eq_ignore_ascii_case(k))
            && !value.is_empty()
            && !is_otp_uri(value))
        .then_some(value)
    });
    Some(PasswordEntry {
        username: username.or(account).unwrap_or_default().to_owned(),
        password: password.to_owned(),
    })
}

pub fn save_pass(host: &str, entry: PasswordEntry, update: bool) -> Result<(), String> {
    check_host(host)?;
    let user = &entry.username;
    if !valid_account(user)
        || entry.password.is_empty()
        || is_otp_uri(&entry.password)
        || entry.password.contains(['\r', '\n', '\0'])
        || entry.password.len() > 1024
    {
        return Err("Invalid account name or password".into());
    }
    let path = format!("{host}/{user}");
    let exists = pass_accounts(host)?.contains(user);
    if !exists
        && pass_root()?
            .join(format!("{path}.gpg"))
            .symlink_metadata()
            .is_ok()
    {
        return Err("Invalid pass account file".into());
    }
    if exists != update {
        return Err(if update {
            "No such account to update"
        } else {
            "Account exists, use :pw update"
        }
        .into());
    }
    if update {
        let old = run_command_bounded(Command::new("pass").args(["show", "--", &path]), "pass")
            .map_err(|e| e.message)?;
        if old.lines().count() != 1 || parse_pass_entry(&old, None).is_none() {
            return Err("Edit entries with extra fields in pass to preserve their data".into());
        }
    }
    let mut cmd = Command::new("pass");
    cmd.args(["insert", "--multiline"]);
    if update {
        cmd.arg("--force");
    }
    cmd.args(["--", &path]);
    run_with_input(&mut cmd, "pass", Some(&format!("{}\n", entry.password)))
        .map(|_| ())
        .map_err(|e| e.message)
}

/// Fetches credentials for `host` from an external CLI password manager.
///
/// Runs with stdin closed and a bounded timeout. Never includes stdout (secrets)
/// in returned error messages.
pub fn lookup(request: &Lookup, account: Option<&str>) -> Result<Reply, String> {
    let host = request.host.as_str();
    check_host(host)?;
    let otp = matches!(request.mode, PasswordMode::Otp | PasswordMode::OtpCopy);
    if request.provider == PasswordProvider::Pass {
        let names = pass_accounts(host)?;
        let user = match account {
            Some(user) if names.iter().any(|n| n == user) => Some(user),
            Some(_) => return Err("Account no longer available".into()),
            None if names.len() > 1 => return Ok(Reply::Accounts(names)),
            None => names.first().map(String::as_str),
        };
        let path = user.map_or_else(|| host.to_owned(), |u| format!("{host}/{u}"));
        if user.is_none()
            && !pass_root()?
                .join(format!("{host}.gpg"))
                .symlink_metadata()
                .is_ok_and(|m| m.is_file())
        {
            return Err(format!("No pass entry for {host}"));
        }
        if otp {
            return fetch_otp(request.provider, &path);
        }
        let raw = run_command_bounded(Command::new("pass").args(["show", "--", &path]), "pass")
            .map_err(|e| e.message)?;
        return parse_pass_entry(&raw, user)
            .map(Reply::Login)
            .ok_or_else(|| format!("No password found for {host}"));
    }
    if otp {
        return fetch_otp(request.provider, host);
    }
    fetch_credentials(request, host).map(Reply::Login)
}

fn fetch_otp(provider: PasswordProvider, key: &str) -> Result<Reply, String> {
    let (bin, args): (_, &[&str]) = match provider {
        PasswordProvider::Pass => ("pass", &["otp", "--", key]),
        PasswordProvider::Rbw => ("rbw", &["code", "--", key]),
        PasswordProvider::Bw => ("bw", &["get", "totp", "--", key]),
        _ => return Err("One-time codes require rbw, bw or pass-otp".into()),
    };
    let output = run_command_bounded(Command::new(bin).args(args), bin).map_err(|e| e.message)?;
    let code = output.trim();
    if !(6..=8).contains(&code.len()) || !code.bytes().all(|b| b.is_ascii_digit()) {
        return Err("Invalid one-time code".into());
    }
    Ok(Reply::Otp(code.to_owned()))
}

pub fn otp_js(code: &str, origin: &str) -> String {
    let code = js_string_literal(code);
    let origin = js_string_literal(origin);
    format!(
        r#"(function() {{
{PASSWORD_FORM_HELPERS_JS}
  if (!matchesExpectedOrigin({origin})) return false;
  var fields = docQueryAll.call(document, 'input[autocomplete~="one-time-code" i]');
  for (var field of fields) {{
    if (!["text", "tel", "number", "password"].includes(field.type) || !isVisible(field)) continue;
    if (hasCrossOriginFormAction(field) || (field.maxLength >= 0 && field.maxLength < {code}.length)) return false;
    setNativeValue(field, {code});
    return true;
  }}
  return false;
}})();"#
    )
}

fn fetch_credentials(request: &Lookup, host: &str) -> Result<PasswordEntry, String> {
    match request.provider {
        PasswordProvider::Auto => Err("No password CLI provider resolved".to_string()),
        PasswordProvider::Rbw => fetch_rbw(host),
        PasswordProvider::Pass => unreachable!("handled by account lookup"),
        PasswordProvider::Keepassxc => {
            let db_path = request
                .db
                .as_deref()
                .map(str::trim)
                .filter(|s| !s.is_empty())
                .ok_or_else(|| {
                    "Set b.opt.password_db to your .kdbx file path for keepassxc".to_string()
                })?;
            if db_path.starts_with('-') {
                return Err("Invalid b.opt.password_db path (cannot start with '-')".to_string());
            }
            let mut cmd = Command::new("keepassxc-cli");
            cmd.args(["show", "-s", "--", db_path, host]);
            match run_command_bounded(&mut cmd, "keepassxc-cli") {
                Ok(stdout) => parse_credential_output(&stdout)
                    .ok_or_else(|| format!("No password found for {host}")),
                Err(_) => Err(
                    "keepassxc-cli failed (it may need an unlocked DB or terminal prompt; try rbw, pass, or secret-tool)"
                        .to_string(),
                ),
            }
        }
        PasswordProvider::SecretTool => fetch_and_parse(
            Command::new("secret-tool").args(["lookup", "host", host]),
            "secret-tool",
            host,
        ),
        PasswordProvider::Bw => fetch_and_parse(
            Command::new("bw").args(["get", "password", "--", host]),
            "bw",
            host,
        ),
        PasswordProvider::Custom => {
            let raw_cmd = request
                .command
                .as_deref()
                .map(str::trim)
                .filter(|s| !s.is_empty())
                .ok_or_else(|| {
                    "Set b.opt.password_command for custom password provider".to_string()
                })?;
            fetch_and_parse(
                Command::new("sh")
                    .args(["-c", raw_cmd])
                    .env("BROWSER_HOST", host),
                "custom password command",
                host,
            )
        }
    }
}

const PASSWORD_FORM_HELPERS_JS: &str = r#"  function isVisible(el) {
    if (!el || el.disabled || el.readOnly) return false;
    if (typeof el.checkVisibility === "function" && !el.checkVisibility({ checkOpacity: true, checkVisibilityCSS: true })) {
      return false;
    }
    var style = window.getComputedStyle(el);
    var opacity = parseFloat(style.opacity || "1");
    var clipPath = (style.clipPath || "").toLowerCase();
    var clip = (style.clip || "").toLowerCase();
    if (
      style.visibility === "hidden" ||
      style.display === "none" ||
      isNaN(opacity) || opacity < 0.1 ||
      style.pointerEvents === "none" ||
      clipPath.indexOf("inset(100%") !== -1 ||
      clipPath.indexOf("inset(50%") !== -1 ||
      clipPath.indexOf("circle(0") !== -1 ||
      clip.indexOf("rect(0px, 0px, 0px, 0px)") !== -1
    ) {
      return false;
    }
    var rect = el.getBoundingClientRect();
    return (
      rect.width >= 10 &&
      rect.height >= 10 &&
      rect.bottom > 0 &&
      rect.right > 0 &&
      rect.top < (window.innerHeight || document.documentElement.clientHeight || 0) &&
      rect.left < (window.innerWidth || document.documentElement.clientWidth || 0)
    );
  }

  var inputFormGetter = Object.getOwnPropertyDescriptor(HTMLInputElement.prototype, "form");
  var buttonFormGetter = Object.getOwnPropertyDescriptor(HTMLButtonElement.prototype, "form");
  var inputValueGetterSetter = Object.getOwnPropertyDescriptor(HTMLInputElement.prototype, "value");
  var tagGetter = Object.getOwnPropertyDescriptor(Element.prototype, "tagName");
  var baseUriGetter = Object.getOwnPropertyDescriptor(Node.prototype, "baseURI");
  var getAttr = Element.prototype.getAttribute;
  var docQueryAll = Document.prototype.querySelectorAll;

  function hasPurpose(el, token) {
    return (getAttr.call(el, "autocomplete") || "").toLowerCase().split(/\s+/).includes(token);
  }

  function isLoginPassword(el) {
    return el.type === "password" && !hasPurpose(el, "new-password") && !hasPurpose(el, "one-time-code");
  }

  function getOwnerForm(node) {
    if (!node) return null;
    var tag = ((tagGetter && tagGetter.get) ? tagGetter.get.call(node) : "").toUpperCase();
    var desc = tag === "BUTTON" ? buttonFormGetter : inputFormGetter;
    return (desc && desc.get) ? desc.get.call(node) : null;
  }

  function matchesExpectedOrigin(expectedOrigin) {
    if (!expectedOrigin) return false;
    try {
      return window.location.origin !== "null" && window.location.origin === new URL(expectedOrigin).origin;
    } catch (_) {
      return false;
    }
  }

  function hasCrossOriginFormAction(el) {
    var form = getOwnerForm(el);
    if (!form) return false;
    var baseUri = ((baseUriGetter && baseUriGetter.get) ? baseUriGetter.get.call(document) : "") || window.location.href;
    var checkUrl = function(raw) {
      if (raw === null || raw === undefined) return false;
      var asciiTrimmed = raw.replace(/^[\t\n\f\r ]+|[\t\n\f\r ]+$/g, "");
      if (asciiTrimmed === "") return false;
      try {
        return new URL(raw, baseUri).origin !== window.location.origin;
      } catch (_) {
        return true;
      }
    };
    if (checkUrl(getAttr.call(form, "action"))) return true;
    var submitters = docQueryAll.call(document, 'button[formaction], input[formaction]');
    for (var k = 0; k < submitters.length; k++) {
      var sub = submitters[k];
      if (getOwnerForm(sub) !== form) continue;
      if (checkUrl(getAttr.call(sub, "formaction"))) return true;
    }
    return false;
  }

  function setNativeValue(el, value) {
    if (inputValueGetterSetter && inputValueGetterSetter.set) {
      inputValueGetterSetter.set.call(el, value);
    } else {
      el.value = value;
    }
    el.dispatchEvent(new Event("input", { bubbles: true }));
    el.dispatchEvent(new Event("change", { bubbles: true }));
  }
"#;

/// Builds JS that fills username and/or password fields using native value
/// setters so React/Vue-controlled inputs update cleanly.
pub fn autofill_js(entry: &PasswordEntry, mode: PasswordMode, expected_origin: &str) -> String {
    let origin_lit = js_string_literal(expected_origin);
    let user_lit = js_string_literal(&entry.username);
    let pass_lit = match mode {
        PasswordMode::Fill => js_string_literal(&entry.password),
        _ => "\"\"".to_string(),
    };
    let fill_password = if matches!(mode, PasswordMode::Fill) {
        "true"
    } else {
        "false"
    };
    let fill_user = if matches!(mode, PasswordMode::Fill | PasswordMode::User) {
        "true"
    } else {
        "false"
    };

    format!(
        r#"(function() {{
  var expectedOrigin = {origin_lit};
  var user = {user_lit};
  var pass = {pass_lit};
  var fillPass = {fill_password};
  var fillUser = {fill_user};

  function fill(window, document, frame) {{
{PASSWORD_FORM_HELPERS_JS}
    if (!matchesExpectedOrigin(expectedOrigin)) {{
      user = "";
      pass = "";
      return "origin_changed";
    }}

    function isUsernameCandidate(el) {{
      if (!isVisible(el) || hasPurpose(el, "one-time-code")) return false;
      var tag = ((tagGetter && tagGetter.get) ? tagGetter.get.call(el) : "").toLowerCase();
      if (tag !== "input") return false;
      var rawType = getAttr.call(el, "type");
      if (!rawType) return true;
      var t = rawType.toLowerCase();
      return t === "text" || t === "email" || t === "tel";
    }}

    function findPrecedingUser(pwInput) {{
      var pwForm = getOwnerForm(pwInput);
      var all = docQueryAll.call(document, "input");
      var seenPw = false;
      for (var j = all.length - 1; j >= 0; j--) {{
        if (all[j] === pwInput) {{
          seenPw = true;
          continue;
        }}
        if (seenPw && getOwnerForm(all[j]) === pwForm && isUsernameCandidate(all[j])) return all[j];
      }}
      return null;
    }}

    function findFallbackUser() {{
      var selectors = [
        'input[autocomplete="username"]',
        'input[type="email"]',
        'input[name*="user" i]',
        'input[name*="email" i]',
        'input[type="text"]'
      ];
      for (var s = 0; s < selectors.length; s++) {{
        var nodes = docQueryAll.call(document, selectors[s]);
        for (var i = 0; i < nodes.length; i++) {{
          if (isUsernameCandidate(nodes[i])) return nodes[i];
        }}
      }}
      return null;
    }}

    var pwInputs = docQueryAll.call(document, 'input[type="password"]');
    var pwInput = null;
    for (var i = 0; i < pwInputs.length; i++) {{
      if (isLoginPassword(pwInputs[i]) && isVisible(pwInputs[i])) {{
        pwInput = pwInputs[i];
        break;
      }}
    }}

    var filled = false;
    if (fillPass) {{
      if (pwInput) {{
        if (hasCrossOriginFormAction(pwInput)) {{
          user = "";
          pass = "";
          return "cross_origin_form";
        }}
        var userInput = user ? findPrecedingUser(pwInput) : null;
        if (fillUser && user && userInput && !hasCrossOriginFormAction(userInput)) {{
          setNativeValue(userInput, user);
        }}
        if (!pwInput.isConnected || pwInput.ownerDocument !== document ||
            !matchesExpectedOrigin(expectedOrigin) || !isVisible(pwInput) ||
            !isLoginPassword(pwInput) || hasCrossOriginFormAction(pwInput) ||
            (frame && frame.contentDocument !== document)) return "origin_changed";
        setNativeValue(pwInput, pass);
        filled = true;
      }}
    }} else if (fillUser && user) {{
      var target = pwInput ? findPrecedingUser(pwInput) : findFallbackUser();
      if (target) {{
        if (hasCrossOriginFormAction(target)) {{
          user = "";
          pass = "";
          return "cross_origin_form";
        }}
        setNativeValue(target, user);
        filled = true;
      }}
    }}

    if (filled || frame) return filled ? "filled" : "no_form";
    var frames = docQueryAll.call(document, "iframe");
    for (var i = 0; i < Math.min(frames.length, 32); i++) {{
      var child = frames[i];
      var doc = child.contentDocument;
      if (!doc || child.hasAttribute("sandbox") || child.hasAttribute("srcdoc") || !isVisible(child)) continue;
      try {{
        if (child.contentWindow.location.origin !== window.location.origin) continue;
        var result = fill(child.contentWindow, doc, child);
        if (result !== "no_form") return result;
      }} catch (_) {{ return "origin_changed"; }}
    }}
    return "no_form";
  }}
  return fill(window, document, null);
}})();"#
    )
}

/// Builds JS that fills visible same-origin password inputs with a newly generated password.
pub fn fill_generated_password_js(password: &str, expected_origin: &str) -> String {
    let origin_lit = js_string_literal(expected_origin);
    let pass_lit = js_string_literal(password);
    format!(
        r#"(function() {{
  var expectedOrigin = {origin_lit};
  var pw = {pass_lit};
{PASSWORD_FORM_HELPERS_JS}
  if (!matchesExpectedOrigin(expectedOrigin)) {{
    pw = "";
    return "origin_changed";
  }}
  var inputs = docQueryAll.call(document, 'input[type="password"]');
  var candidates = Array.from(inputs).filter(el => isVisible(el) &&
    !hasPurpose(el, "current-password") && !hasPurpose(el, "one-time-code"));
  var primary = candidates.find(el => hasPurpose(el, "new-password")) || candidates[0];
  if (!primary) return "no_form";
  var form = getOwnerForm(primary);
  var scope = [primary];
  var confirmation = form && candidates.find(el => el !== primary && getOwnerForm(el) === form &&
    (el.autocomplete === primary.autocomplete || !el.autocomplete));
  if (confirmation) scope.push(confirmation);
  for (var el of scope) {{
    if (hasCrossOriginFormAction(el)) return "cross_origin_form";
    if (pw.length < el.minLength || (el.maxLength >= 0 && pw.length > el.maxLength))
      return "length:" + Math.max(8, el.minLength) + ":" + (el.maxLength < 0 ? 128 : Math.min(128, el.maxLength));
    var probe = document.createElement("input");
    probe.type = "password";
    if (el.hasAttribute("pattern")) probe.pattern = el.pattern;
    probe.value = pw;
    if (probe.validity.patternMismatch) return "pattern";
  }}
  var filledCount = 0;
  for (var el of scope) {{
    if (!el.isConnected || el.type !== "password" || !isVisible(el) ||
        hasPurpose(el, "current-password") || hasPurpose(el, "one-time-code") ||
        getOwnerForm(el) !== form || hasCrossOriginFormAction(el)) break;
    setNativeValue(el, pw);
    filledCount++;
  }}
  pw = "";
  return filledCount > 0 ? "filled" : "no_form";
}})();"#
    )
}

struct CommandFailure {
    message: String,
    unsupported_flag: bool,
}

fn fetch_rbw(host: &str) -> Result<PasswordEntry, String> {
    let mut full_cmd = Command::new("rbw");
    full_cmd.args(["get", "--full", "--", host]);
    match run_command_bounded(&mut full_cmd, "rbw") {
        Ok(stdout) => {
            if let Some(entry) = parse_credential_output(&stdout) {
                return Ok(entry);
            }
        }
        Err(err) => {
            if !err.unsupported_flag {
                return Err(err.message);
            }
        }
    }

    fetch_and_parse(Command::new("rbw").args(["get", "--", host]), "rbw", host)
}

fn fetch_and_parse(cmd: &mut Command, tool_name: &str, host: &str) -> Result<PasswordEntry, String> {
    let stdout = run_command_bounded(cmd, tool_name).map_err(|err| err.message)?;
    parse_credential_output(&stdout).ok_or_else(|| format!("No password found for {host}"))
}

fn stderr_indicates_unsupported_flag(stderr_bytes: &[u8]) -> bool {
    let lower = String::from_utf8_lossy(stderr_bytes).to_ascii_lowercase();
    lower.contains("unexpected argument")
        || lower.contains("unrecognized option")
        || lower.contains("unknown flag")
        || lower.contains("unknown option")
        || lower.contains("wasn't expected")
}

fn run_command_bounded(cmd: &mut Command, tool_name: &str) -> Result<String, CommandFailure> {
    run_with_input(cmd, tool_name, None)
}

fn run_with_input(
    cmd: &mut Command,
    tool_name: &str,
    input: Option<&str>,
) -> Result<String, CommandFailure> {
    let mut child = cmd
        .stdin(if input.is_some() {
            Stdio::piped()
        } else {
            Stdio::null()
        })
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .map_err(|err| CommandFailure {
            message: format!("{tool_name} failed to start: {err}"),
            unsupported_flag: false,
        })?;

    if let Some(input) = input
        && !child
            .stdin
            .take()
            .is_some_and(|mut pipe| pipe.write_all(input.as_bytes()).is_ok())
    {
        let _ = child.kill();
        let _ = child.wait();
        return Err(CommandFailure {
            message: format!("{tool_name} input failed"),
            unsupported_flag: false,
        });
    }
    let mut stdout_pipe = child.stdout.take();
    let mut stderr_pipe = child.stderr.take();

    const MAX_CLI_OUTPUT_BYTES: u64 = 1_048_576;
    let stdout_handle = thread::spawn(move || {
        let mut buf = Vec::new();
        if let Some(ref mut pipe) = stdout_pipe {
            let _ = pipe.take(MAX_CLI_OUTPUT_BYTES).read_to_end(&mut buf);
        }
        buf
    });
    let stderr_handle = thread::spawn(move || {
        let mut buf = Vec::new();
        if let Some(ref mut pipe) = stderr_pipe {
            let _ = pipe.take(MAX_CLI_OUTPUT_BYTES).read_to_end(&mut buf);
        }
        buf
    });

    let deadline = Instant::now() + CLI_TIMEOUT;
    let status = loop {
        match child.try_wait() {
            Ok(Some(status)) => break status,
            Ok(None) if Instant::now() < deadline => thread::sleep(Duration::from_millis(20)),
            Ok(None) => {
                let _ = child.kill();
                let _ = child.wait();
                let _ = stdout_handle.join();
                let _ = stderr_handle.join();
                return Err(CommandFailure {
                    message: format!("{tool_name} timed out"),
                    unsupported_flag: false,
                });
            }
            Err(err) => {
                let _ = child.kill();
                let _ = child.wait();
                let _ = stdout_handle.join();
                let _ = stderr_handle.join();
                return Err(CommandFailure {
                    message: format!("{tool_name} wait failed: {err}"),
                    unsupported_flag: false,
                });
            }
        }
    };

    let stdout_bytes = stdout_handle.join().unwrap_or_default();
    let stderr_bytes = stderr_handle.join().unwrap_or_default();

    if !status.success() {
        return Err(CommandFailure {
            message: format!("{tool_name} exited with {status}"),
            unsupported_flag: stderr_indicates_unsupported_flag(&stderr_bytes),
        });
    }

    Ok(String::from_utf8_lossy(&stdout_bytes).into_owned())
}

fn find_executable_in_path(name: &str) -> bool {
    let Some(path_var) = env::var_os("PATH") else {
        return false;
    };
    for dir in env::split_paths(&path_var) {
        let candidate = dir.join(name);
        if is_executable(&candidate) {
            return true;
        }
    }
    false
}

fn is_executable(path: &Path) -> bool {
    fs::metadata(path)
        .is_ok_and(|meta| meta.is_file() && (meta.permissions().mode() & 0o111 != 0))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn pass_passwords_are_literal_and_otp_seeds_are_never_logins() {
        for password in ["username: private", "password:  secret  ", "  spaces  "] {
            let entry = parse_pass_entry(&format!("{password}\n"), Some("alice")).unwrap();
            assert_eq!(entry.username, "alice");
            assert_eq!(entry.password, password);
        }
        let entry = parse_pass_entry("secret\r\nLogin: bob\r\notpauth://totp/test", None).unwrap();
        assert_eq!(entry.username, "bob");
        assert_eq!(entry.password, "secret");
        for raw in [
            "",
            "\nuser: name",
            " OTPAuth://totp/test",
            "otpauth-migration://offline",
        ] {
            assert!(parse_pass_entry(raw, Some("alice")).is_none());
        }
        assert!(!valid_account("bob\u{202e}alice"));
        assert!(check_host(".git").is_err());
        assert!(check_host("example.com;id").is_err());
        assert!(check_host("example.com $(whoami)").is_err());
        assert!(check_host("[::1]").is_ok());
        assert!(check_host("sub.example.com").is_ok());
    }

    #[test]
    fn autofill_and_generated_password_js_include_visibility_and_action_guards() {
        let entry = PasswordEntry {
            username: "alice".to_string(),
            password: "secret".to_string(),
        };
        let fill_js = autofill_js(&entry, PasswordMode::Fill, "https://example.com:443");
        let gen_js = fill_generated_password_js("G3n!Pass12345678", "https://example.com:443");
        for js in [&fill_js, &gen_js] {
            assert!(js.contains("checkVisibility"));
            assert!(js.contains("opacity < 0.1"));
            assert!(js.contains("rect.width >= 10"));
            assert!(js.contains("inset(100%"));
            assert!(js.contains("hasCrossOriginFormAction"));
            assert!(js.contains("cross_origin_form"));
            assert!(js.contains("Node.prototype, \"baseURI\""));
            assert!(js.contains("baseUriGetter.get.call(document)"));
            assert!(js.contains("Element.prototype.getAttribute"));
            assert!(js.contains("getOwnerForm(sub) !== form"));
            assert!(js.contains("matchesExpectedOrigin"));
            assert!(js.contains("origin_changed"));
            assert!(js.contains("HTMLInputElement.prototype, \"value\""));
            assert!(!js.contains("elemQueryAll"));
        }
        assert!(fill_js.contains("docQueryAll.call(document, 'input[type=\"password\"]')"));
    }

    #[test]
    fn cli_errors_do_not_leak_raw_stderr_and_flag_detection_is_narrow() {
        assert!(stderr_indicates_unsupported_flag(b"error: unexpected argument '--full'"));
        assert!(stderr_indicates_unsupported_flag(b"unrecognized option '--full'"));
        assert!(stderr_indicates_unsupported_flag(
            b"error: found argument '--full' which wasn't expected"
        ));
        assert!(!stderr_indicates_unsupported_flag(b"unknown entry for host"));
        let err = match run_command_bounded(
            Command::new("sh").args(["-c", "echo super-secret-leak >&2; exit 1"]),
            "test-cli",
        ) {
            Ok(_) => panic!("expected command failure"),
            Err(err) => err,
        };
        assert!(!err.message.contains("super-secret-leak"));
        assert!(err.message.contains("test-cli exited with"));
        assert!(!err.unsupported_flag);
    }
}
