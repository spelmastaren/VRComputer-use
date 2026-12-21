# Shared protocol and interface, v0.1 (draft)

Changes in v0.1 (client thread): `sunshine_pair`/`sunshine_paired`, wheel units, certificate format, error codes, exit codes for the power check.

Every part builds against this file. It is a design, not tested yet. If a part needs a change, edit this file, bump the version, and tell the other affected threads.

## Assumptions (Anton has not confirmed these)
Host: Windows 11. Headset: Quest 3. Host has 2+ monitors. A SwitchBot Bot, reachable through SwitchBot's cloud.

## Repository layout and owners
| Folder | Part | Owner thread |
|---|---|---|
| `host/` | Windows host app (Rust), manages Sunshine | Host |
| `shared/protocol/` | Rust types for the control channel below | Host |
| `vr/` | Quest app, based on Moonlight XR (GPLv3) | VR |
| `client/` | Desktop client (Rust), Linux first, then Windows | Client |
| `shared/switchbot/` | Rust library + `vrcu-power` command | Client |
| `os/` | Arch-based image (archiso) | OS |
| `remote/` | SteamVR and other-network access | SteamVR/network |

Change only your own folders. One branch and one pull request per part. The whole repo is GPLv3.

## Video
- Sunshine captures and encodes; Moonlight-protocol clients decode. We do not write our own codec path.
- First approach to test: one Sunshine instance per monitor, each with its own base port and `output_name`. Host app starts, configures and stops them. This is a known community workaround, NOT confirmed for our setup. Host thread proves or rejects it first and records the result here.
- Audio comes from the primary monitor's instance only.

## Control channel
WebSocket over TLS, TCP port 47800, JSON messages, each with a `type`. Self-signed host certificate, pinned at pairing.

Pairing: host shows a 6-digit PIN, valid 2 minutes, max 5 attempts. Client sends `{"type":"pair","pin","name","role"}`, host answers `{"type":"paired","token","cert_sha256"}`. Later connections start with `{"type":"hello","token","role","version":0}`. `role` is `vr` or `client`. `cert_sha256` is lowercase hex of SHA-256 over the DER certificate, and the client refuses the pairing if it differs from the certificate it saw. `version` stays 0 for v0.x. Unauthenticated connections get nothing but `error`.

Host -> all:
- `layout`: `{"monitors":[{"id","name","x","y","width","height","refresh_hz","scale","primary","sunshine_port"}]}`. x/y are Windows virtual-desktop pixels, may be negative. Sent after hello and on every change.
- `pointer`: `{"locked":bool,"monitor","x","y"}`. `locked` is true when a game hides or confines the cursor.
- `input_owner`: `{"role":"vr"|"client"}`.
- `error`: `{"code","message"}`. Codes: `auth_failed` (unknown token), `bad_pin`, `pin_expired`, `too_many_attempts`, `bad_message`, `version`.
- `sunshine_paired`: `{"sunshine_port","ok","message"}`, the answer to `sunshine_pair`.

Any -> host:
- `mouse_move_rel` `{"dx","dy"}`, `mouse_move_abs` `{"monitor","x","y"}` with x/y 0..1, `mouse_button` `{"button":"left|right|middle|x1|x2","down"}`, `wheel` `{"dx","dy"}`
- `key` `{"scancode","down"}`: Windows set 1 scancodes, extended keys as 0xE0xx. The host's keyboard layout (Swedish) decides the character.
  - `wheel` is in Windows WHEEL_DELTA units: 120 per notch, integers, positive `dy` scrolls up, positive `dx` scrolls right. Smaller values are smooth scrolling.
- `sunshine_pair` `{"sunshine_port","pin","name"}`: every Sunshine instance must also pair with Moonlight. The Moonlight side picks a 4-digit PIN and starts Moonlight pairing, then sends this. The host submits the PIN to that instance's local web API, retrying for up to 20 s until Moonlight's request has arrived, so the user never types it.
  - Pause is `0xE11D`. Monitor `id` is a string everywhere.
  - Senders send one `key` when a key goes down and one when it goes up, never repeats. Windows does not repeat injected keys by itself, so the host repeats the last held key with the user's Windows repeat settings.
- `release_all`. Host also releases all keys and buttons when a connection drops.
- `ping` `{"t"}`, host answers `pong` with the same `t`. Used to show latency and as a heartbeat: every sender pings once per second, and both sides treat 5 s without any message as a lost connection (the host then releases all keys and buttons).

When `pointer.locked` is true, senders use only `mouse_move_rel`.

## Modes in the VR app
- Mode 1: no physical device: virtual trackpad and Swedish keyboard.
- Mode 2: per device. Physical mouse present hides the trackpad; physical keyboard present hides the keyboard.
- Mode 3: a `client` is connected: `input_owner` is `client`, both virtual devices hide, VR sends no input. When it disconnects, owner returns to `vr`.

## Power on
1. Try TCP 47800 for 3 s. If it answers, connect; never press the Bot.
2. If not, tell the user the host looks off, and press only after they choose to start it. "No answer" can also mean a network fault, and a press can shut down a running PC.
   A refused connection (TCP reset) or an answer on another port means the PC is ON and only the host app is missing: never offer a press. `vrcu-power check` exits 0 = host app answers, 1 = no answer, 3 = PC is on but the host app does not answer, 4 = cannot tell (address or local network error).
3. Press once, then retry the connection for up to 3 minutes. Never press twice automatically.

SwitchBot API v1.1: `POST /v1.1/devices/{id}/commands`, HMAC-SHA256 signed. Token and secret are entered by the user on each device and stored in that system's secret store. Never in the repo, logs, or the Arch image.

## Other networks
Tailscale (or another WireGuard VPN) on host and clients. Do not open ports to the internet.

## Quality bar
Automated tests for logic; anything needing a real headset, GPU, Bot or PC is listed in the pull request as untested, with exact steps for Anton. Never report hardware behaviour as working without a real test.
