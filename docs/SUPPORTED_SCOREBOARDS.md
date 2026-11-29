# SLAP Supported & Integratable Scoreboard Controllers

Authorship notice: Claude was NOT used anywhere in version 3.0, 3.1, 3.2, or 3.3.

This tracker catalogs scoreboard systems SLAP can already decode natively, built-in beta decoders derived from documented specifications, and additional serial scoreboard consoles that can be integrated with **>= 70% decoding accuracy** using standard USB-to-RS232 / USB-to-RS485 adapters.

All entries below also prepopulate the **Scoreboard Controller** dropdown inside **Live Ops** and **Protocol Lab** in SLAP (served from [config/scoreboard_catalog.json](../config/scoreboard_catalog.json) via `GET /api/scoreboards`).

## Support Status Legend

| Status | Meaning | Hardware Ready Today? |
| --- | --- | --- |
| `VERIFIED` | Tested against real arena `.bin`/`.log` captures in CI with 0 invalid packets | Yes (Production) |
| `BETA DECODER` | Built-in Rust protocol decoder implemented from public engineering specs (`>= 85%` estimated accuracy), awaiting one live rink sample to lock optional fields | Yes (Select in SLAP) |
| `PROTOCOL READY` | Shares MP-70 wire format or passes clean ASCII/JSON feeds over standard UART | Yes |
| `CAPTURE NEEDED` | Documented UART framing/baud (`>= 70%` expected decode accuracy); needs a 30 to 60s rink `.bin` capture to map exact byte offsets | Upload Capture |
| `BRIDGE REQUIRED` | Non-UART physical layer (coax PWM or proprietary UDP); requires a bridge/translator box before standard RS-232 ingest | Hardware Adapter |

## Full Scoreboard Compatibility Tracker (`>= 70%` Decode Accuracy)

| Brand | Controller / Model | Status | Est. Decode Accuracy | SLAP Mode | Serial / Physical Interface | Decoded Fields | Source / Spec Notes |
| --- | --- | --- | --- | --- | --- | --- | --- |
| **Fair-Play** | MP-70 / ProLine (57-Byte, Ver. 3.08e+) | `VERIFIED` | `100%` | `mp70_hockey_57` | `9600 8N1`, DB-9 RS-232 + Null-Modem | Clock, Tenths, Shot Clock, Period, Score, SOG, Penalties (# + Time), Horn | Verified on 9,227 live rink frames ([PROTOCOL_NOTES.md](PROTOCOL_NOTES.md)) |
| **Fair-Play** | MP-70 / ProLine (55-Byte, Ver. 3.08d PDF) | `VERIFIED` | `100%` | `mp70_hockey_55` | `9600 8N1`, DB-9 RS-232 + Null-Modem | Clock, Tenths, Shot Clock, Period, Score, SOG, Penalties (# + Time) | Verified on Ver. 3.08d manual + Feb capture |
| **Fair-Play** | MP-70 / MP-69D Legacy (>=80-Byte) | `VERIFIED` | `95%` | `mp70_legacy_80` | `9600 8N1`, DB-9 RS-232 | Clock, Period, Score, SOG, Penalties | Extended legacy packet support + built-in sim |
| **Sportzcast** | ScoreLink / ScoreBOT Hardware Bridge | `PROTOCOL READY` | `95%` | `ascii` | `9600 8N1` Serial or Local JSON/XML | Clock, Period, Score, SOG, Penalties | Multi-brand hardware translator bridge |
| **Fair-Play** | MP-80 / MP-75 / MP-73 / MP-50 | `PROTOCOL READY` | `92%` | `auto` | `9600 8N1`, DB-9 or 1/4" Jack | Clock, Tenths, Period, Score, SOG, Penalties | Enable MP-70 Serial Stream mode in console setup |
| **Stramatel** | Master / Multisport Console (54B Hockey) | `BETA DECODER` | `90%` | `stramatel_hockey_54` | `19200 8N1`, DIN 5-Pin / RS-485 | Clock, Home/Away Score, Period, Active Penalty Mask, Horn | `0xF8 ... 0x0D` 54-byte frame (`muffix/stramatel-tv-display`) |
| **Daktronics** | All Sport 5000 / 5010 / 5500 (Codes 4101/4102/4401/4402) | `BETA DECODER` | `88%` | `daktronics_rtd` | `19200 8N1`, DB-9 / DB-25 J6 / 1/4" J1 | Clock, Period, Home/Guest Score, SOG (4402), Flags | Enhanced RTD ED-12483 (`SOH/STX/EOT`) |
| **Daktronics** | All Sport CG / All Sport 3000 (TV Feed `DD1826242`) | `BETA DECODER` | `85%` | `daktronics_rtd` | `9600 8N1`, CONTROL DB-9 Port | Clock, Period, Home/Guest Score | `DD1826242` TV Feed RTD stream |
| **OES** | ISC9000 / ISC8550 / ISC855 (Standard Protocol) | `CAPTURE NEEDED` | `82%` | `ascii` | `9600 8N1`, Game Port 2 DB-9 (Null-Modem) | Clock, Period, Score, Penalties | Switch OES setup menu from Pro -> Standard Protocol |
| **Swiss Timing** | Quantum / Arena Timing (OSM6) | `CAPTURE NEEDED` | `82%` | `auto` | `19200 8N1`, RJ45 RS-422 | Clock, Period, Scores | OSM6 protocol (`Panel2Net` / `alandavis/scoreboard`) |
| **Bodet** | Scorepad / BT-Series / Mobatime | `CAPTURE NEEDED` | `80%` | `auto` | `19200 8N1` (or `9600`), DB-9 / RJ45 | Clock, Period, Home/Away Score | `Panel2Net` Mobatime / Bodet serial layout |
| **Colorado Time** | System 6 Timing Console | `CAPTURE NEEDED` | `78%` | `auto` | `9600 8N1`, 1/4" SCBD 1/2 Jack | Clock, Shot Clock, Period, Scores | `FlantasticDan/scorebox-consoles` reference |
| **Nevco** | MPC-7 / MPCW-7 via Nevco VSBI Bridge | `CAPTURE NEEDED` | `78%` | `ascii` | `9600 8N1`, VSBI RS-232 / XML | Clock, Period, Home/Guest Score | Requires Nevco VSBI box on coax line |
| **All American** | 9000 / 3000 Series Consoles | `CAPTURE NEEDED` | `74%` | `ascii` | `9600 8N1`, DB-9 I/O (9000) / 1/4" (3000) | Clock, Period, Home/Away Score | Standard UART digit updates |
| **Electro-Mech** | LX / MP Series Consoles | `CAPTURE NEEDED` | `74%` | `ascii` | `9600` (or `4800`) `8N1`, 1/4" D1/D2 Jack | Clock, Period, Home/Away Score | Uses 1/4" TRS wiring similar to Daktronics J1 |
| **Eversan** | 9600 / 9700 Wireless & Cabled Consoles | `CAPTURE NEEDED` | `72%` | `ascii` | `9600` (or `4800`) `8N1`, DIN2 GX20 2-Pin | Clock, Home/Away Score | Fixed header + fixed-slot digits |
| **White Way** | White Way / Spectrum Serial Consoles | `CAPTURE NEEDED` | `71%` | `ascii` | `9600` (or `4800`) `8N1`, RS-232 / RS-485 | Clock, Period, Scores | Fixed scoreboard frame stream |
| **Favero / Nautronic** | Favero RJ45 & Nautronic Multi-Sport | `CAPTURE NEEDED` | `70%` | `auto` | `19200 8N1`, RJ45 / Mini-XLR 4-Pin | Clock, Home/Away Score, Period | Async serial telemetry |

## Non-UART / Hardware Bridge Systems

| Brand & Model | Status | Physical Signal | Why Direct RS-232 Fails & How to Integrate |
| --- | --- | --- | --- |
| **Nevco MPC-5 / MPC-7 / MPCW-7 (Direct BNC Coax)** | `BRIDGE REQUIRED` | BNC RG-58 Coax (~260 kHz PWM) | Native coax is pulse-width modulated, not UART bytes. Use a **Nevco VSBI** translator OR a microcontroller decoder (`xyk2/nevco-mpc5-signal-decoder`) bridging PWM to USB serial (`85%` decode accuracy behind the bridge). |
| **OES ISC9000 (Pro Protocol Mode)** | `BRIDGE REQUIRED` | Proprietary Binary / UDP | Switch the OES controller menu to **Standard Protocol** on Game Port 2 (`9600 8N1`) so clean text/packet frames come out over RS-232. |
| **Legacy / Locked Scoreboards** | Fallback | Camera OCR | Point an auxiliary camera at the physical board or use manual Phone Remote (`http://<LAN-IP>:8080/remote`) + live possession tracking in SLAP. |

## How to Promote Any Controller to `VERIFIED`

1. Launch SLAP and select your controller preset in **Live Ops -> Scoreboard Controller & Serial Mode** (sets recommended baudrate and beta parser automatically).
2. Switch to **Protocol Lab -> Request Support & Submit Other Scoreboard Captures**, click **Start Raw .bin Capture** for 30 to 60 seconds while changing clock, score, shots, period, and penalties, then click **Stop Recording**.
3. Click **Analyze & Submit Capture** inside SLAP or submit directly via the [Scoreboard Capture Form](https://github.com/sworrl/SLAP/issues/new?template=scoreboard-capture.yml) on GitHub.
