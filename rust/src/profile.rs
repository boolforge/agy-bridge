//! The system profile of the phone: what ANY app can see that betrays the root.
//!
//! The bridge observes; it cannot fix the identity of the device.  The bank
//! app does not ask the bridge anything: it reads the properties, the name of
//! the kernel, the paths of the su binaries and the mount table, and it asks
//! the attestation of the hardware.  So this profile measures EXACTLY that,
//! from the system, as root:
//!
//!   agy-bridged profile
//!
//! It writes a JSON report and prints the verdict: which of those signals a
//! banking app can read TODAY on this phone.

use std::collections::BTreeMap;
use std::fs;
use std::path::Path;

const PROPERTY_FILES: [&str; 6] = [
    "/system/build.prop",
    "/vendor/build.prop",
    "/product/build.prop",
    "/system_ext/etc/build.prop",
    "/odm/etc/build.prop",
    "/data/property/persistent_properties",
];

/// The properties that a banking app reads to decide that the phone is rooted.
const INTERESTING: [&str; 18] = [
    "ro.build.tags",
    "ro.build.type",
    "ro.build.fingerprint",
    "ro.build.description",
    "ro.build.characteristics",
    "ro.build.version.release",
    "ro.build.version.security_patch",
    "ro.debuggable",
    "ro.secure",
    "ro.boot.flash.locked",
    "ro.boot.verifiedbootstate",
    "ro.boot.vbmem.device",
    "ro.boot.bootloader",
    "ro.boot.hardware",
    "ro.product.device",
    "ro.kernel.qemu",
    "ro.zygisk",
    "ro.kernel.ksu",
];

/// The paths of the su binaries that every root check looks for.
const SU_PATHS: [&str; 12] = [
    "/system/bin/su",
    "/system/xbin/su",
    "/system/sbin/su",
    "/sbin/su",
    "/su/bin/su",
    "/su/su",
    "/system/sd/xbin/su",
    "/system/app/Superuser.apk",
    "/data/adb/ksu/bin/su",
    "/data/adb/magisk/su",
    "/debug_ramdisk/su",
    "/system/bin/.ext/.su",
];

fn read(path: &str) -> Option<String> {
    fs::read_to_string(path).ok()
}

fn json_escape(s: &str) -> String {
    let mut out = String::with_capacity(s.len() + 2);
    for c in s.chars() {
        match c {
            '"' => out.push_str("\""),
            '\\' => out.push_str("\\\\"),
            '\n' => out.push_str("\\n"),
            '\r' => out.push_str("\\r"),
            '\t' => out.push_str("\\t"),
            c if (c as u32) < 0x20 => out.push_str(&format!("\\u{:04x}", c as u32)),
            c => out.push(c),
        }
    }
    out
}

/// The properties of the phone: the real ones (the persistent ones win).
fn properties() -> BTreeMap<String, String> {
    let mut map: BTreeMap<String, String> = BTreeMap::new();
    for file in PROPERTY_FILES.iter() {
        if let Some(text) = read(file) {
            for line in text.lines() {
                let line = line.trim();
                if line.is_empty() || line.starts_with('#') {
                    continue;
                }
                if let Some(rest) = line.strip_prefix("persist.") {
                    if let Some((k, v)) = rest.split_once('=') {
                        map.insert(format!("persist.{}", k.trim()), v.trim().to_string());
                    }
                    continue;
                }
                if let Some((k, v)) = line.split_once('=') {
                    let k = k.trim();
                    // the LAST file wins for the same property (the order of the
                    // list is the order of the precedence)
                    if map.contains_key(k) {
                        map.remove(k);
                    }
                    map.insert(k.to_string(), v.trim().to_string());
                }
            }
        }
    }
    map
}

/// The processes of the phone with their RSS and their swap.
fn processes(top: usize) -> Vec<(u32, String, u64, u64, i64)> {
    let mut rows: Vec<(u32, String, u64, u64, i64)> = Vec::new();
    if let Ok(dir) = fs::read_dir("/proc") {
        for entry in dir.flatten() {
            let name = entry.file_name().to_string_lossy().to_string();
            let pid: u32 = match name.parse() {
                Ok(p) => p,
                Err(_) => continue,
            };
            let status = match read(&format!("/proc/{}/status", pid)) {
                Some(s) => s,
                None => continue,
            };
            let mut rss = 0u64;
            let mut swap = 0u64;
            let mut oom = 0i64;
            for line in status.lines() {
                if let Some(v) = line.strip_prefix("VmRSS:") {
                    rss = v.split_whitespace().next().and_then(|x| x.parse().ok()).unwrap_or(0);
                } else if let Some(v) = line.strip_prefix("VmSwap:") {
                    swap = v.split_whitespace().next().and_then(|x| x.parse().ok()).unwrap_or(0);
                } else if let Some(v) = line.strip_prefix("oom_score_adj:") {
                    oom = v.trim().parse().unwrap_or(0);
                }
            }
            if rss == 0 && swap == 0 {
                continue;
            }
            let mut cmd = read(&format!("/proc/{}/cmdline", pid)).unwrap_or_default();
            cmd = cmd.replace('\0', " ");
            if cmd.len() > 110 {
                cmd.truncate(110);
            }
            if cmd.is_empty() {
                cmd = format!("[{}]", name);
            }
            rows.push((pid, cmd, rss, swap, oom));
        }
    }
    rows.sort_by(|a, b| b.2.cmp(&a.2));
    rows.truncate(top);
    rows
}

/// The ANR traces of the phone: the count and the subject of the newest ones.
fn anr_traces(limit: usize) -> (usize, Vec<String>) {
    let mut names: Vec<(u64, String)> = Vec::new();
    if let Ok(dir) = fs::read_dir("/data/anr") {
        for entry in dir.flatten() {
            let name = entry.file_name().to_string_lossy().to_string();
            let modified = entry
                .metadata()
                .and_then(|m| m.modified())
                .ok()
                .and_then(|t| t.duration_since(std::time::UNIX_EPOCH).ok())
                .map(|d| d.as_secs())
                .unwrap_or(0);
            names.push((modified, name));
        }
    }
    let total = names.len();
    names.sort_by(|a, b| b.0.cmp(&a.0));
    let mut subjects = Vec::new();
    for (_, name) in names.into_iter().take(limit) {
        let text = read(&format!("/data/anr/{}", name)).unwrap_or_default();
        let subject = text
            .lines()
            .find(|l| l.starts_with("Subject:"))
            .map(|l| l.trim().trim_start_matches("Subject:").trim().to_string())
            .unwrap_or_else(|| "(no subject)".to_string());
        let stamp = text
            .lines()
            .find(|l| l.starts_with("-----"))
            .unwrap_or("")
            .trim()
            .to_string();
        subjects.push(format!("{} :: {}", subject, stamp));
    }
    (total, subjects)
}

fn json_list(items: &[String]) -> String {
    let inner: Vec<String> = items.iter().map(|i| format!("\"{}\"", json_escape(i))).collect();
    format!("[{}]", inner.join(","))
}

pub fn run(args: &[String]) -> i32 {
    let out: String = args
        .iter()
        .find(|a| a.starts_with("--out="))
        .map(|a| a[6..].to_string())
        .unwrap_or_else(|| "/data/local/tmp/agy-profile.json".to_string());
    let quiet = args.iter().any(|a| a == "--quiet");

    let props = properties();
    let mut interesting: Vec<(String, String)> = Vec::new();
    for key in INTERESTING.iter() {
        let value = props.get(*key).cloned().unwrap_or_else(|| "(absent)".to_string());
        interesting.push((key.to_string(), value));
    }

    let mut sus: Vec<String> = Vec::new();
    for p in SU_PATHS.iter() {
        if Path::new(p).exists() {
            let meta = fs::metadata(p).ok();
            let size = meta.map(|m| m.len()).unwrap_or(0);
            sus.push(format!("{} ({} bytes)", p, size));
        }
    }

    let mounts = read("/proc/mounts").unwrap_or_default();
    let telling: Vec<String> = mounts
        .lines()
        .filter(|l| {
            let l = l.to_ascii_lowercase();
            l.contains("magisk")
                || l.contains("ksu")
                || l.contains("tmpfs /sbin")
                || l.contains("/data/adb")
        })
        .map(|l| l.to_string())
        .collect();

    let kernel = read("/proc/version").unwrap_or_default().trim().to_string();
    let osrelease = read("/proc/sys/kernel/osrelease").unwrap_or_default().trim().to_string();
    let meminfo = read("/proc/meminfo").unwrap_or_default();
    let mem: Vec<String> = meminfo
        .lines()
        .filter(|l| {
            l.starts_with("MemTotal")
                || l.starts_with("MemFree")
                || l.starts_with("MemAvailable")
                || l.starts_with("SwapTotal")
                || l.starts_with("SwapFree")
                || l.starts_with("Cached")
        })
        .map(|l| l.to_string())
        .collect();
    let load = read("/proc/loadavg").unwrap_or_default().trim().to_string();
    let selinux_enforce = read("/sys/fs/selinux/enforce").unwrap_or_default().trim().to_string();
    let (anr_total, anr_subjects) = anr_traces(6);
    let procs = processes(20);

    // ---- the verdict: what a banking app can read today
    let mut findings: Vec<String> = Vec::new();
    if let Some(tags) = props.get("ro.build.tags") {
        if tags.contains("test-keys") {
            findings.push(format!(
                "ro.build.tags={} : a custom kernel always signs with test-keys",
                tags
            ));
        }
    }
    if let Some(locked) = props.get("ro.boot.flash.locked") {
        if locked == "0" {
            findings.push(
                "ro.boot.flash.locked=0 : the bootloader is unlocked and EVERY app reads it"
                    .to_string(),
            );
        }
    }
    if let Some(state) = props.get("ro.boot.verifiedbootstate") {
        if state != "green" {
            findings.push(format!("ro.boot.verifiedbootstate={} : not green", state));
        }
    }
    if let Some(dbg) = props.get("ro.debuggable") {
        if dbg == "1" {
            findings.push("ro.debuggable=1 : the adb shell is enabled for everybody".to_string());
        }
    }
    if !osrelease.is_empty()
        && (osrelease.to_ascii_lowercase().contains("ksu")
            || osrelease.to_ascii_lowercase().contains("magisk")
            || osrelease.to_ascii_lowercase().contains("chiclet")
            || osrelease.to_ascii_lowercase().contains("voidkernel"))
    {
        findings.push(format!(
            "the name of the kernel says the root: {} (every app reads it)",
            osrelease
        ));
    }
    if !sus.is_empty() {
        findings.push(format!("the su binaries are there: {}", sus.join(", ")));
    }
    if !telling.is_empty() {
        findings.push(format!(
            "the mount table shows {} entries of root",
            telling.len()
        ));
    }
    if !selinux_enforce.is_empty() && selinux_enforce != "1" {
        findings.push(format!("SELinux is not enforcing ({} )", selinux_enforce));
    }

    let mut report = String::new();
    report.push_str("{\n");
    report.push_str(&format!("  \"measured_at\": \"{}\",\n", now_iso()));
    report.push_str(&format!("  \"kernel\": \"{}\",\n", json_escape(&kernel)));
    report.push_str(&format!("  \"osrelease\": \"{}\",\n", json_escape(&osrelease)));
    report.push_str(&format!("  \"loadavg\": \"{}\",\n", json_escape(&load)));
    report.push_str(&format!("  \"selinux_enforce\": \"{}\",\n", json_escape(&selinux_enforce)));
    report.push_str("  \"properties\": {\n");
    let mut parts: Vec<String> = Vec::new();
    for (k, v) in interesting.iter() {
        parts.push(format!("    \"{}\": \"{}\"", k, json_escape(v)));
    }
    report.push_str(&parts.join(",\n"));
    report.push_str("\n  },\n");
    report.push_str(&format!("  \"su_paths\": {},\n", json_list(&sus)));
    report.push_str(&format!("  \"mounts\": {},\n", json_list(&telling)));
    report.push_str(&format!("  \"memory\": {},\n", json_list(&mem)));
    report.push_str(&format!("  \"anr_total\": {},\n", anr_total));
    report.push_str(&format!("  \"anr\": {},\n", json_list(&anr_subjects)));
    report.push_str("  \"processes\": [\n");
    let procs_json: Vec<String> = procs
        .iter()
        .map(|(pid, cmd, rss, swap, oom)| {
            format!(
                "    {{\"pid\": {}, \"cmd\": \"{}\", \"rss_kb\": {}, \"swap_kb\": {}, \"oom_score_adj\": {}}}",
                pid,
                json_escape(cmd),
                rss,
                swap,
                oom
            )
        })
        .collect();
    report.push_str(&procs_json.join(",\n"));
    report.push_str("\n  ],\n");
    report.push_str(&format!("  \"findings\": {}\n", json_list(&findings)));
    report.push_str("}\n");

    let written = fs::write(&out, &report).is_ok();
    if !quiet {
        println!("[profile] the kernel: {}", osrelease);
        println!("[profile] the load: {}", load);
        for (k, v) in interesting.iter() {
            println!("[profile]   {} = {}", k, v);
        }
        println!("[profile] the su binaries: {}", if sus.is_empty() { "none".to_string() } else { sus.join(", ") });
        println!("[profile] the ANR traces: {}", anr_total);
        println!("[profile] the verdict: {} signal(s) that a banking app can read", findings.len());
        for f in findings.iter() {
            println!("[profile]   - {}", f);
        }
        println!(
            "[profile] the report: {} ({})",
            out,
            if written { "written" } else { "COULD NOT BE WRITTEN" }
        );
    }
    if written {
        0
    } else {
        1
    }
}

/// The moment, in ISO-8601 (no crate needed: the epoch and the clock).
fn now_iso() -> String {
    let secs = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_secs())
        .unwrap_or(0);
    // days since the epoch -> the civil date (the algorithm of Howard Hinnant)
    let days = secs / 86400;
    let rem = secs % 86400;
    let (h, mi, s) = (rem / 3600, (rem % 3600) / 60, rem % 60);
    // the offset moves the epoch to the first of March, so the leap day is
    // the last day of the year (the algorithm of Howard Hinnant)
    let z = days as i64 + 719_468;
    let era = (if z >= 0 { z } else { z - 146096 }) / 146097;
    let doe = (z - era * 146097) as u64;
    let yoe = (doe - doe / 1460 + doe / 36524 - doe / 146096) / 365;
    let y = yoe as i64 + era * 400;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let d = doy - (153 * mp + 2) / 5 + 1;
    let m = if mp < 10 { mp + 3 } else { mp - 9 };
    let y = if m <= 2 { y + 1 } else { y };
    format!(
        "{:04}-{:02}-{:02}T{:02}:{:02}:{:02}Z",
        y, m, d, h, mi, s
    )
}
