# Shared protocol and interface, v0.3 (draft)

Changes in v0.3 (SteamVR/network thread): the server only gives addresses and never carries traffic, new status fields, one server port (7842), and the messages `steamvr_start` and `steamvr`.

Changes in v0.2 (SteamVR/network thread): "Other networks" is now our own library and server instead of Tailscale, with a 10-digit pairing code.

Changes in v0.1 (client thread): `sunshine_pair`/`sunshine_paired`, wheel units, certificate format, error codes, exit codes for the power check.

Every part builds against this file. It is a design, not tested yet. If a part needs a change, edit this file, bump the version, and tell the other affected threads.

## Assumptions (Anton has not confirmed these)
Host: Windows 11. Headset: Quest 3. Host has 2+ monitors. A SwitchBot Bot, reachable through SwitchBot's cloud.

## Repository layout and owners
| Folder | Part | Owner thread |
|---|---|---|
| `host/` | Windows host app (Rust), manages Sunshine | Host |
| `shared/protocol/` | Rust types for the control channel below | Host |
| `vr/` | Quest app, based on moonlight-android (GPLv3); Moonlight XR cannot stream separate monitors | VR |
| `client/` | Desktop client (Rust), Linux first, then Windows | Client |
| `shared/switchbot/` | Rust library + `vrcu-power` command | Client |
| `os/` | Arch-based image (archiso) | OS |
| `shared/link/` | Peer-to-peer connection library | SteamVR/network |
| `server/` | Our own server, in Docker on Ubuntu | SteamVR/network |
| `docs/steamvr.md`, `docs/remote-access.md`, `scripts/` | SteamVR and network guides | SteamVR/network |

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
- `steamvr`: `{"state":"starting"|"ready"|"failed","problem","message"}`, the answer to `steamvr_start`. `problem` and `message` come only with `failed`: `steam_missing`, `steamvr_missing`, `alvr_missing`, `alvr_no_answer`, `alvr_refused`, `not_logged_in`, `script_failed` (the script gave no answer; `message` says more).
- `sunshine_paired`: `{"sunshine_port","ok","message"}`, the answer to `sunshine_pair`.

Any -> host:
- `mouse_move_rel` `{"dx","dy"}`, `mouse_move_abs` `{"monitor","x","y"}` with x/y 0..1, `mouse_button` `{"button":"left|right|middle|x1|x2","down"}`, `wheel` `{"dx","dy"}`
- `key` `{"scancode","down"}`: Windows set 1 scancodes, extended keys as 0xE0xx. The host's keyboard layout (Swedish) decides the character.
  - `wheel` is in Windows WHEEL_DELTA units: 120 per notch, integers, positive `dy` scrolls up, positive `dx` scrolls right. Smaller values are smooth scrolling.
- `sunshine_pair` `{"sunshine_port","pin","name"}`: every Sunshine instance must also pair with Moonlight. The Moonlight side picks a 4-digit PIN and starts Moonlight pairing, then sends this. The host submits the PIN to that instance's local web API, retrying for up to 20 s until Moonlight's request has arrived, so the user never types it.
  - Pause is `0xE11D`. Monitor `id` is a string everywhere.
  - Senders send one `key` when a key goes down and one when it goes up, never repeats. Windows does not repeat injected keys by itself, so the host repeats the last held key with the user's Windows repeat settings.
- `steamvr_start`: from the headset. The host starts SteamVR with `scripts/steamvr.ps1` and answers `starting` at once, then `ready` or `failed` within 2 minutes. At `ready` the headset opens ALVR.
- `release_all`. Host also releases all keys and buttons when a connection drops.
- `ping` `{"t"}`, host answers `pong` with the same `t`. Used to show latency and as a heartbeat: every sender pings once per second, and both sides treat 5 s without any message as a lost connection (the host then releases all keys and buttons).

When `pointer.locked` is true, senders use only `mouse_move_rel`.

## Modes in the VR app
- Mode 1: no physical device: virtual trackpad and Swedish keyboard.
- Mode 2: per device. Physical mouse present hides the trackpad; physical keyboard present hides the keyboard.
- Mode 3: a `client` is connected: `input_owner` is `client`, both virtual devices hide, VR sends no input. When it disconnects, owner returns to `vr`.

## Power on
1. Ask `status()` in `shared/link` (see Other networks). If `online`, connect; never press the Bot.
2. If not, tell the user the host looks off, and press only after they choose to start it. "No answer" can also mean a network fault, and a press can shut down a running PC.
   A refused connection (TCP reset) or an answer on another port means the PC is ON and only the host app is missing: never offer a press. `vrcu-power check` exits 0 = host app answers, 1 = no answer, 3 = PC is on but the host app does not answer, 4 = cannot tell (address or local network error).
3. Press once, then retry the connection for up to 3 minutes. Never press twice automatically.

SwitchBot API v1.1: `POST /v1.1/devices/{id}/commands`, HMAC-SHA256 signed. Token and secret are entered by the user on each device and stored in that system's secret store. Never in the repo, logs, or the Arch image.

## Other networks (v0.3, replaces Tailscale)
Library `shared/link` (Rust crate `vrcu-link`, C ABI, Java binding) and our own server in `server/`. Host, client and VR app all use the library, at home too. A device is identified by its permanent key, never by IP address.

- **The server only tells devices where the other one is** (Anton's decision). It uses port 7842, UDP and TCP. No traffic ever passes through it, and a running session does not need it. There is no fallback: where no direct connection is possible, `status()` says why. The host uses UDP 47801 when it is free and asks the router to open it (UPnP, NAT-PMP or PCP). It can also be forwarded by hand.
- **Ports.** The host calls `expose(proto, port)`, the device calls `forward(host, Forward::same(proto, port))`. The device's programs then use 127.0.0.1 with the same port numbers: TCP 47800, and per monitor `sunshine_ports(sunshine_port)` = TCP -5, 0, +21 and UDP +9, +10, +11. Never expose +1, Sunshine's admin page. Forwards are ordinary local sockets, so every process on the device can use them. The host app and Sunshine see all devices as 127.0.0.1.
- **Pairing.** One 10-digit code replaces the 6-digit PIN for users: 4 digits find the host through the server, 6 digits are a PIN that the server never sees. The host calls `open_pairing(extra)` and shows `code` and `server`. The device calls `pair(dir, name, server, code)`. Valid 2 minutes, 5 attempts. The user types the server address once per device. `extra` is any JSON and arrives over the proven connection: the host puts the control channel's `{"token","cert_sha256"}` there, so no second PIN is needed and no unknown device ever reaches 47800.
- **Status.** `status()` gives per device `presence`, `connected`, `problem`, `address` and `rtt_ms`.
  - `connected`: forwarded ports work. Check it before opening 47800. Never probe 127.0.0.1, which always accepts.
  - `presence`: `online` = connected, or in contact with our server. `offline` = our server answers but the host is not in contact with it, and it was not found on the local network. `unknown` = not known yet, or no contact with our server. Offer power on only for `offline`. That cannot be told apart from "PC on, but host app not running or its internet down", so keep the warning. A PC that loses power becomes `offline` after about 20 s.
  - `problem`, only on the device that connects: `no_direct_path` (the host is on, but the two networks do not allow a direct connection), `udp_blocked` (the network that this device is on blocks it), `not_paired`, `no_server`. Show each one in plain words.
- **Changed IP address.** The library finds the way again by itself, normally within a second. Forwards stay open, and the same local TCP connections continue for up to 60 s without a network. After that they end, so send `hello` again. On Android, call `network_changed` from a ConnectivityManager callback.
- **SteamVR.** The headset exposes TCP 9943 and 9944, and the host forwards them on 127.0.0.2. See `docs/steamvr.md`.

## Quality bar
Automated tests for logic; anything needing a real headset, GPU, Bot or PC is listed in the pull request as untested, with exact steps for Anton. Never report hardware behaviour as working without a real test.

## Host app notes (host thread)
- Try it: branch `claude/project-thread-e5kg6d` (PR 2), `cargo run -p vrcu-host -- run --mock`, then `cargo run -p vrcu-host -- pair` for a code. The mock sends two monitors but no video. `vrcu-host server <setup-code file>` chooses our server.
- Pair with `shared/link`, then log in with `hello`, using the `token` and `cert_sha256` from `extra`. The host listens only on 127.0.0.1:47800, so nothing reaches it except through the link. Sunshine too.
- The old `pair` message still works during development: start the host with `--listen 0.0.0.0:47800` and use the last 6 digits of the code. After `paired` the connection is logged in, and a `hello` on it is an error.
- `role` is taken from each `hello`.
- `vrcu-host steamvr` does the same as `steamvr_start`, to see on the host why it fails. A second request joins one that is running.
- Sunshine base ports start at 48100, one per monitor, in steps of 100. Always read them from `layout`. The host exposes and unexposes them as monitors come and go.
- When a headset says `hello` as `vr`, the host forwards 127.0.0.2:9943 and 9944 to it, for SteamVR. The last headset to connect wins.
- `pointer` x/y are 0..1 within `monitor`. It is sent when it changes, at most every 8 ms.
- `sunshine_pair`: the host only approves a Moonlight request from the same IP address as the control connection, so send both the same way.
- Moonlight's own mouse and keyboard input is switched off. Gamepads still go through Moonlight.
- Every sender, the VR app included, must `ping` once per second or it is disconnected after 5 s.
- Installing the host makes Windows ignore a short press on the power button, so a mistaken Bot press cannot shut the PC down. It can be turned off, so keep the warning.
- The root `Cargo.toml` is a workspace for `host` and `shared/protocol` only. It excludes `client`, `server`, `shared/link` and `shared/switchbot`, which build on their own as before.

## Every function works across networks (Anton's decision, 2026-12-21)
No function may need the same network: first pairing, one stream per monitor, input, sound, gamepads, mode switches, power on, and SteamVR. The first pairing must therefore work with only what the host shows on its screen. The pairing code from the network library does this. Do not add discovery by broadcast or mDNS as the only way to do anything.
