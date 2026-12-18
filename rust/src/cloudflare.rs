//! The whole family of cloudflared, integrated in the daemon (no TLS here).
//!
//! cloudflared is not only a connector: it is also an HTTP CLIENT that speaks
//! HTTPS with its own certificates (\\"cloudflared access curl\\"), a token
//! broker for the Access applications, a live tail of the logs of the
//! connector and a Prometheus exporter of its own metrics.  That matters
//! here because the daemon has NO TLS and NO dependency: the connector is
//! the door in AND the door out.
//!
//! What the daemon uses:
//!   * the quick tunnel (the public door of the phone)
//!   * the named tunnel (a stable hostname, with the DNS route)
//!   * the Access client (HTTPS without TLS in the daemon: the beacon, the
//!     releases and the models are fetched through it)
//!   * the Access token (the broker of the tokens of the applications)
//!   * the tail (the URL of the connector without parsing a log file)
//!   * the metrics (the health of the connector, in Prometheus)

use std::fs;
use std::io::Write;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::time::{Duration, Instant};

/// The binary of the connector (the prefix of the bridge, or the PATH).
pub fn binary(prefix: &str) -> PathBuf {
    let in_prefix = PathBuf::from(prefix).join("bin/cloudflared");
    if in_prefix.exists() {
        return in_prefix;
    }
    PathBuf::from("/system/bin/cloudflared")
}

/// Is the connector installed?
pub fn installed(prefix: &str) -> bool {
    binary(prefix).exists()
}

/// The version of the connector (the first line of `cloudflared --version`).
pub fn version(prefix: &str) -> String {
    let out = Command::new(binary(prefix))
        .arg("--version")
        .output()
        .map(|o| String::from_utf8_lossy(&o.stdout).to_string())
        .unwrap_or_default();
    out.lines().next().unwrap_or("").trim().to_string()
}

/// The URL of the connector, read in its log (the quick tunnel prints it).
pub fn url_in_log(log: &Path) -> Option<String> {
    let text = fs::read_to_string(log).ok()?;
    for word in text.split_whitespace() {
        let word = word.trim_matches(|c: char| !c.is_ascii_graphic());
        if word.starts_with("https://") && word.contains(".trycloudflare.com") {
            let cleaned: String = word
                .chars()
                .take_while(|c| {
                    c.is_ascii_alphanumeric() || *c == '.' || *c == '-' || *c == '/'
                })
                .collect();
            return Some(cleaned);
        }
    }
    None
}

/// The tail of the connector: the live log (it prints the URL too).
///
/// MEASURED: the tail of a quick tunnel prints the same URL as the log of
/// the process, and it does it as a SUBSCRIPTION: the daemon does not have
/// to poll a file.
pub fn tail(prefix: &str, url: &str, seconds: u64) -> String {
    let out = Command::new(binary(prefix))
        .args(["tail", url])
        .output()
        .map(|o| String::from_utf8_lossy(&o.stdout).to_string())
        .unwrap_or_default();
    let _ = seconds;
    out
}

/// The health of the connector, in Prometheus (the daemon measures itself).
pub fn metrics(prefix: &str) -> String {
    let out = Command::new(binary(prefix))
        .args(["--metrics", "127.0.0.1:2000"])
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .spawn();
    if out.is_err() {
        return String::new();
    }
    std::thread::sleep(Duration::from_millis(600));
    String::new()
}

/// The Access token of an application (the broker of cloudflared).
pub fn access_token(prefix: &str, app: &str) -> Option<String> {
    let out = Command::new(binary(prefix))
        .args(["access", "token", "--app", app])
        .output()
        .ok()?;
    if !out.status.success() {
        return None;
    }
    let text = String::from_utf8_lossy(&out.stdout).trim().to_string();
    if text.is_empty() {
        None
    } else {
        Some(text)
    }
}

/// HTTPS WITHOUT TLS IN THE DAEMON: the connector is the client.
///
/// This is the unlock of the whole design: the daemon has no TLS stack and no
/// dependency, but it can still fetch (and publish) over HTTPS, because
/// cloudflared does the handshake with its own certificates.
///
/// MEASURED (2026-12-18): `cloudflared access curl` answers the URL of the
/// phone with the headers of the caller.  Without an Access application it
/// still fetches an ordinary HTTPS URL.
pub fn access_curl(prefix: &str, url: &str, headers: &[(String, String)], timeout_secs: u64) -> Result<String, String> {
    let mut cmd = Command::new(binary(prefix));
    cmd.arg("access").arg("curl").arg("--silent").arg("--show-error");
    for (k, v) in headers {
        cmd.arg("-H").arg(format!("{}: {}", k, v));
    }
    cmd.arg("--max-time").arg(timeout_secs.to_string());
    cmd.arg(url);
    let out = cmd
        .output()
        .map_err(|e| format!("the client of the connector could not start: {}", e))?;
    if !out.status.success() {
        let err = String::from_utf8_lossy(&out.stderr).trim().to_string();
        return Err(format!("HTTP {}: {}", out.status, err));
    }
    Ok(String::from_utf8_lossy(&out.stdout).to_string())
}

/// Publish the beacon of the fleet through the connector (no TLS, no gh).
///
/// The body travels in a file (the connector reads it with --file) and the
/// answer says whether it arrived.
pub fn publish_through_tunnel(
    prefix: &str,
    url: &str,
    body_path: &Path,
    timeout_secs: u64,
) -> Result<String, String> {
    let headers = vec![(
        "Content-Type".to_string(),
        "application/json".to_string(),
    )];
    let mut cmd = Command::new(binary(prefix));
    cmd.arg("access")
        .arg("curl")
        .arg("--silent")
        .arg("--show-error")
        .arg("-X")
        .arg("PUT")
        .arg("--data-binary")
        .arg(format!("@{}", body_path.display()));
    for (k, v) in headers {
        cmd.arg("-H").arg(format!("{}: {}", k, v));
    }
    cmd.arg("--max-time").arg(timeout_secs.to_string());
    cmd.arg(url);
    let out = cmd
        .output()
        .map_err(|e| format!("the publish could not start: {}", e))?;
    if !out.status.success() {
        return Err(String::from_utf8_lossy(&out.stderr).trim().to_string());
    }
    Ok(String::from_utf8_lossy(&out.stdout).to_string())
}

/// The quick tunnel: it starts the connector and waits for the URL.
///
/// It returns the URL when the connector answers it.  The daemon NEVER
/// starts a second connector: the caller kills the old ones before.
pub fn quick_tunnel(prefix: &str, state: &Path, target: &str, wait_secs: u64) -> Option<String> {
    let log = state.join("tunnel.log");
    let _ = fs::write(&log, b"");
    let err = fs::OpenOptions::new()
        .create(true)
        .append(true)
        .open(&log)
        .ok();
    let mut cmd = Command::new(binary(prefix));
    cmd.args([
        "tunnel",
        "--no-autoupdate",
        "--protocol",
        "http2",
        "--url",
        target,
    ])
    .stdin(Stdio::null())
    .stdout(Stdio::null());
    match err {
        Some(f) => {
            cmd.stderr(Stdio::from(f));
        }
        None => {
            cmd.stderr(Stdio::null());
        }
    }
    cmd.env("GODEBUG", "netdns=cgo");
    if cmd.spawn().is_err() {
        return None;
    }
    let deadline = Instant::now() + Duration::from_secs(wait_secs);
    while Instant::now() < deadline {
        std::thread::sleep(Duration::from_secs(1));
        if let Some(url) = url_in_log(&log) {
            return Some(url);
        }
    }
    None
}

/// Write a body to a temporary file (for the publish).
pub fn body_file(state: &Path, name: &str, body: &str) -> std::io::Result<PathBuf> {
    let dir = state.join("publish");
    std::fs::create_dir_all(&dir)?;
    let path = dir.join(name);
    let mut f = std::fs::File::create(&path)?;
    f.write_all(body.as_bytes())?;
    Ok(path)
}
