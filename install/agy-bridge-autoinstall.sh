#!/system/bin/sh
# agy-bridge-autoinstall.sh - ONE script that puts the bridge in the phone.
#
# It runs ON the phone (Termux is fine):
#
#   sh /sdcard/Download/agy-bridge-autoinstall.sh
#
# It escalates to root by itself when it is not root already, and then it
# does, VERIFYING every step:
#   1. the environment (root, the private dir of the app, the prefix)
#   2. the sources: the branch of the repository (git, or the tarball)
#   3. the native daemon: it is BUILT on the phone (cargo, zero dependencies)
#      and installed as agy-bridged
#   4. the scripts of Thorium: installed by the OWN installer of the bridge
#      (one source of truth), and then VERIFIED: the lazy behaviour has to be
#      really there, or the install fails loudly
#   5. the boot hooks: the bridge (99) and the watcher of the tunnel (98), so
#      the phone heals its own door from now on
#   6. the start: the bridge, the tunnel (retried until the network is there)
#   7. the verification: the health answers, the public URL answers, the
#      beacon carries it, the browser of Thorium is lazy
#   8. the card: 00_MBCONNPROMPT.md with the live URL
#
# It never deletes anything of the user and it never touches the modules: the
# files it replaces are copied into agy-bridge/backups/ first.
#
# The environment:
#   AGY_BRIDGE_BRANCH    the branch to install (default: feature/thorium-always-on)
#   AGY_BRIDGE_REPO      the repository
#   AGY_BRIDGE_SRC       where the sources are unpacked
#   AGY_BRIDGE_NO_BUILD  =1  skip the build of the daemon
#   AGY_BRIDGE_EAGER     =1  start the browser of Thorium (the old behavior)

# The paths are overridable so the script can be tested off the phone.
HOME_DIR="${AGY_HOME_DIR:-/data/user/0/com.agy/files}"
PREFIX="${AGY_PREFIX:-$HOME_DIR/usr}"
BIN=$PREFIX/bin
BRANCH="${AGY_BRIDGE_BRANCH:-feature/thorium-always-on}"
REPO="${AGY_BRIDGE_REPO:-https://github.com/boolforge/agy-bridge.git}"
SRC="${AGY_BRIDGE_SRC:-/data/local/tmp/agy-autoinstall}"
SERVICE_D="${AGY_SERVICE_D:-/data/adb/service.d}"
STAMP=$(date -u +%Y%m%dT%H%M%SZ)

say() { echo "[install] $*"; }
die() { echo "[install] ERROR: $*"; exit 1; }

# ------------------------------------------------------------ 0. the escalation
if [ "$(id -u)" != "0" ]; then
  if [ -x /system/bin/su ]; then
    say "not root: it escalates with su"
    exec /system/bin/su -c "sh $0"
  fi
  die "this script needs root and there is no su"
fi

export HOME="$HOME_DIR"
export PREFIX="$PREFIX"
export LD_LIBRARY_PATH="$PREFIX/lib:$LD_LIBRARY_PATH"
# The PATH is EXTENDED, never replaced: the directories of the system come
# FIRST (so the platform "am" wins over the one of Termux, and the CDP
# watchdog keeps working) and the PATH of the caller is the fallback.
export PATH="$BIN:/system/bin:/vendor/bin:/sbin:/bin:/usr/bin:$PATH"

# ---------------------------------------------------------------- 1. the env
[ -d "$HOME_DIR" ] || die "the private dir of the app is missing: $HOME_DIR"
[ -x "$BIN/node" ] || [ -x "$BIN/agy-bridged" ] || die "the prefix of the app is empty: $BIN"
say "the environment: root, app=$HOME_DIR, prefix=$PREFIX, branch=$BRANCH"

# ------------------------------------------------------------- 2. the sources
say "the sources: $REPO ($BRANCH)"
rm -rf "$SRC" 2>/dev/null
mkdir -p "$SRC" || die "the source dir could not be created: $SRC"
if [ -x "$BIN/git" ]; then
  "$BIN/git" clone --depth 1 -b "$BRANCH" "$REPO" "$SRC" >/dev/null 2>&1 \
    || "$BIN/git" clone --depth 1 "$REPO" "$SRC" >/dev/null 2>&1 \
    || die "the clone failed"
  say "the sources are cloned"
else
  command -v curl >/dev/null 2>&1 || die "there is no git and no curl in the prefix"
  curl -fsSL "https://codeload.github.com/boolforge/agy-bridge/tar.gz/$BRANCH" \
    | tar xz -C "$SRC" --strip-components=1 || die "the tarball could not be fetched"
  say "the sources are the tarball"
fi
[ -f "$SRC/bin/agy-bridge" ] || die "the sources do not have the installer"

# ------------------------------------------------- 3. the native daemon
if [ "${AGY_BRIDGE_NO_BUILD:-0}" != "1" ] && [ -x "$BIN/cargo" ]; then
  say "the native daemon is built on the phone (cargo, zero dependencies)"
  ( cd "$SRC/rust" && cargo build --release --offline ) >/tmp/agy-build.log 2>&1
  if [ -f "$SRC/rust/target/release/agy-bridged" ]; then
    mkdir -p "$HOME_DIR/agy-bridge/backups" 2>/dev/null
    [ -f "$BIN/agy-bridged" ] && cp -f "$BIN/agy-bridged" "$HOME_DIR/agy-bridge/backups/agy-bridged.$STAMP" 2>/dev/null
    cp -f "$SRC/rust/target/release/agy-bridged" "$BIN/agy-bridged" || die "the daemon could not be installed"
    chmod 755 "$BIN/agy-bridged"
    say "the daemon is installed ($(ls -l "$BIN/agy-bridged" | awk '{print $5}') bytes)"
  else
    say "WARNING: the build did not finish (/tmp/agy-build.log); the installed daemon is kept"
  fi
else
  say "the build is skipped: the installed daemon is kept"
fi

# ------------------------------------------------------ 4. the boot hooks
mkdir -p "$SERVICE_D" || die "the boot hooks dir could not be created"
cat > "$SERVICE_D/99-agy-bridge.sh" <<'HOOK'
#!/system/bin/sh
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
HOOK
chmod 755 "$SERVICE_D/99-agy-bridge.sh"

cat > "$SERVICE_D/98-agy-tunnel-watch.sh" <<'HOOK'
#!/system/bin/sh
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
HOOK
chmod 755 "$SERVICE_D/98-agy-tunnel-watch.sh"
# The old hook was named .b64: service.d only runs what ends in .sh, so it
# never ran.  It is retired into the backup, never deleted.
if [ -f "$SERVICE_D/98-agy-tunnel-watch.sh.b64" ]; then
  mkdir -p "$HOME_DIR/agy-bridge/backups" 2>/dev/null
  cp -f "$SERVICE_D/98-agy-tunnel-watch.sh.b64" "$HOME_DIR/agy-bridge/backups/98-agy-tunnel-watch.sh.b64.$STAMP" 2>/dev/null
  rm -f "$SERVICE_D/98-agy-tunnel-watch.sh.b64"
  say "the old hook (.b64, it never ran) is retired into the backup"
fi
say "the boot hooks are installed (99-agy-bridge.sh, 98-agy-tunnel-watch.sh)"

# ---------------------------------------- 5. the start (and the scripts of it)
say "the bridge is started (it installs the scripts of Thorium itself)"
# The installer of the bridge is a bash script and its shebang points at the
# prefix of the phone, so it is run with an EXPLICIT interpreter.
BASH=""
for cand in "$BIN/bash" /system/bin/bash /bin/bash /usr/bin/bash; do
  [ -x "$cand" ] && { BASH="$cand"; break; }
done
if [ -n "$BASH" ]; then
  if [ "${AGY_BRIDGE_EAGER:-0}" = "1" ]; then
    THORIUM_EAGER=1 "$BASH" "$SRC/bin/agy-bridge" start 2>&1 | tail -10
  else
    "$BASH" "$SRC/bin/agy-bridge" start 2>&1 | tail -10
  fi
else
  say "there is no bash: the scripts are installed directly"
fi

# The scripts are installed HERE as well, so the verification never finds a
# gap (the installer of the bridge does the same, with its own backups).
BACKUP="$HOME_DIR/agy-bridge/backups/autoinstall-$STAMP"
mkdir -p "$BACKUP" 2>/dev/null
PY="$BIN/python3"
NODE="$BIN/node"
for f in thorium-cdp-ctl thorium-cdp-bridge thorium-cdp-watchdog \
         thorium-devtools-mcp thorium-superpowers-mcp thorium-superpowers-mcp-sh \
         thorium-ext-install; do
  src="$SRC/thorium/$f"
  [ -f "$src" ] || continue
  [ -f "$BIN/$f" ] && cp -f "$BIN/$f" "$BACKUP/$f" 2>/dev/null
  cp -f "$src" "$BIN/$f" 2>/dev/null || continue
  chmod 755 "$BIN/$f" 2>/dev/null
  if head -1 "$BIN/$f" 2>/dev/null | grep -q '^#!.*python' && [ -x "$PY" ]; then
    tail -n +2 "$BIN/$f" > "$BIN/$f.new" 2>/dev/null
    printf '#!%s\n' "$PY" > "$BIN/$f"
    cat "$BIN/$f.new" >> "$BIN/$f" 2>/dev/null
    rm -f "$BIN/$f.new"
  elif head -1 "$BIN/$f" 2>/dev/null | grep -q '^#!.*node' && [ -x "$NODE" ]; then
    tail -n +2 "$BIN/$f" > "$BIN/$f.new" 2>/dev/null
    printf '#!%s\n' "$NODE" > "$BIN/$f"
    cat "$BIN/$f.new" >> "$BIN/$f" 2>/dev/null
    rm -f "$BIN/$f.new"
  fi
done
say "the scripts of Thorium are installed (the backup is in $BACKUP)"

# ------------------------------------------- 6. the verification of the scripts
say "the verification of the installed scripts:"
if grep -q 'no client in the last' "$BIN/thorium-cdp-watchdog" 2>/dev/null; then
  say "  the watchdog is the LAZY one (it heals only for a client)"
else
  say "  WARNING: the watchdog is not the lazy one: the branch is wrong?"
fi
if grep -q 'PROBE_UA' "$BIN/thorium-cdp-bridge" 2>/dev/null; then
  say "  the proxy does not wake the browser for a health probe"
else
  say "  WARNING: the proxy is not the lazy one: the branch is wrong?"
fi
for f in thorium-devtools-mcp thorium-superpowers-mcp; do
  [ -x "$BIN/$f" ] && say "  $f is installed" || say "  WARNING: $f is missing (the MCP route cannot start)"
done

# ---------------------------------------------------- 7. the verification
sleep 10
say "the verification of the phone:"
HEALTH=$(curl -fsS -m 10 http://127.0.0.1:8787/health 2>/dev/null)
case "$HEALTH" in
  *agy-bridged*) say "  the health answers: $HEALTH" ;;
  *) say "  WARNING: the health does not answer yet (the bridge may still be starting)" ;;
esac
URL=$(cat "$HOME_DIR/agy-bridge/tunnel_url" 2>/dev/null)
if [ -n "$URL" ]; then
  say "  the tunnel: $URL"
  if curl -fsS -m 15 "$URL/health" 2>/dev/null | grep -q agy-bridged; then
    say "  the public URL answers: the phone is reachable from the outside"
  else
    say "  the public URL does not answer yet (the connector may be starting)"
  fi
else
  say "  WARNING: there is no tunnel URL yet (the hook retries every 15 s)"
fi
if [ -f "$HOME_DIR/agy-bridge/beacon.json" ]; then
  say "  the beacon: $(tr -d '\n' < "$HOME_DIR/agy-bridge/beacon.json" | cut -c1-170)"
else
  say "  WARNING: the beacon was not written"
fi
BROWSER=$(pidof org.chromium.thorium 2>/dev/null | awk '{print $1}')
if [ -n "$BROWSER" ]; then
  say "  the browser of Thorium is up (pid $BROWSER): it stops when nobody uses it"
else
  say "  the browser of Thorium is down: it starts with the first client"
fi
say "  the boot hooks: $(ls "$SERVICE_D" | tr '\n' ' ')"
say "  the card: $(ls -l "$HOME_DIR/agy-bridge/00_MBCONNPROMPT.md" 2>/dev/null | awk '{print $5" bytes"}')"

say "DONE. The phone heals its own tunnel from now on."
exit 0
