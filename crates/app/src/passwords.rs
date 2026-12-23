use std::env;
use std::fs;
use std::io::Read;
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

/// Fetches credentials for `host` from an external CLI password manager.
///
/// Runs with stdin closed and a bounded timeout. Never includes stdout (secrets)
/// in returned error messages.
pub fn fetch_credentials(
    provider: PasswordProvider,
    host: &str,
    db: Option<&str>,
    custom_cmd: Option<&str>,
) -> Result<PasswordEntry, String> {
    let host = host.trim();
    if host.is_empty() || host.starts_with('-') {
        return Err("Invalid host for password lookup".to_string());
    }

    match provider {
        PasswordProvider::Auto => Err("No password CLI provider resolved".to_string()),
        PasswordProvider::Rbw => fetch_rbw(host),
        PasswordProvider::Pass => fetch_and_parse(
            Command::new("pass").args(["show", host]),
            "pass",
            host,
        ),
        PasswordProvider::Keepassxc => {
            let db_path = db
                .map(str::trim)
                .filter(|s| !s.is_empty())
                .ok_or_else(|| {
                    "Set b.opt.password_db to your .kdbx file path for keepassxc".to_string()
                })?;
            let mut cmd = Command::new("keepassxc-cli");
            cmd.args(["show", "-s", db_path, host]);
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
            Command::new("bw").args(["get", "password", host]),
            "bw",
            host,
        ),
        PasswordProvider::Custom => {
            let raw_cmd = custom_cmd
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

/// Builds JS that fills username and/or password fields using native value
/// setters so React/Vue-controlled inputs update cleanly.
pub fn autofill_js(entry: &PasswordEntry, mode: PasswordMode) -> String {
    let user_lit = js_string_literal(&entry.username);
    let pass_lit = match mode {
        PasswordMode::Fill => js_string_literal(&entry.password),
        PasswordMode::User | PasswordMode::Copy | PasswordMode::Generate(_) | PasswordMode::List => {
            "\"\"".to_string()
        }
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
  var user = {user_lit};
  var pass = {pass_lit};
  var fillPass = {fill_password};
  var fillUser = {fill_user};

  function isVisible(el) {{
    if (!el || el.disabled || el.readOnly) return false;
    if (typeof el.checkVisibility === "function" && !el.checkVisibility({{ checkOpacity: true, checkVisibilityCSS: true }})) {{
      return false;
    }}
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
    ) {{
      return false;
    }}
    var rect = el.getBoundingClientRect();
    return (
      rect.width >= 10 &&
      rect.height >= 10 &&
      rect.bottom > 0 &&
      rect.right > 0 &&
      rect.top < (window.innerHeight || document.documentElement.clientHeight || 0) &&
      rect.left < (window.innerWidth || document.documentElement.clientWidth || 0)
    );
  }}

  function hasCrossOriginFormAction(el) {{
    if (!el || !el.form) return false;
    var rawAction = el.form.getAttribute("action");
    if (!rawAction || !rawAction.trim()) return false;
    try {{
      var resolved = new URL(rawAction, window.location.href);
      return resolved.origin !== window.location.origin;
    }} catch (_) {{
      return true;
    }}
  }}

  function isUsernameCandidate(el) {{
    if (!isVisible(el)) return false;
    if ((el.tagName || "").toLowerCase() !== "input") return false;
    var rawType = el.getAttribute("type");
    if (!rawType) return true;
    var t = rawType.toLowerCase();
    return t === "text" || t === "email" || t === "tel";
  }}

  function setNativeValue(el, value) {{
    var desc = Object.getOwnPropertyDescriptor(window.HTMLInputElement.prototype, "value");
    if (desc && desc.set) {{
      desc.set.call(el, value);
    }} else {{
      el.value = value;
    }}
    el.dispatchEvent(new Event("input", {{ bubbles: true }}));
    el.dispatchEvent(new Event("change", {{ bubbles: true }}));
  }}

  function findPrecedingUser(pwInput) {{
    var scope = pwInput.form ? pwInput.form.elements : document.querySelectorAll("input");
    var seenPw = false;
    for (var i = scope.length - 1; i >= 0; i--) {{
      var el = scope[i];
      if (el === pwInput) {{
        seenPw = true;
        continue;
      }}
      if (seenPw && isUsernameCandidate(el)) return el;
    }}
    if (pwInput.form) {{
      var all = document.querySelectorAll("input");
      seenPw = false;
      for (var j = all.length - 1; j >= 0; j--) {{
        if (all[j] === pwInput) {{
          seenPw = true;
          continue;
        }}
        if (seenPw && isUsernameCandidate(all[j])) return all[j];
      }}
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
      var nodes = document.querySelectorAll(selectors[s]);
      for (var i = 0; i < nodes.length; i++) {{
        if (isUsernameCandidate(nodes[i])) return nodes[i];
      }}
    }}
    return null;
  }}

  var pwInputs = document.querySelectorAll('input[type="password"]');
  var pwInput = null;
  for (var i = 0; i < pwInputs.length; i++) {{
    if (isVisible(pwInputs[i])) {{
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

  user = "";
  pass = "";
  return filled ? "filled" : "no_form";
}})();"#
    )
}

/// Builds JS that fills visible same-origin password inputs with a newly generated password.
pub fn fill_generated_password_js(password: &str) -> String {
    let pass_lit = js_string_literal(password);
    format!(
        r#"(function() {{
  var pw = {pass_lit};
  function isVisible(el) {{
    if (!el || el.disabled || el.readOnly) return false;
    if (typeof el.checkVisibility === "function" && !el.checkVisibility({{ checkOpacity: true, checkVisibilityCSS: true }})) {{
      return false;
    }}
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
    ) {{
      return false;
    }}
    var rect = el.getBoundingClientRect();
    return (
      rect.width >= 10 &&
      rect.height >= 10 &&
      rect.bottom > 0 &&
      rect.right > 0 &&
      rect.top < (window.innerHeight || document.documentElement.clientHeight || 0) &&
      rect.left < (window.innerWidth || document.documentElement.clientWidth || 0)
    );
  }}
  function hasCrossOriginFormAction(el) {{
    if (!el || !el.form) return false;
    var rawAction = el.form.getAttribute("action");
    if (!rawAction || !rawAction.trim()) return false;
    try {{
      var resolved = new URL(rawAction, window.location.href);
      return resolved.origin !== window.location.origin;
    }} catch (_) {{
      return true;
    }}
  }}
  var inputs = document.querySelectorAll('input[type="password"]');
  var primary = null;
  for (var i = 0; i < inputs.length; i++) {{
    if (isVisible(inputs[i])) {{
      primary = inputs[i];
      break;
    }}
  }}
  if (!primary) {{
    pw = "";
    return "no_form";
  }}
  if (hasCrossOriginFormAction(primary)) {{
    pw = "";
    return "cross_origin_form";
  }}
  var desc = Object.getOwnPropertyDescriptor(window.HTMLInputElement.prototype, "value");
  var scope = primary.form ? primary.form.querySelectorAll('input[type="password"]') : [primary];
  var filled = false;
  for (var j = 0; j < scope.length; j++) {{
    var el = scope[j];
    if (!isVisible(el) || hasCrossOriginFormAction(el)) continue;
    if (desc && desc.set) {{
      desc.set.call(el, pw);
    }} else {{
      el.value = pw;
    }}
    el.dispatchEvent(new Event("input", {{ bubbles: true }}));
    el.dispatchEvent(new Event("change", {{ bubbles: true }}));
    filled = true;
    if (!primary.form || j >= 1) break;
  }}
  pw = "";
  return filled ? "filled" : "no_form";
}})();"#
    )
}

fn fetch_rbw(host: &str) -> Result<PasswordEntry, String> {
    let mut full_cmd = Command::new("rbw");
    full_cmd.args(["get", "--full", host]);
    match run_command_bounded(&mut full_cmd, "rbw") {
        Ok(stdout) => {
            if let Some(entry) = parse_credential_output(&stdout) {
                return Ok(entry);
            }
        }
        Err(err) => {
            let lower = err.to_ascii_lowercase();
            let flag_unsupported = lower.contains("unexpected argument")
                || lower.contains("unknown")
                || lower.contains("unrecognized");
            if !flag_unsupported {
                return Err(err);
            }
        }
    }

    fetch_and_parse(Command::new("rbw").args(["get", host]), "rbw", host)
}

fn fetch_and_parse(cmd: &mut Command, tool_name: &str, host: &str) -> Result<PasswordEntry, String> {
    let stdout = run_command_bounded(cmd, tool_name)?;
    parse_credential_output(&stdout).ok_or_else(|| format!("No password found for {host}"))
}

fn run_command_bounded(cmd: &mut Command, tool_name: &str) -> Result<String, String> {
    let mut child = cmd
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .map_err(|err| format!("{tool_name} failed to start: {err}"))?;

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
                return Err(format!("{tool_name} timed out"));
            }
            Err(err) => {
                let _ = child.kill();
                let _ = child.wait();
                return Err(format!("{tool_name} wait failed: {err}"));
            }
        }
    };

    let stdout_bytes = stdout_handle.join().unwrap_or_default();
    let stderr_bytes = stderr_handle.join().unwrap_or_default();

    if !status.success() {
        let stderr_line = String::from_utf8_lossy(&stderr_bytes)
            .lines()
            .map(str::trim)
            .find(|line| !line.is_empty())
            .map(|line| {
                let clipped: String = line.chars().take(120).collect();
                clipped
            });
        return match stderr_line {
            Some(msg) => Err(format!("{tool_name}: {msg}")),
            None => Err(format!("{tool_name} exited with {status}")),
        };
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
    fn autofill_and_generated_password_js_include_visibility_and_action_guards() {
        let entry = PasswordEntry {
            username: "alice".to_string(),
            password: "secret".to_string(),
        };
        let fill_js = autofill_js(&entry, PasswordMode::Fill);
        let gen_js = fill_generated_password_js("G3n!Pass12345678");
        for js in [&fill_js, &gen_js] {
            assert!(js.contains("checkVisibility"));
            assert!(js.contains("opacity < 0.1"));
            assert!(js.contains("rect.width >= 10"));
            assert!(js.contains("inset(100%"));
            assert!(js.contains("hasCrossOriginFormAction"));
            assert!(js.contains("cross_origin_form"));
        }
    }
}
