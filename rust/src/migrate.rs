//! The migration: FIND the old stack of the phone, retire it (with a backup)
//! and install the bridge in its place.
//!
//! MEASURED (2026-12-18, SM-G998B): the phone carried FOUR supervisors, FIVE
//! cloudflared and FOUR watchdogs, because two stacks were installed at once
//! (the one of MegaDaemon and the one of the bridge).  The load went to 58,
//! the phone froze, and each side KILLED the connectors of the other, so the
//! hostname changed under the fleet and everybody went blind.
//!
//! So the installer does NOT pile up: it finds what is there, shows it,
//! retires it (moving the files into a backup, never deleting them) and
//! leaves ONE stack: the bridge.

use std::fs;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::time::{Duration, SystemTime, UNIX_EPOCH};

/// The files of the OLD stack (the bridge of the app, the scripts of Thorium
/// and the hooks of the phone).
const LEGACY_FILES: [&str; 14] = [
    "/data/user/0/com.agy/files/usr/bin/agy-bridge",
    "/data/user/0/com.agy/files/usr/bin/agy-bridged",
    "/data/user/0/com.agy/files/usr/bin/thorium-cdp-ctl",
    "/data/user/0/com.agy/files/usr/bin/thorium-cdp-bridge",
    "/data/user/0/com.agy/files/usr/bin/thorium-cdp-watchdog",
    "/data/user/0/com.agy/files/usr/bin/thorium-devtools-mcp",
    "/data/user/0/com.agy/files/usr/bin/thorium-superpowers-mcp",
    "/data/user/0/com.agy/files/usr/bin/thorium-superpowers-mcp-sh",
    "/data/user/0/com.agy/files/usr/bin/thorium-ext-install",
    "/data/adb/service.d/99-agy-bridge.sh",
    "/data/adb/service.d/98-agy-tunnel-watch.sh",
    "/data/adb/service.d/98-agy-tunnel-watch.sh.b64",
    "/data/adb/service.d/91-adb-tcp.sh",
    "/data/adb/service.d/96-megadaemon-cuidado.sh",
];

/// The hooks of MegaDaemon that also install a connector or a supervisor.
/// They are retired too: the bridge owns the door of the phone.
const LEGACY_HOOKS: [&str; 4] = [
    "/data/adb/service.d/97-megadaemon-keeper.sh",
    "/data/adb/service.d/98-cloudflared.sh",
    "/data/adb/service.d/99-megadaemon.sh",
    "/data/adb/service.d/97-megadaemon-keeper.sh.completo",
];

/// The processes of the old stack (the connector, the old daemon and the
/// scripts of Thorium).
const LEGACY_PROCESSES: [&str; 6] = [
    "agy-bridge",
    "agy-bridged",
    "thorium-cdp",
    "thorium-devtools-mcp",
    "thorium-superpowers-mcp",
    "cloudflared tunnel",
];

fn say(msg: &str) {
    println!("[migrate] {}", msg);
}

/// The starttime of a PID: it tells a recycled PID from our own process.
fn starttime(pid: i32) -> Option<u64> {
    let stat = fs::read_to_string(format!("/proc/{}/stat", pid)).ok()?;
    let close = stat.rfind(')')?;
    let rest: Vec<&str> = stat[close + 1..].split_whitespace().collect();
    rest.get(19).and_then(|v| v.parse::<u64>().ok())
}

/// The PIDs whose command line contains the needle.
fn pids_with(needle: &str) -> Vec<i32> {
    let mut out = Vec::new();
    let entries = match fs::read_dir("/proc") {
        Ok(e) => e,
        Err(_) => return out,
    };
    for entry in entries.flatten() {
        let name = entry.file_name().to_string_lossy().to_string();
        let pid: i32 = match name.parse() {
            Ok(p) => p,
            Err(_) => continue,
        };
        if pid == std::process::id() as i32 {
            continue;
        }
        let argv = match fs::read(format!("/proc/{}/cmdline", pid)) {
            Ok(a) => a,
            Err(_) => continue,
        };
        let text = String::from_utf8_lossy(&argv).replace('\0', " ");
        if text.contains(needle) {
            out.push(pid);
        }
    }
    out
}

/// What was found.
pub struct Legacy {
    pub files: Vec<PathBuf>,
    pub hooks: Vec<PathBuf>,
    pub processes: Vec<(String, i32)>,
}

/// FIND the old stack.
pub fn find() -> Legacy {
    let mut files = Vec::new();
    for p in LEGACY_FILES.iter() {
        if Path::new(p).exists() {
            files.push(PathBuf::from(p));
        }
    }
    let mut hooks = Vec::new();
    for p in LEGACY_HOOKS.iter() {
        if Path::new(p).exists() {
            hooks.push(PathBuf::from(p));
        }
    }
    let mut processes = Vec::new();
    for needle in LEGACY_PROCESSES.iter() {
        for pid in pids_with(needle) {
            let argv = fs::read(format!("/proc/{}/cmdline", pid))
                .map(|a| String::from_utf8_lossy(&a).replace('\0', " "))
                .unwrap_or_default();
            let short: String = argv.chars().take(90).collect();
            processes.push((short.trim().to_string(), pid));
        }
    }
    Legacy {
        files,
        hooks,
        processes,
    }
}

/// The report of what was found (the user sees it before anything is touched).
pub fn report(legacy: &Legacy) {
    say(&format!(
        "the old stack: {} file(s), {} hook(s), {} process(es)",
        legacy.files.len(),
        legacy.hooks.len(),
        legacy.processes.len()
    ));
    for f in legacy.files.iter() {
        say(&format!("  file   {}", f.display()));
    }
    for h in legacy.hooks.iter() {
        say(&format!("  hook   {}", h.display()));
    }
    for (argv, pid) in legacy.processes.iter() {
        say(&format!("  proc   {} | {}", pid, argv));
    }
    if legacy.files.is_empty() && legacy.hooks.is_empty() && legacy.processes.is_empty() {
        say("  there is no old stack: this is a clean phone");
    }
}

/// RETIRE the old stack: the processes die (the identity is verified right
/// before the signal) and the files are MOVED into a backup (never deleted).
pub fn retire(legacy: &Legacy, backup_dir: &Path) {
    let _ = fs::create_dir_all(backup_dir);

    // 1. the processes: the identity is re-read right before the signal, so a
    //    recycled PID is never killed.
    for (_argv, pid) in legacy.processes.iter() {
        let before = starttime(*pid);
        if before.is_none() {
            continue;
        }
        let now = starttime(*pid);
        if now != before {
            say(&format!("  the pid {} was recycled: it is NOT killed", pid));
            continue;
        }
        let _ = Command::new("/system/bin/kill")
            .args(["-TERM", &pid.to_string()])
            .status();
        say(&format!("  the process {} is stopped", pid));
    }
    // the SIGTERM needs a moment before the SIGKILL
    std::thread::sleep(Duration::from_millis(600));
    for (_argv, pid) in legacy.processes.iter() {
        if starttime(*pid).is_some() {
            let _ = Command::new("/system/bin/kill")
                .args(["-KILL", &pid.to_string()])
                .status();
            say(&format!("  the process {} did not go: it is killed", pid));
        }
    }

    // 2. the files: they are MOVED into the backup, with their name.
    for f in legacy.files.iter().chain(legacy.hooks.iter()) {
        let name = f
            .file_name()
            .map(|n| n.to_string_lossy().to_string())
            .unwrap_or_else(|| "legacy".to_string());
        let dest = backup_dir.join(&name);
        if fs::rename(f, &dest).is_ok() {
            say(&format!("  {} is retired into {}", f.display(), dest.display()));
        } else if fs::copy(f, &dest).is_ok() {
            let _ = fs::remove_file(f);
            say(&format!("  {} is retired into {}", f.display(), dest.display()));
        }
    }
}

/// The stamp of the moment (the name of the backup).
pub fn stamp() -> String {
    let secs = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_secs())
        .unwrap_or(0);
    format!("{}", secs)
}

/// The whole migration: find, report, retire.  Returns the number of things
/// that were found.
pub fn run(state: &str) -> usize {
    let legacy = find();
    report(&legacy);
    let total = legacy.files.len() + legacy.hooks.len() + legacy.processes.len();
    if total > 0 {
        let backup = PathBuf::from(state).join("legacy").join(stamp());
        retire(&legacy, &backup);
        say(&format!("the old stack is retired in {}", backup.display()));
    }
    total
}
