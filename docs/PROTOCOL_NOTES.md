# Fair-Play MP-70 Serial Protocol Reference

## Overview

The Trans-Lux Fair-Play MP-70/50 Series scoreboard controller outputs live game data over two separate physical interfaces:

1. **Proprietary Scoreboard Wire (1/4-inch jacks)**: differential signaling, pulse-width modulated, 4-bit BCD nibbles used to drive the physical LED digits on the scoreboard.
2. **RS-232 Serial Port (DB-9 male connector)**: continuous, unprompted STX/ETX-framed ASCII packets. This is the interface SLAP reads.

Cross-checking two real rink captures (Feb 16, 2026 and Sept 3, 2026) against Trans-Lux Fair-Play's official document (`MP70-DB9_protocol.pdf`, cover dated *Ver. 3.08e*, inner tables labeled *Version 3.08d*) explains every byte difference across units.

## Serial Settings

| Parameter | Value | Notes |
|-----------|-------|-------|
| Baud rate | 9600 (standard) | Some older configs use 19200 |
| Data bits | 8 | |
| Parity | None | |
| Stop bits | 1 | |
| Flow control | None | Board transmits continuously; no polling needed |
| Output mode | ProLine (`VIDEO CHAR? = NO`) | Use `YES` only for plain-text VCG mode |

## Framing

Every ProLine frame is wrapped in STX and ETX:

```
0x02 (STX) <payload> 0x03 (ETX)
```

The first payload byte (`packet[1]`) is the frame type tag. In Hockey mode, two frame types are transmitted continuously (roughly 20 to 25 frames/sec combined, alternating `H` and `C` frames):

| Tag | Meaning | Total Frame Size |
|-----|---------|------------------|
| `C` (0x43) | Game Clock | 11 bytes (9-byte payload) |
| `H` (0x48) | Hockey State | 55 bytes (3.08d spec / Feb unit) or 57 bytes (3.08e+ ProLine / Sept unit) |

Other sports documented in `MP70-DB9_protocol.pdf`:

| Tag | Sport | Total Bytes |
|-----|-------|-------------|
| `A` / `T` | Baseball (`A`=16B main, `TH`/`TV`=40B team) | 16 / 40 |
| `B` / `S` | Basketball (`BH`/`BV`=29B score, `SH`/`SV`=29B stats) | 29 |
| `F` | Football | 35 |
| `L` | Lacrosse | 74 |
| `R` | Soccer | 41 |
| `V` / `Y` | Volleyball (`VH`/`VV`=21B, `YH`/`YV`=40B stats) | 21 / 40 |
| `W` / `G` | Wrestling (`W`=35B match, `G`=12B special clock) | 35 / 12 |

---

## Game Clock Frame (`C`, 11 bytes)

Identical across the official PDF (Table 9), the Feb 16, 2026 rink capture, and the Sept 3, 2026 rink capture:

```
Byte   Len  Field
-----  ---  ---------------------------------------------------------
[0]     1   STX (0x02)
[1]     1   'C' (0x43)
[2:4]   2   Minutes (right-justified, space-padded on left when < 10)
[4:6]   2   Seconds (00-59)
[6]     1   Tenths of a second (' ' when >= 1 min or unused, '0'-'9' under 1 min)
[7]     1   Period ('1'-'5', 'O', etc.)
[8:10]  2   Shot Clock / Field Timer (unused in hockey; observed '60' on Feb unit, '10' on Sept unit)
[10]    1   ETX (0x03)
```

Examples:
- `C1000 110`: 10:00, no tenths, Period 1, shot clock `10`
- `C 959 110`: 9:59, no tenths, Period 1, shot clock `10`
- `C  453210`: 0:45.3, Period 2, shot clock `10`
- `C 756 260`: 7:56, no tenths, Period 2, shot clock `60`

Note: Hockey `H` frames do NOT carry the period. Period always comes from `C` frame byte `[7]`.

---

## Hockey Frame (`H`): 55-byte vs 57-byte Firmware Variants

Both variants share the exact same mirrored two-half layout (Home first, Visitor second) and identical field meanings. The only difference is 1 extra byte at the end of each side's half in the 57-byte ProLine firmware.

### Why earlier notes looked different

In `MP70-DB9_protocol.pdf` (Table 10), each penalty time is documented as:
- 2-byte Minutes (right-justified, space-padded when < 10, e.g. `' 1'`)
- 2-byte Seconds (`'00'`-`'59'`)

When a penalty is `1:00`, the wire bytes are `' 100'`. The leading space at the minutes tens digit looked like a separator byte before a 3-digit `MSS` field when testing penalties under 10 minutes, but for 10-minute misconducts (`'1000'`) both minute digits are used.

### Side-by-Side Byte Offsets (from STX = byte 0)

| Field | Width | 55-byte Home | 55-byte Visitor | 57-byte Home | 57-byte Visitor | Notes |
|-------|-------|--------------|-----------------|--------------|-----------------|-------|
| Team Name | 10 | `[2:12]` | `[28:38]` | `[2:12]` | `[29:39]` | Blank if not programmed on console |
| Score | 2 | `[12:14]` | `[38:40]` | `[12:14]` | `[39:41]` | Right-justified (`' 0'`..`'99'`) |
| Shots on Goal | 2 | `[14:16]` | `[40:42]` | `[14:16]` | `[41:43]` | Blank if operator does not enter SOG |
| Pen 1 Player # | 2 | `[16:18]` | `[42:44]` | `[16:18]` | `[43:45]` | Right-justified jersey number |
| Pen 1 Minutes | 2 | `[18:20]` | `[44:46]` | `[18:20]` | `[45:47]` | Space-padded (`' 0'`, `' 1'`, `'10'`) |
| Pen 1 Seconds | 2 | `[20:22]` | `[46:48]` | `[20:22]` | `[47:49]` | `'00'`-`'59'` |
| Pen 2 Player # | 2 | `[22:24]` | `[48:50]` | `[22:24]` | `[49:51]` | No space between Pen 1 Sec and Pen 2 # |
| Pen 2 Minutes | 2 | `[24:26]` | `[50:52]` | `[24:26]` | `[51:53]` | Space-padded |
| Pen 2 Seconds | 2 | `[26:28]` | `[52:54]` | `[26:28]` | `[53:55]` | `'00'`-`'59'` |
| Extra Flag / Byte | 1 | (none) | (none) | `[28]` | `[55]` | Observed constant `'2'` on Sept unit |
| ETX | 1 | `[54]` | `[54]` | `[56]` | `[56]` | `0x03` |

### Confirmed Behavioral Rules

- Each side has 2 independent penalty slots. When Slot 1 expires, it clears to spaces and Slot 2 stays in Slot 2 (it does NOT shift up to Slot 1).
- When both penalty slots are occupied, Pen 1 Seconds and Pen 2 Player # touch directly with no delimiter byte. Always slice by fixed byte offsets, never split on whitespace.
- Two-digit scores (tested live up to `27` and `13`) occupy both score bytes (`'27'`, `'13'`).

---

## Auto-Detection Strategy in SLAP

Because the three supported STX/ETX hockey layouts have distinct frame lengths, `MP70Parser` auto-detects the format without needing firmware key combos on the console:

1. `len == 57` with `STX`/`ETX` and tag `'H'`: `mp70_hockey_57` (3.08e+ ProLine, 27-byte mirrored halves)
2. `len == 55` with `STX`/`ETX` and tag `'H'`: `mp70_hockey_55` (3.08d PDF / Feb unit, 26-byte mirrored halves)
3. `len >= 80` with `STX`/`ETX` and tag `'H'`: `mp70_legacy_80` (legacy/wide layouts)
4. Fallback: compact layout or CR/LF ASCII scanning

An explicit `protocol_mode` override (`auto`, `mp70_hockey_57`, `mp70_hockey_55`, `mp70_legacy_80`, `ascii`) is also exposed in config, `/api/serial/protocol`, and the Web UI.

## References

- `MP70-DB9_protocol.pdf` (Trans-Lux Fair-Play MP-70 Proline Protocol, RS-232 Serial Port, Ver. 3.08e / 3.08d)
- `DEBUG_LOG_ANALYSIS_2026-02-16.md` (Feb 16, 2026 live rink capture analysis)
- `MP-70_Manual.pdf` and `MP-70_Quick_Reference.pdf`
