# SLAP v3.0 (Scoreboard Live Automation Platform)

It's been a while.. our skills have increased since the old Python/Flask build, so we went ahead and rewrote the whole thing in Rust.

SLAP pulls live RS-232 serial data out of a Fair-Play MP-70 scoreboard controller and drives HTML broadcast graphics over WebSockets, plus optional CasparCG AMCP output. Everything now builds into a single native executable (`slap.exe` on Windows) with a Liquid Glass / Frutiger Aero WebUI control room, team-colored animations, a reusable SQLite team and player library, an Archive.org historic game video overlay playtest stage, and a Windows system tray app mode.

## Live Control Room

![SLAP Live Control Room](docs/screenshots/dashboard-live.png)

The Live Ops tab gives you a preview stage of whatever overlay is on air, team-colored scoreboard telemetry synced from the MP-70 wire, scorer selection from the loaded roster, manual score/clock/penalty overrides, serial port and firmware selection, and a capture file replay deck.

## Archive.org Video Overlay Playtest

![SLAP Video Overlay Playtest](docs/screenshots/video-playtest.png)

Open the **Video Playtest** tab (or click **Playtest: 1988 Red Wings** on Live Ops) to test all broadcast overlays directly over real Archive.org hockey footage out of the box, including the 1988 Red Wings vs Blues Game 5 third period (`DET 4 - STL 3`) and the 1980 Miracle on Ice (`USA 4 - URS 3`). Selecting a preset loads team colors, crests, and real rosters, provides one-click chapter jumps to key goals and the final minute, and feeds generated 11-byte `C` and 57-byte `H` MP-70 packets through the live parser synced to video playback time.

## Reusable Team and Roster Database

Under **Teams & Database**, saved clubs live in SQLite (`saved_teams` and `saved_players`) so once you enter team names, primary/secondary colors, crests, and player numbers/names, you can drop any team into `Home` or `Away` with one click. Player names and team colors automatically flow into goal splashes, penalty box cards, power-play bars, lower thirds, and three-star graphics.

## Broadcast Graphics

### Scorebug

![SLAP Live Scorebug](docs/screenshots/scorebug-live.png)

Shows period, tenths-capable clock under a minute, team crests and colors, scores, shots on goal, and an animated power-play bar that pulls the penalized jersey numbers straight from the controller.

### Goal Celebration Splash

![SLAP Goal Celebration Splash](docs/screenshots/goal-fanfare.png)

Fires automatically when a team score ticks up (from live serial, replay, or manual control) with particle sparks, goal-light strobe, scorer banner, and optional WebAudio horn + crowd noise.

### Overlay Manager

![SLAP Overlays Tab](docs/screenshots/overlays.png)

### Protocol Lab

![SLAP Protocol Lab](docs/screenshots/protocol-lab.png)

Shows live frames-per-second as a sparkline, raw hex and ASCII off the wire, decoded frame history, `.bin` capture recording, and a byte-by-byte breakdown for both 11-byte clock frames and `H` hockey frames.

## Fair-Play MP-70 Protocol Support

Live captures from two different MP-70 units (plus the official Fair-Play Ver. 3.08d PDF) showed two slightly different `H` frame lengths over 9600 8N1 RS-232:

- **11-byte Clock (`C`) frame**: Identical across units (`STX 'C' MM SS T P SC ETX`), giving minutes, seconds, final-minute tenths, period (`1-3`, `OT`), and shot clock.
- **57-byte Hockey (`H`) frame (Ver. 3.08e+ live capture)**: 27 bytes per side (`10B` team name, `2B` score, `2B` SOG, two `6B` penalty slots as `#` + `MM` + `SS`, and `1B` extra byte per half).
- **55-byte Hockey (`H`) frame (Ver. 3.08d PDF Table 10 / older capture)**: Same field structure at 26 bytes per side without the trailing extra byte.

By default (`auto`), SLAP probes incoming frames and locks on after 3 matching `H` packets. Operators at the rink never need to run a power-on console key combo just to check what firmware a box is running. If a serial line is noisy or you want to pin one format during bench testing, you can override it anytime via the **Protocol Variant Selector** dropdown in Live Ops or with `--protocol`.

Full byte offsets and test notes live in [docs/PROTOCOL_NOTES.md](docs/PROTOCOL_NOTES.md) and [docs/MP70-DB9_protocol.pdf](docs/MP70-DB9_protocol.pdf).

## Windows App Icon, Metadata, and Tray Mode

Building on Windows embeds full PE version metadata, a multi-resolution EXE icon (`assets/slap.ico`), and a simplified lower-detail tray icon (`assets/slap_tray.ico`) trimmed down from the main artwork so it stays readable at `16x16` next to the clock. Note that `slap.exe` is NOT Authenticode/VeriSign signed, so Windows SmartScreen may ask once on first run from a download.

- By default on Windows, `slap.exe` runs with a tray icon so you can double-click to open the Control Room or right-click to toggle the scorebug, simulator, test goal fanfare, or quit cleanly.
- Pass `--tray` to hide the console window and stay strictly in the system tray.
- Pass `--no-tray` for headless servers or automated scripts.

## Quick Start

### Prerequisites

- Rust toolchain (`cargo` and `rustc`)
- On Windows GNU target, `windres.exe` on `PATH` (included with WinLibs / MinGW-w64)

### Build

```bash
cargo build --release
```

That outputs `target/release/slap.exe` on Windows or `target/release/slap` on Linux/macOS.

### Test Against Real Capture Data (No Console Required)

```bash
./target/release/slap --no-caspar --replay tests/fixtures/mp70_57byte_live.log
```

Open `http://localhost:8080` (or pick a port with `--port 9876`). From the **Capture File Replay Deck** you can also swap fixtures (`mp70_57byte_live.log`, `mp70_55byte_live.log`), upload `.log`/`.bin` files, jump straight to scoring/penalty action, pause, seek, or speed up playback (`0.5x` to `10x`).

### Run With the Built-in Simulator

```bash
./target/release/slap --no-caspar --simulate
```

### Run Live on an MP-70 Scoreboard

```bash
./target/release/slap --serial COM3 --baud 9600 --protocol auto
```

On Linux, swap `COM3` for `/dev/ttyUSB0` or `/dev/ttyS0`.

### CLI Options

| Flag | Default | Description |
| --- | --- | --- |
| `-c, --config <FILE>` | `config/default.json` | JSON config file |
| `-p, --port <PORT>` | `8080` | Web server port |
| `--host <HOST>` | `0.0.0.0` | Web server bind address |
| `--serial <PORT>` | `COM3` / `/dev/ttyUSB0` | RS-232 serial port |
| `--baud <RATE>` | `9600` | Serial baud rate |
| `--protocol <MODE>` | `auto` | `auto`, `mp70_hockey_57`, `mp70_hockey_55`, `mp70_legacy_80`, `ascii` |
| `--replay <FILE>` | none | Replay a `.log` hex dump or raw `.bin` capture on startup |
| `--replay-speed <MULT>` | `1.0` | Initial replay speed multiplier |
| `-s, --simulate` | `false` | Emit synthetic MP-70 `C` and 57-byte `H` packets on startup |
| `--no-caspar` | `false` | Skip CasparCG AMCP socket connect on startup |
| `--tray` | `false` | Hide console window and run in Windows tray app mode |
| `--no-tray` | `false` | Disable Windows tray icon (headless mode) |
| `-d, --debug` | `false` | Verbose debug logging |

## Broadcast Overlay URLs (OBS / vMix)

Point transparent Browser Sources (`1920x1080`) at any of these routes on your active SLAP port:

| Overlay | URL | Purpose |
| --- | --- | --- |
| Main Scorebug | `/scorebug` (or `/overlay`) | Persistent clock, score, SOG, PP bar |
| Goal Splash | `/overlay/goal` | Particle burst, rays, scorer banner |
| Power Play | `/overlay/powerplay` | Man-advantage card and timer |
| Penalty Box | `/overlay/penalty` | Active home and away penalty slots |
| Shots on Goal | `/overlay/shots` | Side-by-side SOG counter |
| Player Card | `/overlay/player` | Player lower third with stats |
| Goalie Card | `/overlay/goalie` | Goalie save percentage card |
| Game Intro | `/overlay/intro` | Pre-game matchup graphic |
| Period Summary | `/overlay/period` | Intermission and final summary card |
| Three Stars | `/overlay/stars` | End-of-game three stars card |
| Replay Bug | `/overlay/replay` | Top-right instant replay indicator |
| Ticker | `/overlay/ticker` | Bottom league/arena news crawl |

## Project Layout

```text
SLAP/
  Cargo.toml               Rust package manifest and dependencies
  build.rs                 Compiles Windows .rc resources (icons and version info)
  assets/                  Windows icons (slap.ico, slap_tray.ico) and .rc script
  src/
    main.rs                CLI entry point and runtime startup
    tray.rs                Native Windows system tray app handler
    config.rs              JSON config loader and team branding structs
    parser/mp70.rs         MP-70 11B C-frame + 55B/57B/legacy/ASCII parser and auto-detector
    serial/                RS-232 reader, .log/.bin capture replayer, simulator
    core/                  Game state, hockey penalty/goal rules, WebSocket broadcast bus
    db/                    SQLite persistence for games, events, and player leaders
    output/caspar.rs       CasparCG AMCP client
    web/mod.rs             Axum HTTP API, multipart uploads, WebSocket broadcaster
  web/                     HTML/CSS/JS control room, 12 overlays, Canvas & WebAudio SFX
  config/                  default.json, roster.json, teams.json
  docs/                    Protocol notes, MP-70 vendor PDF, README screenshots
  tests/                   Integration tests and real MP-70 hardware capture fixtures
```

## Running Tests

```bash
cargo test
```

[tests/mp70_integration.rs](tests/mp70_integration.rs) verifies:

- Real 57-byte live capture decoding (`tests/fixtures/mp70_57byte_live.log`, home `27` vs visitor `13`, uncompacted slot 2 penalties `#24` and `#54`, auto-detect lock).
- Verified 55-byte Ver. 3.08d PDF / Feb fixture decoding (`tests/fixtures/mp70_55byte_live.log`, score `3-5`, period `3`, shot clock `60`).
- Tenths clock formatting, nested-`STX` stream recovery, manual `ProtocolMode` overrides, `.bin` capture loading, SQLite game lifecycle CRUD, and HTTP router smoke tests.

## Troubleshooting

**No frames showing up from serial**
- Check that you're using a null-modem RS-232 adapter between the MP-70 DB9 connector and the USB-serial dongle.
- Confirm baud rate is `9600` (8N1, no flow control).
- Open **Protocol Lab** and watch **Latest Raw Hex Packet** to see if bytes are arriving and whether the frame length differs.

**Status stays on INPUT: IDLE**
- Pick a capture fixture in **Capture File Replay Deck** and click **Play** or **Jump to Action**, click **Start Sim** for fake live traffic, or select a COM/tty port and click **Connect Serial**.

**CASPAR: OFF stays gray**
- That's fine if you're using OBS Browser Sources standalone. Pass `--no-caspar` to skip AMCP startup connects.

## License

GNU General Public License v3.0. See [LICENSE](LICENSE).
