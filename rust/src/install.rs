//! The installer of the bridge, in pure Rust (zero dependencies).
//!
//! ONE command puts the whole bridge in the phone:
//!
//!     agy-bridged install
//!
//! It does, and it VERIFIES every step:
//!   1. the environment (root, the private dir of the app, the prefix)
//!   2. the sources: the branch of the repository (git, or the tarball)
//!   3. the native daemon: it is BUILT on the phone (cargo, zero deps)
//!   4. the scripts of Thorium: installed with the right shebangs, and the
//!      old ones are backed up (never deleted)
//!   5. the boot hooks: the bridge (99) and the watcher of the tunnel (98),
//!      so the phone heals its own door from now on
//!   6. the start: the gateway, the tunnel, the ssh, the adb, the watchdog
//!   7. the verification: the health answers, the URL is live, the beacon
//!      carries it, the CDP is lazy (the browser is down)
//!   8. the card: 00_MBCONNPROMPT.md with the live URL
//!
//! Nothing of the user is deleted and the modules are never touched.
//!
//! The flags:
//!   --branch <name>   the branch to install (default feature/thorium-always-on)
//!   --repo <url>      the repository
//!   --src <dir>       where the sources are unpacked
//!   --no-build        keep the installed daemon
//!   --eager           start the browser of Thorium (the old behavior)

use std::env;
use std::fs;
use std::io::{Read, Write};
use std::os::unix::fs::PermissionsExt;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::time::Duration;

const DEFAULT_BRANCH: &str = "feature/thorium-always-on";
const DEFAULT_REPO: &str = "https://github.com/boolforge/agy-bridge.git";
const DEFAULT_SRC: &str = "/data/local/tmp/agy-autoinstall";
const THORIUM_SCRIPTS: [&str; 7] = [
    "thorium-cdp-ctl",
    "thorium-cdp-bridge",
    "thorium-cdp-watchdog",
    "thorium-devtools-mcp",
    "thorium-superpowers-mcp",
    "thorium-superpowers-mcp-sh",
    "thorium-ext-install",
];

fn say(msg: impl std::fmt::Display) {
    println!("[install] {}", msg);
}

fn warn(msg: impl std::fmt::Display) {
    println!("[install] WARNING: {}", msg);
}

/// The real uid of this process, read from /proc (no libc needed).
fn uid() -> Option<u32> {
    let status = fs::read_to_string("/proc/self/status").ok()?;
    for line in status.lines() {
        if let Some(rest) = line.strip_prefix("Uid:") {
            return rest.split_whitespace().next()?.parse::<u32>().ok();
        }
    }
    None
}

fn set_mode(path: &Path, mode: u32) {
    if let Ok(meta) = fs::metadata(path) {
        let mut perms = meta.permissions();
        perms.set_mode(mode);
        let _ = fs::set_permissions(path, perms);
    }
}

/// Run a program and wait for it.  Returns true when it finished with 0.
fn run_cmd(program: &str, args: &[&str], cwd: Option<&Path>, quiet: bool) -> bool {
    let mut cmd = Command::new(program);
    cmd.args(args);
    if let Some(dir) = cwd {
        cmd.current_dir(dir);
    }
    if quiet {
        cmd.stdout(Stdio::null()).stderr(Stdio::null());
    }
    match cmd.status() {
        Ok(st) => st.success(),
        Err(_) => false,
    }
}

/// The environment of the phone: the prefix of the app and the paths.
fn phone_env(root: &str, state: &str, prefix: &str) -> Vec<(String, String)> {
    let bin = format!("{}/bin", prefix);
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
                bin,
                env::var("PATH").unwrap_or_default()
            ),
        ),
    ]
}

/// The first line of a file.
fn first_line(path: &Path) -> String {
    fs::read_to_string(path)
        .ok()
        .and_then(|s| s.lines().next().map(|l| l.to_string()))
        .unwrap_or_default()
}

/// Rewrite the shebang of a script so it uses the interpreter of the phone.
fn fix_shebang(path: &Path, interpreter: &Interpreter) {
    let head = first_line(path);
    if !head.starts_with("#!") {
        return;
    }
    let wanted = if head.contains("python") {
        interpreter.python.clone()
    } else if head.contains("node") {
        interpreter.node.clone()
    } else {
        return;
    };
    if wanted.is_empty() || head == format!("#!{}", wanted) {
        return;
    }
    if let Ok(body) = fs::read_to_string(path) {
        let rest: String = body
            .split_once('\n')
            .map(|(_, r)| r.to_string())
            .unwrap_or_default();
        let _ = fs::write(path, format!("#!{}\n{}", wanted, rest));
    }
}

struct Interpreter {
    python: String,
    node: String,
}

/// A minimal HTTP GET (no TLS): the local health of the bridge.
fn http_get(host: &str, port: u16, path: &str, timeout: Duration) -> Option<String> {
    use std::net::TcpStream;
    let addr = format!("{}:{}", host, port);
    let mut stream = TcpStream::connect(&addr).ok()?;
    stream.set_read_timeout(Some(timeout)).ok()?;
    stream.set_write_timeout(Some(timeout)).ok()?;
    let request = format!(
        "GET {} HTTP/1.1\r\nHost: {}\r\nUser-Agent: agy-bridged\r\nConnection: close\r\n\r\n",
        path, addr
    );
    stream.write_all(request.as_bytes()).ok()?;
    let mut buf = String::new();
    stream.read_to_string(&mut buf).ok()?;
    Some(buf)
}

fn file_contains(path: &Path, needle: &str) -> bool {
    fs::read_to_string(path)
        .map(|s| s.contains(needle))
        .unwrap_or(false)
}

fn write_hook(path: &Path, body: &str) -> bool {
    if fs::write(path, body).is_ok() {
        set_mode(path, 0o755);
        true
    } else {
        false
    }
}

fn hook_bridge(root: &str, state: &str, prefix: &str) -> String {
    format!(
        r#"#!/system/bin/sh
# Auto-start agy-bridge on Android boot (independent of the Antigravity app).
# It waits for the boot AND for the network: at the boot there is none, and a
# connector that starts without it dies (measured 2026-12-18 on the SM-G998B).
# The bridge lives in the PRIVILEGED tree of the root: {root}
while [ "$(getprop sys.boot_completed)" != "1" ]; do sleep 2; done
sleep 20
i=0
while [ "$i" -lt 30 ]; do
  if ping -c 1 -W 2 1.1.1.1 >/dev/null 2>&1; then break; fi
  i=$((i + 1))
  sleep 5
done
am broadcast -a com.tailscale.ipn.CONNECT_VPN -n com.tailscale.ipn/.IPNReceiver >/dev/null 2>&1 || true
AGY_BRIDGE_ROOT={root} AGY_BRIDGE_STATE={state} HOME={state} PREFIX={prefix} \
LD_LIBRARY_PATH={prefix}/lib \
PATH={prefix}/bin:/system/bin:/vendor/bin \
  {prefix}/bin/agy-bridge start >/dev/null 2>&1 &
"#
    )
}

fn hook_tunnel_watch(root: &str, state: &str, prefix: &str) -> String {
    format!(
        r#"#!/system/bin/sh
# The watcher of the public door: the phone has to heal its own tunnel.
#
# MEASURED (2026-12-18): the connector dies with the network and the phone
# stayed unreachable until a human ran a command.  This loop is the answer:
# every 60 s it checks that the connector lives and that the URL is there.
URL_FILE={state}/tunnel_url
LOG={state}/tunnel-watch.log
while true; do
  sleep 60
  pid=$(pidof cloudflared 2>/dev/null | awk '{{print $1}}')
  url=$(cat "$URL_FILE" 2>/dev/null)
  if [ -z "$pid" ] || [ -z "$url" ]; then
    echo "$(date -u +%FT%TZ) the connector is down: it is restarted" >>"$LOG" 2>/dev/null
    AGY_BRIDGE_ROOT={root} AGY_BRIDGE_STATE={state} HOME={state} PREFIX={prefix} \
    LD_LIBRARY_PATH={prefix}/lib PATH={prefix}/bin:/system/bin:/vendor/bin \
      {prefix}/bin/agy-bridge start >/dev/null 2>&1
  fi
done
"#
    )
}

const HOOK_BRIDGE_UNUSED: &str = r#"#!/system/bin/sh
# Auto-start agy-bridge on Android boot (independent of the Antigravity app).
# It waits for the boot AND for the network: at the boot there is none, and a
# connector that starts without it dies (measured 2026-12-18 on the SM-G998B).
while [ "$(getprop sys.boot_completed)" != "1" ]; do sleep 2; done
sleep 20
i=0
while [ "$i" -lt 30 ]; do
  if ping -c 1 -W 2 1.1.1.1 >/dev/null 2>&1; then break; fi
  i=$((i + 1))
  sleep 5
done
am broadcast -a com.tailscale.ipn.CONNECT_VPN -n com.tailscale.ipn/.IPNReceiver >/dev/null 2>&1 || true
HOME=/data/user/0/com.agy/files PREFIX=/data/user/0/com.agy/files/usr \
LD_LIBRARY_PATH=/data/user/0/com.agy/files/usr/lib \
PATH=/data/user/0/com.agy/files/usr/bin:/system/bin \
  /data/user/0/com.agy/files/usr/bin/agy-bridge start >/dev/null 2>&1 &
"#;

const HOOK_TUNNEL_WATCH: &str = r#"#!/system/bin/sh
# The watcher of the public door: the phone has to heal its own tunnel.
#
# MEASURED (2026-12-18): the connector dies with the network and the phone
# stayed unreachable until a human ran a command.  This loop is the answer:
# every 60 s it checks that the connector lives and that the URL is there.
PREFIX=/data/user/0/com.agy/files/usr
URL_FILE=/data/user/0/com.agy/files/agy-bridge/tunnel_url
LOG=/data/user/0/com.agy/files/agy-bridge/tunnel-watch.log
while true; do
  sleep 60
  pid=$(pidof cloudflared 2>/dev/null | awk '{print $1}')
  url=$(cat "$URL_FILE" 2>/dev/null)
  if [ -z "$pid" ] || [ -z "$url" ]; then
    echo "$(date -u +%FT%TZ) the connector is down: it is restarted" >>"$LOG" 2>/dev/null
    HOME=/data/user/0/com.agy/files PREFIX="$PREFIX" LD_LIBRARY_PATH="$PREFIX/lib" \
    PATH="$PREFIX/bin:/system/bin:/vendor/bin" "$PREFIX/bin/agy-bridge" start >/dev/null 2>&1
  fi
done
"#;

pub fn run(args: &[String]) -> i32 {
    // The PRIVILEGED tree of the root.  The bridge does NOT live in the
    // private dir of the app: that dir belongs to the app (uninstall it and
    // the bridge dies, and a root script inside an app-owned dir is a hole).
    // The runtime of the app is only READ: the interpreters and the
    // toolchain of the build.
    let root = env::var("AGY_BRIDGE_ROOT").unwrap_or_else(|_| "/data/adb/agy-bridge".to_string());
    let state = env::var("AGY_BRIDGE_STATE").unwrap_or_else(|_| format!("{}/state", root));
    let prefix = env::var("PREFIX").unwrap_or_else(|_| format!("{}/usr", root));
    let bin = format!("{}/bin", prefix);
    let app_runtime = env::var("AGY_APP_RUNTIME").unwrap_or_else(|_| "/data/user/0/com.agy/files/usr".to_string());
    let _ = fs::create_dir_all(&bin);
    let _ = fs::create_dir_all(&state);
    let _ = fs::create_dir_all(format!("{}/lib", prefix));
    let mut branch = DEFAULT_BRANCH.to_string();
    let mut repo = DEFAULT_REPO.to_string();
    let mut src = DEFAULT_SRC.to_string();
    let mut no_build = false;
    let mut eager = false;
    let mut i = 0;
    while i < args.len() {
        match args[i].as_str() {
            "--branch" => {
                i += 1;
                branch = args.get(i).cloned().unwrap_or(branch);
            }
            "--repo" => {
                i += 1;
                repo = args.get(i).cloned().unwrap_or(repo);
            }
            "--src" => {
                i += 1;
                src = args.get(i).cloned().unwrap_or(src);
            }
            "--no-build" => no_build = true,
            "--eager" => eager = true,
            "--help" | "-h" => {
                println!("agy-bridged install [--branch <name>] [--repo <url>] [--src <dir>] [--no-build] [--eager]");
                return 0;
            }
            other => {
                warn(format!("the flag is unknown: {}", other));
            }
        }
        i += 1;
    }

    // 1. the environment
    if uid() != Some(0) {
        warn("this installer needs root: run it as");
        println!("    su -c '{} install'", format!("{}/agy-bridged", bin));
        return 1;
    }
    if !Path::new(&app_runtime).is_dir() {
        warn(format!(
            "the runtime of the app is missing: {} (the interpreters are needed)",
            app_runtime
        ));
        return 1;
    }
    // The new prefix is empty BY DESIGN (this is the first install): what
    // has to exist is the runtime of the app, which is only READ.
    if !Path::new(&app_runtime).join("bin").is_dir() {
        warn(format!("the runtime of the app is empty: {}", app_runtime));
        return 1;
    }
    // The token and the id of the gist MUST NOT change (the fleet
    // authenticates with the token): they are carried over.
    let old_state = env::var("AGY_OLD_STATE").unwrap_or_else(|_| "/data/user/0/com.agy/files/agy-bridge".to_string());
    let mut carried = 0;
    for name in ["token", "beacon_gist_id", "memory.md"] {
        let from = format!("{}/{}", old_state, name);
        let to = format!("{}/{}", state, name);
        if fs::metadata(&to).is_err() && fs::metadata(&from).is_ok() {
            if fs::copy(&from, &to).is_ok() {
                let _ = fs::set_permissions(&to, std::os::unix::fs::PermissionsExt::from_mode(0o600));
                carried += 1;
            }
        }
    }
    if carried > 0 {
        say(&format!(
            "{} file(s) of the old state carried over to {} (the token does not change)",
            carried, state
        ));
    }
    say(&format!(
        "the environment: root, root={}, state={}, prefix={}, branch={}",
        root, state, prefix, branch
    ));

    // 2. the interpreters of the runtime of the app are LINKED first: the
    // fetch needs git (or curl and tar) and the new prefix is empty by
    // design.  The app is only READ.
    for name in ["node", "python3", "bash", "git", "curl", "cargo", "tar"] {
        let target = format!("{}/bin/{}", app_runtime, name);
        let link = PathBuf::from(&bin).join(name);
        if Path::new(&target).exists() && !link.exists() {
            let _ = std::os::unix::fs::symlink(&target, &link);
        }
    }
    say(&format!("the interpreters are linked into {}", bin));

    // 2. the sources
    say(&format!("the sources: {} ({})", repo, branch));
    let src_path = PathBuf::from(&src);
    let _ = fs::remove_dir_all(&src_path);
    if fs::create_dir_all(&src_path).is_err() {
        warn(format!("the source dir could not be created: {}", src));
        return 1;
    }
    let git_candidates = [format!("{}/git", bin), format!("{}/bin/git", app_runtime)];
    let mut cloned = false;
    for git in git_candidates.iter() {
        if Path::new(git).exists()
            && run_cmd(git, &["clone", "--depth", "1", "-b", &branch, &repo, &src], None, true)
        {
            cloned = true;
            break;
        }
    }
    if cloned {
        say("the sources are cloned");
    } else {
        // the tarball: curl | tar (both are programs of the prefix)
        let curl_candidates = [format!("{}/curl", bin), format!("{}/bin/curl", app_runtime)];
        let tar_candidates = [format!("{}/tar", bin), format!("{}/bin/tar", app_runtime)];
        let curl = curl_candidates.iter().find(|c| Path::new(c).exists()).cloned();
        let tar = tar_candidates.iter().find(|c| Path::new(c).exists()).cloned();
        let (curl, tar) = match (curl, tar) {
            (Some(c), Some(t)) => (c, t),
            _ => {
                warn("there is no git and no curl/tar in the prefix");
                return 1;
            }
        };
        let url = format!(
            "https://codeload.github.com/boolforge/agy-bridge/tar.gz/{}",
            branch
        );
        let mut child = match Command::new(&curl)
            .args(["-fsSL", &url])
            .stdout(Stdio::piped())
            .stderr(Stdio::null())
            .spawn()
        {
            Ok(c) => c,
            Err(_) => {
                warn("the tarball could not be fetched");
                return 1;
            }
        };
        let stdout = child.stdout.take();
        let mut tar_child = match Command::new(&tar)
            .args(["xz", "-C", &src, "--strip-components=1"])
            .stdin(Stdio::piped())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .spawn()
        {
            Ok(c) => c,
            Err(_) => {
                warn("the tarball could not be unpacked");
                return 1;
            }
        };
        if let Some(mut pipe) = tar_child.stdin.take() {
            if let Some(mut out) = stdout {
                let mut buf = [0u8; 65536];
                loop {
                    match out.read(&mut buf) {
                        Ok(0) | Err(_) => break,
                        Ok(n) => {
                            if pipe.write_all(&buf[..n]).is_err() {
                                break;
                            }
                        }
                    }
                }
            }
        }
        let _ = tar_child.wait();
        say("the sources are the tarball");
    }
    let installer = src_path.join("bin").join("agy-bridge");
    if !installer.exists() {
        warn("the sources do not have the installer");
        return 1;
    }

    // 3. the native daemon
    let cargo = format!("{}/cargo", bin);
    if !no_build && Path::new(&cargo).exists() {
        say("the native daemon is built on the phone (cargo, zero dependencies)");
        let mut cmd = Command::new(&cargo);
        cmd.args(["build", "--release", "--offline"])
            .current_dir(src_path.join("rust"))
            .stdout(Stdio::null())
            .stderr(Stdio::null());
        for (k, v) in phone_env(&app_runtime, &app_runtime, &app_runtime) {
            cmd.env(k, v);
        }
        let built = cmd.status().map(|s| s.success()).unwrap_or(false);
        let built_binary = src_path.join("rust/target/release/agy-bridged");
        if built && built_binary.exists() {
            let backups = PathBuf::from(&state).join("backups");
            let _ = fs::create_dir_all(&backups);
            let dest = PathBuf::from(&bin).join("agy-bridged");
            if dest.exists() {
                let stamp = stamp();
                let _ = fs::copy(&dest, backups.join(format!("agy-bridged.{}", stamp)));
            }
            if fs::copy(&built_binary, &dest).is_ok() {
                set_mode(&dest, 0o755);
                say("the daemon is installed");
            } else {
                warn("the daemon could not be installed");
            }
        } else {
            warn("the build did not finish; the installed daemon is kept");
        }
    } else {
        say("the build is skipped: the installed daemon is kept");
    }

    // 4. the scripts of Thorium
    let interpreter = Interpreter {
        python: if Path::new(&format!("{}/python3", bin)).exists() {
            format!("{}/python3", bin)
        } else {
            String::new()
        },
        node: if Path::new(&format!("{}/node", bin)).exists() {
            format!("{}/node", bin)
        } else {
            String::new()
        },
    };
    let backups = PathBuf::from(&state).join("backups").join(format!("autoinstall-{}", stamp()));
    let _ = fs::create_dir_all(&backups);
    let mut installed = 0;
    for name in THORIUM_SCRIPTS.iter() {
        let src_file = src_path.join("thorium").join(name);
        if !src_file.exists() {
            continue;
        }
        let dest = PathBuf::from(&bin).join(name);
        if dest.exists() {
            let _ = fs::copy(&dest, backups.join(name));
        }
        if fs::copy(&src_file, &dest).is_ok() {
            set_mode(&dest, 0o755);
            fix_shebang(&dest, &interpreter);
            installed += 1;
        }
    }
    say(&format!(
        "the scripts of Thorium are installed ({} of {}, the backup is in {})",
        installed,
        THORIUM_SCRIPTS.len(),
        backups.display()
    ));

    // 5. the boot hooks
    let service_d = PathBuf::from("/data/adb/service.d");
    if fs::create_dir_all(&service_d).is_ok() {
        let hook = service_d.join("99-agy-bridge.sh");
        let watch = service_d.join("98-agy-tunnel-watch.sh");
        if write_hook(&hook, &hook_bridge(&root, &state, &prefix)) {
            say("the boot hook of the bridge is installed");
        } else {
            warn("the boot hook of the bridge could not be written");
        }
        if write_hook(&watch, &hook_tunnel_watch(&root, &state, &prefix)) {
            say("the watcher of the tunnel is installed: the phone heals its own door");
        } else {
            warn("the watcher of the tunnel could not be written");
        }
        // the old hook was named .b64: service.d only runs what ends in .sh, so
        // it never ran.  It is retired into the backup, never deleted.
        let old = service_d.join("98-agy-tunnel-watch.sh.b64");
        if old.exists() {
            let _ = fs::copy(&old, backups.join("98-agy-tunnel-watch.sh.b64"));
            let _ = fs::remove_file(&old);
            say("the old hook (.b64, it never ran) is retired into the backup");
        }
    } else {
        warn("the boot hooks dir could not be created");
    }

    // 6. the start
    say("the bridge is started");
    let bash = [format!("{}/bash", bin), "/system/bin/bash".to_string()]
        .into_iter()
        .find(|p| Path::new(p).exists());
    if let Some(bash) = bash {
        let mut cmd = Command::new(&bash);
        cmd.arg(&installer).arg("start");
        if eager {
            cmd.env("THORIUM_EAGER", "1");
        }
        for (k, v) in phone_env(&root, &state, &prefix) {
            cmd.env(k, v);
        }
        let _ = cmd.status();
    } else {
        warn("there is no bash: the components are started one by one");
        let mut cmd = Command::new(format!("{}/agy-bridge", bin));
        cmd.arg("start");
        for (k, v) in phone_env(&root, &state, &prefix) {
            cmd.env(k, v);
        }
        let _ = cmd.status();
    }

    // 7. the verification
    std::thread::sleep(Duration::from_secs(10));
    say("the verification of the phone:");
    match http_get("127.0.0.1", 8787, "/health", Duration::from_secs(10)) {
        Some(body) if body.contains("agy-bridged") => {
            let line = body
                .lines()
                .find(|l| l.contains("agy-bridged"))
                .unwrap_or("")
                .trim()
                .to_string();
            say(&format!("  the health answers: {}", line));
        }
        _ => warn("  the health does not answer yet (the bridge may still be starting)"),
    }
    let url_file = PathBuf::from(&state).join("tunnel_url");
    let url = fs::read_to_string(&url_file).unwrap_or_default().trim().to_string();
    if !url.is_empty() {
        say(&format!("  the tunnel: {}", url));
        let curl = format!("{}/curl", bin);
        if Path::new(&curl).exists() {
            let mut cmd = Command::new(&curl);
            cmd.args(["-fsS", "-m", "15", &format!("{}/health", url)])
                .stdout(Stdio::null())
                .stderr(Stdio::null());
            let alive = cmd.status().map(|s| s.success()).unwrap_or(false);
            if alive {
                say("  the public URL answers: the phone is reachable from the outside");
            } else {
                warn("  the public URL does not answer yet (the connector may be starting)");
            }
        }
    } else {
        warn("  there is no tunnel URL yet (the bridge retries every 15 s)");
    }
    let beacon = PathBuf::from(&state).join("beacon.json");
    match fs::read_to_string(&beacon) {
        Ok(text) => {
            let flat: String = text.split_whitespace().collect::<Vec<_>>().join(" ");
            say(&format!("  the beacon: {}", &flat[..flat.len().min(170)]));
        }
        Err(_) => warn("  the beacon was not written"),
    }
    let watchdog = PathBuf::from(&bin).join("thorium-cdp-watchdog");
    if file_contains(&watchdog, "no client in the last") {
        say("  the watchdog is the LAZY one (it heals only for a client)");
    } else {
        warn("  the watchdog is not the lazy one: the branch is wrong?");
    }
    let proxy = PathBuf::from(&bin).join("thorium-cdp-bridge");
    if file_contains(&proxy, "PROBE_UA") {
        say("  the proxy does not wake the browser for a health probe");
    } else {
        warn("  the proxy is not the lazy one: the branch is wrong?");
    }
    for name in ["thorium-devtools-mcp", "thorium-superpowers-mcp"] {
        if Path::new(&bin).join(name).exists() {
            say(&format!("  {} is installed", name));
        } else {
            warn(&format!("  {} is missing (the MCP route cannot start)", name));
        }
    }
    if Path::new("/proc")
        .join(
            Path::new(&bin)
                .parent()
                .map(|p| p.to_path_buf())
                .unwrap_or_default(),
        )
        .exists()
    {
        // the browser of Thorium: it must be DOWN when nobody uses it
        let browser = fs::read_to_string("/proc/net/unix")
            .map(|s| s.contains("chrome_devtools_remote"))
            .unwrap_or(false);
        if browser {
            say("  the browser of Thorium is up: it stops when nobody uses it");
        } else {
            say("  the browser of Thorium is down: it starts with the first client");
        }
    }

    // 8. the card
    let card = PathBuf::from(&state).join("00_MBCONNPROMPT.md");
    let card_public = PathBuf::from("/sdcard/Download/00_MBCONNPROMPT.md");
    if card.exists() {
        let _ = fs::copy(&card, &card_public);
        say(&format!("  the card is in {} and in {}", card.display(), card_public.display()));
    } else {
        warn("  the card was not written by the bridge");
    }

    say("DONE. The phone heals its own tunnel from now on.");
    0
}

/// The stamp of the moment (for the backups).
fn stamp() -> String {
    let now = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_secs())
        .unwrap_or(0);
    format!("{}", now)
}
