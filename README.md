# agy-bridge v5.3

Ultra-lightweight (~438 KB binary, **~0.76 MB PSS / 0.73 MB private RAM**, zero external dependencies) native ARM64 Rust remote-control, MCP Gateway, and Thorium Browser bridge for rooted Android.

Designed to survive Android's `libprocessgroup`, App Freezer, Phantom Process Killer, Doze, CGNAT, and IP changes.

## Key Features
- **Native Rust Daemon (`rust/src/main.rs` → `agy-bridged` v5.3)**:
  - Zero external crates (`std` only), LTO + `opt-level="z"` + `--gc-sections` + `strip`.
  - Runs in Android **root cgroup (`0::/`)** with direct `oom_score_adj = -1000` (immune to `lmkd` and app-cgroup kills).
  - Hybrid zero-blocking concurrency: on-demand `64 KB`-stack threads capped at `8` concurrent (`ACTIVE_CONNS`), keeping idle memory at **1 thread (~0.76 MB PSS)**.
  - Hardened `JsonParser` (`MAX_JSON_DEPTH = 64`), `MAX_HEADER_BYTES = 16 KB`, `MAX_BODY_BYTES = 512 KB`, `TCP_NODELAY`, and 15s socket timeouts.
  - Verified against **10,000 adversarial fuzz cases** + **32-thread nuclear chaos torture** (0 crashes, 0 deadlocks).
- **19 Native Android & Forensic MCP Tools (`POST /mcp/device`)**:
  - Core: `shell_exec` (user / Magisk `as_root: true` / Shizuku `as_shizuku: true`), `read_file`, `write_file`, `list_dir`, `device_stats`.
  - Rustified ClosePaw & Shelly: `ui_tree`, `mobile_action` (`tap`/`swipe`/`type_text`/`keyevent`), `open_app`, `screen_capture`, `device_doctor`, `memory_note`.
  - System & Forensics: `packages`, `notify`, `net_info`, `process_ctl`, `logcat_tail`, `settings_ctl`, `intent_send`, `clipboard`.
- **Unified Thorium Suite (`thorium/`)**:
  - `/mcp/thorium-devtools` & `/mcp/thorium-superpowers` (lazy-spawned, auto-reaped after 10 min idle).
  - `/cdp/*` authenticated HTTP + WebSocket proxy to Thorium CDP (`127.0.0.1:9222`) with auto-heal.
  - All 7 Thorium CLI/CDP/MCP/Extension scripts unified under `thorium/`.
- **Triple-Layer NAT & IP-Change Resilience (`bin/agy-bridge`)**:
  1. **Tailscale MagicDNS (`*.ts.net`)** auto-detected via PTR lookup to `100.100.100.100`.
  2. **Cloudflare Quick Tunnel (`cloudflared`)** running in root cgroup `0::/`.
  3. **DuckDNS + Private GitHub Gist Beacon** + auto-generated `/storage/emulated/0/Download/00_MBCONNPROMPT.md` + Magisk `/data/adb/service.d/99-agy-bridge.sh` boot hook.

## Documentation
- See [`EVOLUTION_AND_FORENSICS.md`](EVOLUTION_AND_FORENSICS.md) for the full version-by-version evolution, root-cause forensics, fixed bugs, and chaos/fuzz benchmark results.

## Build & Install
```bash
RUSTFLAGS="-C target-cpu=generic -C link-arg=-Wl,--gc-sections" \
  cargo build --release --manifest-path rust/Cargo.toml
cp rust/target/release/agy-bridged $PREFIX/bin/agy-bridged
cp bin/agy-bridge $PREFIX/bin/agy-bridge
cp thorium/* $PREFIX/bin/
chmod 755 $PREFIX/bin/agy-bridged $PREFIX/bin/agy-bridge $PREFIX/bin/thorium-*
agy-bridge start
```
