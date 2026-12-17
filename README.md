# agy-bridge

Ultra-lightweight (~18 MB RAM, zero external npm dependencies) remote-access bridge for Android / Antigravity (`com.agy`).

Exposes **MCP servers**, **Thorium (DevTools + Superpowers + direct CDP)**, **Root/User Shell & Files**, **ADB over TCP**, and **SSH** with **triple-layer NAT/IP-change resilience**:
1. **Cloudflare Quick Tunnel (`cloudflared`)** — punches through mobile carrier CGNAT with HTTPS.
2. **DuckDNS** — automatic dynamic DNS updates (`duckdns.env`).
3. **Private GitHub Gist Beacon** — publishes the live tunnel URL & IPs so external agents can always relocate the device after an IP change or reboot.
4. **Watchdog (`agy-daemon`)** — self-heals services every 2 minutes even with screen off.

## Architecture

- `gateway.mjs` — Pure Node.js HTTP/SSE/WebSocket server (`0.0.0.0:8787`, Bearer token auth):
  - `GET /health` — Public liveness check
  - `GET /info` — Authenticated discovery
  - `POST /mcp/<server>` — MCP Streamable HTTP (JSON-RPC 2.0)
  - `GET /sse/<server>` + `POST /messages/<sessionId>` — MCP Legacy SSE
  - `ALL /cdp/*` — Authenticated HTTP + WebSocket proxy to Thorium CDP (`127.0.0.1:9222`)
  - Built-in MCP servers: `device` (`shell_exec` with optional `as_root: true`, `read_file`, `write_file`, `list_dir`), `thorium-devtools` (lazy stdio), `thorium-superpowers` (lazy stdio)
- `bin/agy-bridge` — CLI manager (`start`, `ensure`, `stop`, `restart`, `status`, `prompt`, `sync-beacon`, `token`, `add-key`)

## Quick Start

```bash
cp gateway.mjs ~/agy-bridge/gateway.mjs
cp bin/agy-bridge $PREFIX/bin/agy-bridge
chmod +x ~/agy-bridge/gateway.mjs $PREFIX/bin/agy-bridge

agy-bridge start
agy-bridge prompt
```
