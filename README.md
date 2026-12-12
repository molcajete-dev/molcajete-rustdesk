# molcajete-rustdesk

External protocol plugin (`apiVersion: 1`) that adds [RustDesk](https://rustdesk.com/) remote desktop streaming, interactive click/2FA approval, and file transfer support to [molcajete](https://github.com/molcajete-dev/molcajete).

Because RustDesk's protocol and host components are licensed under `AGPL-3.0-or-later`, `molcajete-rustdesk` runs as an out-of-process HTTP + WebSocket plugin without linking or bundling AGPL code into `molcajete`.

## Architecture

```text
Browser (molcajete React UI)
  ├── /api/*                      ──▶ molcajete-gateway (auth, RBAC, AES-256-GCM secrets, audit, history)
  └── <iframe sandbox src="/plugins/rustdesk/{token}/client/index.html?session=...">
        ├── Assets, WS & /files/* ──▶ molcajete-gateway (/plugins/rustdesk/* proxy)
        │                                └──▶ molcajete-rustdesk (:4834)
        │                                       ├── Direct IP (:21118)
        │                                       └── Peer ID ──▶ hbbs (:21116) / hbbr (:21117)
```

- **Zero-reencode passthrough**: Decrypts RustDesk's NaCl stream (`X25519` + `XSalsa20-Poly1305`, `kx_version` 0 and 1 with Ed25519 verification) and forwards encoded VP9 / H.264 / H.265 / VP8 / AV1 video frames and Opus audio straight to browser WebCodecs (`VideoDecoder` + `AudioDecoder`).
- **Both network modes**:
  - **Direct IP (`:21118`)**: Connects directly over TCP to hosts on internal networks.
  - **Peer ID (`hbbs` / `hbbr`)**: Resolves 9-digit RustDesk Peer IDs through `hbbs` (`PunchHoleRequest` / `RequestRelay`) with direct hole-punch attempt and automatic `hbbr` relay fallback.
- **Unattended & Interactive Helpdesk Approval**:
  - **Unattended permanent password**: Stored AES-256-GCM encrypted in `molcajete-gateway` and hashed per challenge without exposing it to the browser.
  - **Trusted-device 2FA enrollment (`setupActions`)**: Run **Enroll trusted device (2FA)** in the connection form once with Password + 2FA code to save `trusted-device-token`, `client-hwid`, and `client-id` encrypted in `molcajete-gateway`, allowing subsequent sessions without 2FA prompts.
  - **Click-to-accept & runtime prompts**: Supports passwordless click approval (`ApproveMode::Click` / `ApproveMode::Both`, `180 s` window with `10 s` `TestDelay` keepalives), plus in-session password and 2FA code prompts inside the sandboxed iframe.
- **Server-side policy enforcement**: Enforces gateway `readOnly`, `disableCopy`, `disablePaste`, `audio`, and `file-transfer` (`both` / `download` / `upload` / `none`) restrictions across WebSocket frames and `/files/*` endpoints.

## Gateway Configuration

Configure the plugin in `molcajete-gateway` (see [External Protocol Plugins](https://github.com/molcajete-dev/molcajete/blob/main/docs/plugins.md)):

```toml
[[plugins]]
id = "rustdesk"
url = "http://127.0.0.1:4834"
shared_secret_file = "/etc/molcajete/rustdesk.key"
timeout_secs = 15
```

Or via CLI / environment variables:

```sh
MOLCAJETE_PLUGINS=rustdesk=http://127.0.0.1:4834
MOLCAJETE_PLUGIN_RUSTDESK_SHARED_SECRET_FILE=/etc/molcajete/rustdesk.key
```

## Prebuilt Releases

Prebuilt multi-arch container images (`linux/amd64`, `linux/arm64`) and native archives (`linux/x86_64`, `linux/aarch64`, `macos/aarch64`, `windows/x86_64`) are published on [GitHub Releases](https://github.com/molcajete-dev/molcajete-rustdesk/releases).

### Docker

```sh
openssl rand -hex 32 | sudo tee /etc/molcajete/rustdesk.key >/dev/null
docker run -d --name molcajete-rustdesk -p 4834:4834 \
  -e MOLCAJETE_RUSTDESK_SHARED_SECRET_FILE=/etc/molcajete/rustdesk.key \
  -v /etc/molcajete/rustdesk.key:/etc/molcajete/rustdesk.key:ro \
  ghcr.io/molcajete-dev/molcajete-rustdesk:0.3.0
```

### Homebrew (macOS / Linux)

```sh
brew install molcajete-dev/tap/molcajete-rustdesk
brew services start molcajete-rustdesk
```

### Scoop (Windows)

```powershell
scoop bucket add molcajete https://github.com/molcajete-dev/scoop-bucket
scoop install molcajete-rustdesk
run-rustdesk.ps1
```

### GitHub Releases Archives (Linux systemd / Windows)

Download the archive for your platform from [Releases](https://github.com/molcajete-dev/molcajete-rustdesk/releases), verify against `SHA256SUMS.txt`, and install using the bundled [systemd unit](deploy/systemd/molcajete-rustdesk.service) or [Windows helper script](deploy/windows/run-rustdesk.ps1).

## Running from Source

```sh
# 1. Build embedded web player
(cd web && bun install && bun run build)

# 2. Run plugin server
cargo run -- \
  --listen 0.0.0.0:4834 \
  --shared-secret-file /etc/molcajete/rustdesk.key
```

### Options

| Flag / Env | Default | Description |
| --- | --- | --- |
| `--config` / `MOLCAJETE_RUSTDESK_CONFIG` | `rustdesk.toml` | Optional TOML config file path |
| `--listen` / `MOLCAJETE_RUSTDESK_LISTEN` | `0.0.0.0:4834` | HTTP/WebSocket bind address |
| `--shared-secret` / `MOLCAJETE_RUSTDESK_SHARED_SECRET` | required (or file) | Bearer token required on `/manifest.json` and `/internal/*` |
| `--shared-secret-file` / `MOLCAJETE_RUSTDESK_SHARED_SECRET_FILE` | required (or secret) | Path to file containing the shared bearer token |
| `--default-rendezvous-server` / `MOLCAJETE_RUSTDESK_DEFAULT_RENDEZVOUS_SERVER` | none | Default `hbbs` server (`host[:port]`) when omitted on connections |
| `--default-relay-server` / `MOLCAJETE_RUSTDESK_DEFAULT_RELAY_SERVER` | none | Default `hbbr` server (`host[:port]`) when omitted on connections |
| `--default-server-public-key` / `MOLCAJETE_RUSTDESK_DEFAULT_SERVER_PUBLIC_KEY` | none | Default Base64 Ed25519 `id_ed25519.pub` key |
| `--log-level` / `MOLCAJETE_RUSTDESK_LOG_LEVEL` | `info` | `tracing` env filter |
| `--log-format` / `MOLCAJETE_RUSTDESK_LOG_FORMAT` | `text` | `text` or `json` |
| `--telemetry-listen` / `MOLCAJETE_RUSTDESK_TELEMETRY_LISTEN` | none | Optional `/metrics`, `/healthz`, `/debug/pprof/*` listener |

## Development Checks

```sh
(cd web && bun install && bun run typecheck && bun run build)
cargo fmt --all --check
cargo clippy --all-targets -- -D warnings
cargo test
```

## Local Testing with Containerized `hbbs` / `hbbr` and RustDesk 1.5.5 Host

```sh
docker compose -f docker/compose.yml up -d
```

Starts OSS `hbbr`, `hbbs`, a headless Xvfb RustDesk 1.5.5 test host (`docker/rustdesk-test`, exposed on `127.0.0.1:21128`), and `molcajete-rustdesk` (`127.0.0.1:4834`).

## License

Licensed under the GNU Affero General Public License v3.0 or later ([LICENSE](LICENSE)).
The embedded web player bundles the Inter font (SIL Open Font License 1.1).
