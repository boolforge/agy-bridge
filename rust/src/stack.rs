//! The stack of the bridge, started from Rust: the daemon, the tunnel, the
//! ssh, the adb and the card.  There is no shell installer any more.

use std::fs;
use std::path::Path;
use std::process::{Command, Stdio};
use std::time::{Duration, Instant};

fn say(msg: &str) {
    println!("[stack] {}", msg);
}

/// The environment of the components.
fn env_of(root: &str, state: &str, prefix: &str, app_runtime: &str) -> Vec<(String, String)> {
    vec![
        ("AGY_BRIDGE_ROOT".to_string(), root.to_string()),
        ("AGY_BRIDGE_STATE".to_string(), state.to_string()),
        ("HOME".to_string(), state.to_string()),
        ("PREFIX".to_string(), prefix.to_string()),
        ("LD_LIBRARY_PATH".to_string(), format!("{}/lib", prefix)),
        (
            "PATH".to_string(),
            format!(
                "{}:/system/bin:/vendor/bin:/sbin:/bin:/usr/bin:{}",
                prefix, app_runtime
            ),
        ),
    ]
}

/// The daemon of the bridge (it IS the MCP gateway and the CDP proxy).
pub fn start_daemon(root: &str, state: &str, prefix: &str, app_runtime: &str) -> bool {
    let daemon = format!("{}/bin/agy-bridged", prefix);
    if !Path::new(&daemon).exists() {
        say("the daemon is not installed");
        return false;
    }
    let mut cmd = Command::new(&daemon);
    for (k, v) in env_of(root, state, prefix, app_runtime) {
        cmd.env(k, v);
    }
    cmd.stdout(Stdio::null()).stderr(Stdio::null());
    match cmd.spawn() {
        Ok(child) => {
            say(&format!("the daemon is running (PID {})", child.id()));
            true
        }
        Err(e) => {
            say(&format!("the daemon did not start: {}", e));
            false
        }
    }
}

/// The public door: the connector of Cloudflare.  It is retried until the
/// network is there (at the boot of the phone there is none).
pub fn start_tunnel(root: &str, state: &str, prefix: &str, app_runtime: &str) -> Option<String> {
    let _ = (root, app_runtime);
    let connector = format!("{}/bin/cloudflared", prefix);
    if !Path::new(&connector).exists() {
        say("cloudflared is not installed");
        return None;
    }
    let log = format!("{}/tunnel.log", state);
    let url_file = format!("{}/tunnel_url", state);
    for attempt in 1..=6 {
        let _ = fs::remove_file(&url_file);
        let _ = fs::write(&log, b"");
        let err_file = fs::OpenOptions::new()
            .create(true)
            .append(true)
            .open(&log)
            .ok();
        let mut cmd = Command::new(&connector);
        cmd.args([
            "tunnel",
            "--no-autoupdate",
            "--protocol",
            "http2",
            "--url",
            "http://127.0.0.1:8787",
        ])
        .stdout(Stdio::null())
        .stdin(Stdio::null());
        match err_file {
            Some(f) => {
                cmd.stderr(Stdio::from(f));
            }
            None => {
                cmd.stderr(Stdio::null());
            }
        }
        cmd.env("GODEBUG", "netdns=cgo");
        cmd.env("LD_LIBRARY_PATH", format!("{}/lib", prefix));
        let _ = cmd.spawn();
        let deadline = Instant::now() + Duration::from_secs(45);
        while Instant::now() < deadline {
            std::thread::sleep(Duration::from_secs(1));
            if let Ok(text) = fs::read_to_string(&log) {
                if let Some(url) = extract_url(&text) {
                    let _ = fs::write(&url_file, format!("{}\n", url));
                    say(&format!("the tunnel is live: {}", url));
                    return Some(url);
                }
            }
        }
        say(&format!("the connector did not answer (try {}/6)", attempt));
    }
    None
}

/// The URL of the connector, in its log.
fn extract_url(text: &str) -> Option<String> {
    for word in text.split_whitespace() {
        let word = word.trim_matches(|c: char| !c.is_ascii_graphic());
        if word.starts_with("https://") && word.contains(".trycloudflare.com") {
            let cleaned: String = word
                .chars()
                .take_while(|c| {
                    c.is_ascii_alphanumeric() || *c == '.' || *c == '-' || *c == '/' || *c == ':'
                })
                .collect();
            return Some(cleaned);
        }
    }
    None
}

/// The ssh of the phone (dropbear, 2 MB of RAM), with the keys of the owner.
pub fn start_ssh(root: &str, state: &str, prefix: &str, app_runtime: &str) -> bool {
    let _ = (root, state);
    let port: u16 = std::env::var("AGY_SSH_PORT")
        .ok()
        .and_then(|v| v.parse().ok())
        .unwrap_or(8022);
    let dropbear = format!("{}/bin/dropbear", prefix);
    let key_dir = format!("{}/dropbear", prefix);
    let key = format!("{}/ed25519_host_key", key_dir);
    if !Path::new(&dropbear).exists() {
        say("there is no dropbear in the prefix: the ssh is not started");
        return false;
    }
    let _ = fs::create_dir_all(&key_dir);
    if !Path::new(&key).exists() {
        let keygen = format!("{}/bin/dropbearkey", app_runtime);
        let _ = Command::new(&keygen)
            .args(["-t", "ed25519", "-f", &key])
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .status();
    }
    let pid_file = format!("{}/dropbear.pid", state);
    let mut cmd = Command::new(&dropbear);
    cmd.args([
        "-r",
        &key,
        "-p",
        &format!("0.0.0.0:{}", port),
        "-P",
        &pid_file,
        "-E",
    ])
    .stdout(Stdio::null())
    .stderr(Stdio::null());
    let _ = cmd.spawn();
    std::thread::sleep(Duration::from_millis(400));
    say(&format!("the ssh is on :{}", port));
    true
}

/// The adb over TCP (the agent connects through it).
pub fn start_adb_tcp(port: u16) -> bool {
    let current = Command::new("/system/bin/getprop")
        .arg("service.adb.tcp.port")
        .output()
        .map(|o| String::from_utf8_lossy(&o.stdout).trim().to_string())
        .unwrap_or_default();
    if current == port.to_string() {
        say(&format!("the adb over TCP is already on :{}", port));
        return true;
    }
    let _ = Command::new("/system/bin/setprop")
        .args(["service.adb.tcp.port", &port.to_string()])
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .status();
    let _ = Command::new("/system/bin/stop").arg("adbd").status();
    let _ = Command::new("/system/bin/start").arg("adbd").status();
    say(&format!("the adb over TCP is enabled on :{}", port));
    true
}

/// The card of the connection: the URL, the token and the ways in.
pub fn write_card(root: &str, state: &str, url: &str, token: &str, ssh_port: u16, adb_port: u16) {
    let _ = root;
    let ip = lan_ip();
    let card = format!(
        r#"# ANDROID ROOT BRIDGE (`agy-bridged`, native, `https://github.com/boolforge/agy-bridge`)

## Connect
- Tunnel: `{url}`
- LAN: `http://{ip}:8787`
- Auth: `Authorization: Bearer {token}` (or `?token={token}`)
- SSH: `ssh -p {ssh_port} root@{ip}`
- ADB: `adb connect {ip}:{adb_port}` (root: `adb shell su -c ...`)

## Endpoints
- `GET /health` (no auth) | `GET /info`
- `POST /mcp/device` (JSON-RPC 2.0): shell_exec, read_file, write_file, list_dir,
  device_stats, packages, net_info, logcat_tail, mobile_action, screen_capture, ...
- `POST /mcp/thorium-devtools` (NATIVE, over the CDP): list_pages, new_page,
  navigate, evaluate, get_text, screenshot, click, type_text, cdp_raw
- `POST /mcp/thorium-superpowers` (NATIVE): thorium_tab_stats, thorium_tab_search,
  thorium_tab_open, thorium_tab_focus, thorium_tab_close_bulk, thorium_extract_page,
  thorium_cdp_raw, thorium_cookies, thorium_clusterx_action
- `/cdp/json/version` (the CDP of the browser, native)

## Rules
- Root: `shell_exec` with `"as_root":true`.
- The state of the bridge is in `{state}` (the tree of the root).
- The browser of Thorium is LAZY: it starts with the first client and it stops
  when the last one leaves.
"#,
        url = url,
        token = token,
        ip = ip,
        ssh_port = ssh_port,
        adb_port = adb_port,
        state = state
    );
    let in_state = format!("{}/00_MBCONNPROMPT.md", state);
    let _ = fs::write(&in_state, &card);
    let public = "/sdcard/Download/00_MBCONNPROMPT.md";
    if fs::write(public, &card).is_ok() {
        let _ = Command::new("/system/bin/content")
            .args([
                "call",
                "--uri",
                "content://media",
                "--method",
                "scan_file",
                "--arg",
                public,
            ])
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .status();
        say(&format!("the card is in {}", public));
    }
}

/// The IP of the phone on the wifi.
pub fn lan_ip() -> String {
    let lan = Command::new("/system/bin/ifconfig")
        .arg("wlan0")
        .output()
        .map(|o| String::from_utf8_lossy(&o.stdout).to_string())
        .unwrap_or_default();
    lan.split_whitespace()
        .skip(1)
        .find(|w| w.contains('.') && !w.contains(':'))
        .unwrap_or("")
        .to_string()
}

/// The beacon of the fleet: the state of the phone, in JSON.
pub fn write_beacon(state: &str, url: &str) {
    let beacon = format!(
        r#"{{
  "updated_at": "{now}",
  "tunnel_url": "{url}",
  "lan_ip": "{ip}",
  "mcp_port": 8787,
  "ssh_port": 8022,
  "adb_port": 5555,
  "ssh_user": "root"
}}
"#,
        now = now_iso(),
        url = url,
        ip = lan_ip()
    );
    let _ = fs::write(format!("{}/beacon.json", state), beacon);
}

/// Publish the beacon of the fleet (the gist).  It uses the gh of the phone:
/// the only tool of the runtime that the bridge still uses, and only for this.
pub fn publish_beacon(state: &str, app_runtime: &str) -> bool {
    let gh = format!("{}/bin/gh", app_runtime);
    if !Path::new(&gh).exists() {
        say("there is no gh in the runtime: the beacon is NOT published");
        return false;
    }
    let id_file = format!("{}/beacon_gist_id", state);
    let id = match fs::read_to_string(&id_file) {
        Ok(t) => t.trim().to_string(),
        Err(_) => return false,
    };
    if id.is_empty() {
        return false;
    }
    let beacon = format!("{}/beacon.json", state);
    if !Path::new(&beacon).exists() {
        return false;
    }
    let mut cmd = Command::new(&gh);
    cmd.args(["gist", "edit", &id, &beacon])
        .stdout(Stdio::null())
        .stderr(Stdio::null());
    cmd.env("HOME", state);
    let ok = cmd.status().map(|s| s.success()).unwrap_or(false);
    if ok {
        say("the beacon of the fleet is published");
    }
    ok
}

/// The moment, in ISO-8601 (the algorithm of Howard Hinnant, with the offset
/// of the March epoch).
fn now_iso() -> String {
    let secs = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_secs())
        .unwrap_or(0);
    let z = (secs / 86400) as i64 + 719_468;
    let era = (if z >= 0 { z } else { z - 146_096 }) / 146_097;
    let doe = (z - era * 146_097) as u64;
    let yoe = (doe - doe / 1460 + doe / 36524 - doe / 146_096) / 365;
    let y = yoe as i64 + era * 400;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let d = doy - (153 * mp + 2) / 5 + 1;
    let m = if mp < 10 { mp + 3 } else { mp - 9 };
    let y = if m <= 2 { y + 1 } else { y };
    let rem = secs % 86400;
    format!(
        "{:04}-{:02}-{:02}T{:02}:{:02}:{:02}Z",
        y,
        m,
        d,
        rem / 3600,
        (rem % 3600) / 60,
        rem % 60
    )
}
