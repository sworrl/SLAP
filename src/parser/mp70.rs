use chrono::Local;
use serde::{Deserialize, Serialize};
use std::collections::{HashMap, VecDeque};

pub const SOH: u8 = 0x01;
pub const STX: u8 = 0x02;
pub const ETX: u8 = 0x03;
pub const EOT: u8 = 0x04;
pub const CR: u8 = 0x0D;
pub const LF: u8 = 0x0A;
pub const STRAMATEL_START: u8 = 0xF8;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ProtocolMode {
    Auto,
    Mp70Hockey57,
    Mp70Hockey55,
    Mp70Legacy80,
    StramatelHockey54,
    DaktronicsRtd,
    Ascii,
}

impl ProtocolMode {
    pub fn as_str(&self) -> &'static str {
        match self {
            ProtocolMode::Auto => "auto",
            ProtocolMode::Mp70Hockey57 => "mp70_hockey_57",
            ProtocolMode::Mp70Hockey55 => "mp70_hockey_55",
            ProtocolMode::Mp70Legacy80 => "mp70_legacy_80",
            ProtocolMode::StramatelHockey54 => "stramatel_hockey_54",
            ProtocolMode::DaktronicsRtd => "daktronics_rtd",
            ProtocolMode::Ascii => "ascii",
        }
    }

    pub fn label(&self) -> &'static str {
        match self {
            ProtocolMode::Auto => "Auto-Detect (Recommended)",
            ProtocolMode::Mp70Hockey57 => "MP-70 Hockey 57-byte (Ver. 3.08e+ Live)",
            ProtocolMode::Mp70Hockey55 => "MP-70 Hockey 55-byte (Ver. 3.08d PDF)",
            ProtocolMode::Mp70Legacy80 => "MP-70 Standard 80-byte (Legacy / Sim)",
            ProtocolMode::StramatelHockey54 => "Stramatel Master 54-byte Hockey (Beta)",
            ProtocolMode::DaktronicsRtd => "Daktronics All Sport RTD (Beta)",
            ProtocolMode::Ascii => "ASCII / VCG Text Fallback",
        }
    }

    pub fn from_str_opt(s: &str) -> Option<Self> {
        match s.trim().to_lowercase().as_str() {
            "auto" => Some(ProtocolMode::Auto),
            "mp70_hockey_57" => Some(ProtocolMode::Mp70Hockey57),
            "mp70_hockey_55" => Some(ProtocolMode::Mp70Hockey55),
            "mp70_legacy_80" => Some(ProtocolMode::Mp70Legacy80),
            "stramatel_hockey_54" => Some(ProtocolMode::StramatelHockey54),
            "daktronics_rtd" => Some(ProtocolMode::DaktronicsRtd),
            "ascii" => Some(ProtocolMode::Ascii),
            _ => None,
        }
    }

    pub fn all_options() -> Vec<(&'static str, &'static str)> {
        vec![
            ("auto", ProtocolMode::Auto.label()),
            ("mp70_hockey_57", ProtocolMode::Mp70Hockey57.label()),
            ("mp70_hockey_55", ProtocolMode::Mp70Hockey55.label()),
            ("mp70_legacy_80", ProtocolMode::Mp70Legacy80.label()),
            ("stramatel_hockey_54", ProtocolMode::StramatelHockey54.label()),
            ("daktronics_rtd", ProtocolMode::DaktronicsRtd.label()),
            ("ascii", ProtocolMode::Ascii.label()),
        ]
    }
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct PenaltySlot {
    pub slot: u8,
    pub player: Option<String>,
    pub seconds: u32,
    pub time: String,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct FieldSpan {
    pub start: usize,
    pub end: usize,
    pub label: String,
    pub value: String,
    pub kind: String, // "framing" | "home" | "away" | "clock" | "penalty" | "extra"
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct FrameLogEntry {
    pub time: String,
    #[serde(rename = "type")]
    pub frame_type: String,
    pub length: usize,
    pub variant: Option<String>,
    pub summary: String,
    pub ascii: String,
    pub hex: String,
    pub fields: Vec<FieldSpan>,
}

#[derive(Debug, Clone, Serialize, Deserialize, Default)]
pub struct PacketStats {
    pub total_received: u64,
    pub valid_packets: u64,
    pub clock_packets: u64,
    pub score_packets: u64,
    pub invalid_packets: u64,
    pub bytes_received: u64,
    pub last_packet_type: Option<String>,
    pub last_packet_time: Option<String>,
    pub detected_format: Option<String>,
    pub detected_variant: Option<String>,
    pub protocol_mode: String,
    pub locked: bool,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct GameData {
    #[serde(rename = "home")]
    pub home_score: u32,
    #[serde(rename = "away")]
    pub away_score: u32,
    pub period: String,
    pub clock: String,
    pub home_penalties: Vec<u32>,
    pub away_penalties: Vec<u32>,
    pub home_penalty_details: Vec<PenaltySlot>,
    pub away_penalty_details: Vec<PenaltySlot>,
    pub parse_method: String,
    pub protocol_variant: Option<String>,
    pub home_name: Option<String>,
    pub away_name: Option<String>,
    pub home_shots: Option<u32>,
    pub away_shots: Option<u32>,
    pub clock_tenths: Option<String>,
    pub shot_clock: Option<String>,
    pub home_extra: Option<String>,
    pub away_extra: Option<String>,
}

#[derive(Debug, Clone, Serialize)]
pub struct DetectionStatus {
    pub protocol_mode: String,
    pub protocol_mode_label: String,
    pub available_modes: HashMap<String, String>,
    pub locked: bool,
    pub locked_strategy: Option<String>,
    pub detected_format: Option<String>,
    pub detected_variant: Option<String>,
    pub last_winning_strategy: Option<String>,
    pub lock_threshold: u32,
}

struct SideParsed {
    name: Option<String>,
    score: u32,
    shots: Option<u32>,
    penalties: Vec<u32>,
    penalty_details: Vec<PenaltySlot>,
    extra: Option<String>,
}

pub struct MP70Parser {
    pub last_clock: String,
    pub last_period: String,
    pub last_tenths: Option<String>,
    pub last_shot_clock: Option<String>,
    pub clock_changed: bool,

    protocol_mode: ProtocolMode,
    detected_format: Option<String>,
    detected_variant: Option<String>,
    locked_strategy: Option<String>,
    format_locked: bool,
    strategy_hits: HashMap<String, u32>,
    last_winning_strategy: Option<String>,

    pub stats: PacketStats,
    pub recent_frames: VecDeque<FrameLogEntry>,
    pub last_c_frame: Option<FrameLogEntry>,
    pub last_h_frame: Option<FrameLogEntry>,
    pub last_raw_hex: Option<String>,
    pub last_raw_ascii: Option<String>,
}

const LOCK_THRESHOLD: u32 = 3;

impl Default for MP70Parser {
    fn default() -> Self {
        Self::new(ProtocolMode::Auto)
    }
}

impl MP70Parser {
    pub fn new(protocol_mode: ProtocolMode) -> Self {
        let mut stats = PacketStats::default();
        stats.protocol_mode = protocol_mode.as_str().to_string();
        Self {
            last_clock: "20:00".to_string(),
            last_period: "1".to_string(),
            last_tenths: None,
            last_shot_clock: None,
            clock_changed: false,
            protocol_mode,
            detected_format: None,
            detected_variant: None,
            locked_strategy: None,
            format_locked: false,
            strategy_hits: HashMap::new(),
            last_winning_strategy: None,
            stats,
            recent_frames: VecDeque::with_capacity(40),
            last_c_frame: None,
            last_h_frame: None,
            last_raw_hex: None,
            last_raw_ascii: None,
        }
    }

    pub fn protocol_mode(&self) -> ProtocolMode {
        self.protocol_mode
    }

    pub fn detected_variant(&self) -> Option<&str> {
        self.detected_variant.as_deref()
    }

    pub fn locked_strategy(&self) -> Option<&str> {
        self.locked_strategy.as_deref()
    }

    pub fn set_protocol_mode(&mut self, mode: ProtocolMode) {
        self.protocol_mode = mode;
        self.stats.protocol_mode = mode.as_str().to_string();
        self.reset_detection();
    }

    pub fn reset_detection(&mut self) {
        self.detected_format = None;
        self.detected_variant = None;
        self.locked_strategy = None;
        self.format_locked = false;
        self.strategy_hits.clear();
        self.last_winning_strategy = None;
        self.stats.detected_format = None;
        self.stats.detected_variant = None;
        self.stats.locked = false;
    }

    pub fn reset_stats(&mut self) {
        let mode_str = self.protocol_mode.as_str().to_string();
        self.stats = PacketStats {
            protocol_mode: mode_str,
            ..Default::default()
        };
        self.recent_frames.clear();
        self.last_c_frame = None;
        self.last_h_frame = None;
        self.last_raw_hex = None;
        self.last_raw_ascii = None;
        self.reset_detection();
    }

    pub fn record_raw_chunk(&mut self, data: &[u8]) {
        self.stats.bytes_received += data.len() as u64;
        self.last_raw_hex = Some(to_hex(data));
        self.last_raw_ascii = Some(to_ascii_clean(data));
    }

    pub fn get_detection_status(&self) -> DetectionStatus {
        let mut available_modes = HashMap::new();
        for (k, v) in ProtocolMode::all_options() {
            available_modes.insert(k.to_string(), v.to_string());
        }
        DetectionStatus {
            protocol_mode: self.protocol_mode.as_str().to_string(),
            protocol_mode_label: self.protocol_mode.label().to_string(),
            available_modes,
            locked: self.format_locked,
            locked_strategy: self.locked_strategy.clone(),
            detected_format: self.detected_format.clone(),
            detected_variant: self.detected_variant.clone(),
            last_winning_strategy: self.last_winning_strategy.clone(),
            lock_threshold: LOCK_THRESHOLD,
        }
    }

    fn record_packet(&mut self, ptype: &str, valid: bool) {
        self.stats.total_received += 1;
        self.stats.last_packet_time = Some(Local::now().to_rfc3339());
        if valid {
            self.stats.valid_packets += 1;
            self.stats.last_packet_type = Some(ptype.to_string());
            if ptype == "C" {
                self.stats.clock_packets += 1;
            } else {
                self.stats.score_packets += 1;
            }
        } else {
            self.stats.invalid_packets += 1;
        }
    }

    fn record_strategy_success(&mut self, strategy: &str, variant: Option<&str>) {
        self.last_winning_strategy = Some(strategy.to_string());
        self.stats.detected_format = Some(strategy.to_string());
        if let Some(v) = variant {
            self.detected_variant = Some(v.to_string());
            self.stats.detected_variant = Some(v.to_string());
        }
        let next = self.strategy_hits.get(strategy).copied().unwrap_or(0) + 1;
        self.strategy_hits.clear();
        self.strategy_hits.insert(strategy.to_string(), next);

        if !self.format_locked && next >= LOCK_THRESHOLD {
            self.format_locked = true;
            self.locked_strategy = Some(strategy.to_string());
            self.detected_format = Some(strategy.to_string());
            self.stats.locked = true;
        }
    }

    fn push_frame_log(&mut self, entry: FrameLogEntry) {
        if entry.frame_type == "C" {
            self.last_c_frame = Some(entry.clone());
        } else {
            self.last_h_frame = Some(entry.clone());
        }
        if self.recent_frames.len() >= 40 {
            self.recent_frames.pop_back();
        }
        self.recent_frames.push_front(entry);
    }

    pub fn extract_packets(&self, buffer: &mut Vec<u8>) -> Vec<Vec<u8>> {
        let mut packets = Vec::new();

        // Strategy 0a: Stramatel 54-byte frames (0xF8 ... 0x0D at index 53)
        if buffer.contains(&STRAMATEL_START)
            && (self.protocol_mode == ProtocolMode::StramatelHockey54
                || (self.protocol_mode == ProtocolMode::Auto && !buffer.contains(&STX) && !buffer.contains(&SOH)))
        {
            while let Some(start) = buffer.iter().position(|&b| b == STRAMATEL_START) {
                if start > 0 {
                    buffer.drain(..start);
                }
                if buffer.len() < 54 {
                    break;
                }
                if buffer[53] == CR {
                    packets.push(buffer[..54].to_vec());
                    buffer.drain(..54);
                } else {
                    buffer.drain(..1);
                }
            }
            if !packets.is_empty() {
                return packets;
            }
        }

        // Strategy 0b: Daktronics Enhanced RTD frames (SOH ... STX ... EOT)
        if buffer.contains(&SOH)
            && (self.protocol_mode == ProtocolMode::DaktronicsRtd
                || (self.protocol_mode == ProtocolMode::Auto && buffer.contains(&EOT)))
        {
            while let Some(start) = buffer.iter().position(|&b| b == SOH) {
                if start > 0 {
                    buffer.drain(..start);
                }
                let Some(rel_end) = buffer[1..].iter().position(|&b| b == EOT) else {
                    break;
                };
                let end = 1 + rel_end;
                if let Some(nested) = buffer[1..end].iter().position(|&b| b == SOH) {
                    buffer.drain(..1 + nested);
                    continue;
                }
                if end >= 5 {
                    packets.push(buffer[..=end].to_vec());
                }
                buffer.drain(..=end);
            }
            if !packets.is_empty() {
                return packets;
            }
        }

        // Strategy 1: STX/ETX framing with nested-STX resync
        if buffer.contains(&STX) {
            while let Some(start) = buffer.iter().position(|&b| b == STX) {
                if start > 0 {
                    buffer.drain(..start);
                }
                let Some(rel_end) = buffer[1..].iter().position(|&b| b == ETX) else {
                    break;
                };
                let end = 1 + rel_end;
                // If another STX appears before ETX, resync to it
                if let Some(nested) = buffer[1..end].iter().position(|&b| b == STX) {
                    buffer.drain(..1 + nested);
                    continue;
                }
                packets.push(buffer[..=end].to_vec());
                buffer.drain(..=end);
            }
            if !packets.is_empty() {
                return packets;
            }
        }

        // Strategy 2: CR/LF ASCII lines
        if buffer.contains(&CR) || buffer.contains(&LF) {
            loop {
                let cr_pos = buffer.iter().position(|&b| b == CR).unwrap_or(buffer.len());
                let lf_pos = buffer.iter().position(|&b| b == LF).unwrap_or(buffer.len());
                let end_pos = cr_pos.min(lf_pos);
                if end_pos >= buffer.len() {
                    break;
                }
                if end_pos >= 3 {
                    packets.push(buffer[..end_pos].to_vec());
                }
                let mut skip = end_pos + 1;
                if skip < buffer.len() && end_pos == cr_pos && buffer[skip] == LF {
                    skip += 1;
                }
                buffer.drain(..skip);
            }
            if !packets.is_empty() {
                return packets;
            }
        }

        // Strategy 3: SOH framing
        if buffer.contains(&SOH) {
            while let Some(start) = buffer.iter().position(|&b| b == SOH) {
                if start > 0 {
                    buffer.drain(..start);
                }
                let next = buffer[1..].iter().position(|&b| b == SOH || b == ETX);
                let Some(rel_end) = next else { break };
                let end = if buffer[1 + rel_end] == ETX { 2 + rel_end } else { 1 + rel_end };
                if end >= 3 {
                    packets.push(buffer[..end].to_vec());
                }
                buffer.drain(..end);
            }
            if !packets.is_empty() {
                return packets;
            }
        }

        // Strategy 4: Overflow guard
        if buffer.len() > 512 {
            let keep_from = buffer.len() - 256;
            buffer.drain(..keep_from);
        }
        packets
    }

    pub fn parse(&mut self, packet: &[u8]) -> Option<GameData> {
        self.clock_changed = false;
        if packet.len() < 3 {
            self.record_packet("?", false);
            return None;
        }

        let ptype = if packet[0] == STX { Some(packet[1] as char) } else { None };

        // Clock 'C' frames are shared across all STX/ETX MP-70 versions
        if ptype == Some('C') && self.parse_clock_packet(packet) {
            self.record_packet("C", true);
            return None;
        }

        match self.protocol_mode {
            ProtocolMode::Mp70Hockey57 => {
                if let Some(gd) = self.parse_hockey_proline(packet, 27, "mp70_hockey_57", "MP-70 Hockey 57-byte (3.08e+)") {
                    return Some(self.finalize_score(packet, gd, "H"));
                }
                self.record_packet("?", false);
                return None;
            }
            ProtocolMode::Mp70Hockey55 => {
                if let Some(gd) = self.parse_hockey_proline(packet, 26, "mp70_hockey_55", "MP-70 Hockey 55-byte (3.08d PDF)") {
                    return Some(self.finalize_score(packet, gd, "H"));
                }
                self.record_packet("?", false);
                return None;
            }
            ProtocolMode::Mp70Legacy80 => {
                if ptype == Some('H') {
                    if let Some(gd) = self.parse_legacy_80(packet) {
                        return Some(self.finalize_score(packet, gd, "H"));
                    }
                }
                self.record_packet("?", false);
                return None;
            }
            ProtocolMode::StramatelHockey54 => {
                if let Some(gd) = self.parse_stramatel_54(packet) {
                    return Some(self.finalize_score(packet, gd, "STRAMATEL"));
                }
                self.record_packet("?", false);
                return None;
            }
            ProtocolMode::DaktronicsRtd => {
                if let Some(gd) = self.parse_daktronics_rtd(packet) {
                    return Some(self.finalize_score(packet, gd, "RTD"));
                }
                self.record_packet("?", false);
                return None;
            }
            ProtocolMode::Ascii => {
                if let Some(gd) = self.scan_ascii_scores(packet) {
                    return Some(self.finalize_score(packet, gd, "text_score"));
                }
                self.record_packet("?", false);
                return None;
            }
            ProtocolMode::Auto => {}
        }

        // Auto-detect by exact wire framing
        if packet.len() == 54 && packet[0] == STRAMATEL_START && packet[53] == CR {
            if let Some(gd) = self.parse_stramatel_54(packet) {
                return Some(self.finalize_score(packet, gd, "STRAMATEL"));
            }
        }
        if packet.contains(&SOH) && packet.contains(&STX) && (packet.contains(&EOT) || *packet.last().unwrap() == EOT) {
            if let Some(gd) = self.parse_daktronics_rtd(packet) {
                return Some(self.finalize_score(packet, gd, "RTD"));
            }
        }
        if ptype == Some('H') && packet[0] == STX && *packet.last().unwrap() == ETX {
            if packet.len() == 57 {
                if let Some(gd) = self.parse_hockey_proline(packet, 27, "mp70_hockey_57", "MP-70 Hockey 57-byte (3.08e+)") {
                    return Some(self.finalize_score(packet, gd, "H"));
                }
            } else if packet.len() == 55 {
                if let Some(gd) = self.parse_hockey_proline(packet, 26, "mp70_hockey_55", "MP-70 Hockey 55-byte (3.08d PDF)") {
                    return Some(self.finalize_score(packet, gd, "H"));
                }
            } else if packet.len() >= 80 {
                if let Some(gd) = self.parse_legacy_80(packet) {
                    return Some(self.finalize_score(packet, gd, "H"));
                }
            }
        }

        if packet.len() >= 5 {
            if let Some(gd) = self.scan_ascii_scores(packet) {
                return Some(self.finalize_score(packet, gd, "text_score"));
            }
        }

        self.record_packet("?", false);
        None
    }

    fn parse_clock_packet(&mut self, packet: &[u8]) -> bool {
        let prev = (
            self.last_clock.clone(),
            self.last_period.clone(),
            self.last_tenths.clone(),
            self.last_shot_clock.clone(),
        );

        let mut fields = Vec::new();
        if packet.len() == 11 && packet[0] == STX && packet[10] == ETX {
            let Ok(text) = std::str::from_utf8(&packet[2..10]) else {
                return false;
            };
            let mm_raw = &text[0..2];
            let ss_raw = &text[2..4];
            let tenths_raw = text[4..5].trim();
            let period_raw = text[5..6].trim();
            let sc_raw = text[6..8].trim();

            let mm_s = mm_raw.trim();
            let ss_s = ss_raw.trim();
            if !ss_s.is_empty() && ss_s.chars().all(|c| c.is_ascii_digit()) {
                let mins: u32 = if !mm_s.is_empty() && mm_s.chars().all(|c| c.is_ascii_digit()) {
                    mm_s.parse().unwrap_or(0)
                } else {
                    0
                };
                let secs: u32 = ss_s.parse().unwrap_or(99);
                if mins <= 99 && secs <= 59 {
                    let base = format!("{}:{:02}", mins, secs);
                    if !tenths_raw.is_empty() && tenths_raw.chars().all(|c| c.is_ascii_digit()) {
                        self.last_tenths = Some(tenths_raw.to_string());
                        self.last_clock = format!("{}.{}", base, tenths_raw);
                    } else {
                        self.last_tenths = None;
                        self.last_clock = base;
                    }
                }
            }

            if let Some(p) = parse_period_str(period_raw) {
                self.last_period = p;
            }
            self.last_shot_clock = if sc_raw.is_empty() { None } else { Some(sc_raw.to_string()) };

            fields = vec![
                FieldSpan { start: 0, end: 1, label: "STX".into(), value: "0x02".into(), kind: "framing".into() },
                FieldSpan { start: 1, end: 2, label: "Type".into(), value: "C".into(), kind: "framing".into() },
                FieldSpan { start: 2, end: 4, label: "Minutes".into(), value: mm_raw.into(), kind: "clock".into() },
                FieldSpan { start: 4, end: 6, label: "Seconds".into(), value: ss_raw.into(), kind: "clock".into() },
                FieldSpan { start: 6, end: 7, label: "Tenths".into(), value: text[4..5].into(), kind: "clock".into() },
                FieldSpan { start: 7, end: 8, label: "Period".into(), value: text[5..6].into(), kind: "clock".into() },
                FieldSpan { start: 8, end: 10, label: "Shot Clock".into(), value: text[6..8].into(), kind: "extra".into() },
                FieldSpan { start: 10, end: 11, label: "ETX".into(), value: "0x03".into(), kind: "framing".into() },
            ];
        } else {
            // Legacy C frame fallback
            if packet.len() >= 6 {
                if let Some(clk) = format_legacy_clock(&packet[2..6]) {
                    self.last_tenths = None;
                    self.last_clock = clk;
                }
            }
            if packet.len() >= 10 {
                if let Ok(pf) = std::str::from_utf8(&packet[7..10]) {
                    let trimmed = pf.trim();
                    if let Some(ch) = trimmed.chars().next() {
                        if ch.is_ascii_digit() && ch != '0' {
                            self.last_period = ch.to_string();
                        }
                    }
                }
            }
        }

        let new_st = (
            self.last_clock.clone(),
            self.last_period.clone(),
            self.last_tenths.clone(),
            self.last_shot_clock.clone(),
        );
        self.clock_changed = new_st != prev;
        if self.clock_changed || self.last_c_frame.is_none() {
            let summary = format!(
                "Clock {} | P{} | SC={}",
                self.last_clock,
                self.last_period,
                self.last_shot_clock.as_deref().unwrap_or("-")
            );
            self.push_frame_log(FrameLogEntry {
                time: Local::now().format("%H:%M:%S%.3f").to_string(),
                frame_type: "C".to_string(),
                length: packet.len(),
                variant: self.detected_variant.clone(),
                summary,
                ascii: to_ascii_clean(packet),
                hex: to_hex(packet),
                fields,
            });
        }
        true
    }

    fn parse_proline_side(&self, side: &[u8], has_extra: bool) -> Option<SideParsed> {
        let expected = if has_extra { 27 } else { 26 };
        if side.len() != expected {
            return None;
        }
        let text = std::str::from_utf8(side).ok()?;

        let name = trimmed_opt(&text[0..10]);
        let score_raw = text[10..12].trim();
        if !score_raw.is_empty() && !score_raw.chars().all(|c| c.is_ascii_digit()) {
            return None;
        }
        let score: u32 = if score_raw.is_empty() { 0 } else { score_raw.parse().ok()? };

        let sog_raw = text[12..14].trim();
        if !sog_raw.is_empty() && !sog_raw.chars().all(|c| c.is_ascii_digit()) {
            return None;
        }
        let shots: Option<u32> = if sog_raw.is_empty() { None } else { Some(sog_raw.parse().ok()?) };

        let mut penalties = Vec::new();
        let mut penalty_details = Vec::new();

        for (slot_num, off) in [(1u8, 14usize), (2u8, 20usize)] {
            let player = trimmed_opt(&text[off..off + 2]);
            let mins_raw = text[off + 2..off + 4].trim();
            let secs_raw = text[off + 4..off + 6].trim();

            if (!mins_raw.is_empty() && !mins_raw.chars().all(|c| c.is_ascii_digit()))
                || (!secs_raw.is_empty() && !secs_raw.chars().all(|c| c.is_ascii_digit()))
            {
                return None;
            }

            let total_secs: Option<u32> = if !mins_raw.is_empty() || !secs_raw.is_empty() {
                let m: u32 = if mins_raw.is_empty() { 0 } else { mins_raw.parse().ok()? };
                let s: u32 = if secs_raw.is_empty() { 0 } else { secs_raw.parse().ok()? };
                if s >= 60 {
                    return None;
                }
                Some(m * 60 + s)
            } else {
                None
            };

            if player.is_some() || total_secs.is_some() {
                let sec_val = total_secs.unwrap_or(0);
                penalty_details.push(PenaltySlot {
                    slot: slot_num,
                    player,
                    seconds: sec_val,
                    time: format!("{}:{:02}", sec_val / 60, sec_val % 60),
                });
                if sec_val > 0 {
                    penalties.push(sec_val);
                }
            }
        }

        let extra = if has_extra { trimmed_opt(&text[26..27]) } else { None };

        Some(SideParsed {
            name,
            score,
            shots,
            penalties,
            penalty_details,
            extra,
        })
    }

    fn parse_hockey_proline(
        &self,
        packet: &[u8],
        half_size: usize,
        variant_id: &str,
        strategy_name: &str,
    ) -> Option<GameData> {
        let expected = 3 + half_size * 2;
        if packet.len() != expected || packet[0] != STX || packet[1] != b'H' || *packet.last()? != ETX {
            return None;
        }
        let has_extra = half_size == 27;
        let home = self.parse_proline_side(&packet[2..2 + half_size], has_extra)?;
        let away = self.parse_proline_side(&packet[2 + half_size..2 + half_size * 2], has_extra)?;

        Some(GameData {
            home_score: home.score,
            away_score: away.score,
            period: self.last_period.clone(),
            clock: self.last_clock.clone(),
            home_penalties: home.penalties,
            away_penalties: away.penalties,
            home_penalty_details: home.penalty_details,
            away_penalty_details: away.penalty_details,
            parse_method: strategy_name.to_string(),
            protocol_variant: Some(variant_id.to_string()),
            home_name: home.name,
            away_name: away.name,
            home_shots: home.shots,
            away_shots: away.shots,
            clock_tenths: self.last_tenths.clone(),
            shot_clock: self.last_shot_clock.clone(),
            home_extra: home.extra,
            away_extra: away.extra,
        })
    }

    fn parse_legacy_80(&self, packet: &[u8]) -> Option<GameData> {
        if packet.len() < 80 || packet[1] != b'H' {
            return None;
        }
        let home_score = parse_score_digits(&packet[13..15])?;
        let away_score = parse_score_digits(&packet[29..31])?;
        if home_score > 99 || away_score > 99 {
            return None;
        }
        let period = std::str::from_utf8(&packet[45..46])
            .ok()
            .and_then(|s| parse_period_str(s.trim()))
            .unwrap_or_else(|| self.last_period.clone());

        let mut home_penalties = Vec::new();
        let mut away_penalties = Vec::new();
        let mut home_details = Vec::new();
        let mut away_details = Vec::new();

        for (slot, range) in [(1u8, 52..56), (2u8, 57..61)] {
            if let Some(secs) = parse_mmss_secs(&packet[range]) {
                home_penalties.push(secs);
                home_details.push(PenaltySlot {
                    slot,
                    player: None,
                    seconds: secs,
                    time: format!("{}:{:02}", secs / 60, secs % 60),
                });
            }
        }
        for (slot, range) in [(1u8, 62..66), (2u8, 67..71)] {
            if let Some(secs) = parse_mmss_secs(&packet[range]) {
                away_penalties.push(secs);
                away_details.push(PenaltySlot {
                    slot,
                    player: None,
                    seconds: secs,
                    time: format!("{}:{:02}", secs / 60, secs % 60),
                });
            }
        }

        Some(GameData {
            home_score,
            away_score,
            period,
            clock: self.last_clock.clone(),
            home_penalties,
            away_penalties,
            home_penalty_details: home_details,
            away_penalty_details: away_details,
            parse_method: "MP-70 Standard (80-byte)".to_string(),
            protocol_variant: Some("mp70_legacy_80".to_string()),
            home_name: None,
            away_name: None,
            home_shots: None,
            away_shots: None,
            clock_tenths: self.last_tenths.clone(),
            shot_clock: self.last_shot_clock.clone(),
            home_extra: None,
            away_extra: None,
        })
    }

    fn scan_ascii_scores(&mut self, packet: &[u8]) -> Option<GameData> {
        let text = String::from_utf8_lossy(packet);
        // Look for "MM:SS" clock
        for token in text.split_whitespace() {
            if let Some((m_s, s_s)) = token.split_once(':') {
                if !m_s.is_empty()
                    && s_s.len() == 2
                    && m_s.chars().all(|c| c.is_ascii_digit())
                    && s_s.chars().all(|c| c.is_ascii_digit())
                {
                    if let (Ok(m), Ok(s)) = (m_s.parse::<u32>(), s_s.parse::<u32>()) {
                        if m < 100 && s < 60 {
                            self.last_clock = format!("{}:{:02}", m, s);
                        }
                    }
                }
            }
        }
        // Look for "X - Y" or "X-Y"
        for tok in text.split(|c: char| !c.is_ascii_digit() && c != '-') {
            if let Some((a, b)) = tok.split_once('-') {
                if !a.is_empty() && !b.is_empty() {
                    if let (Ok(h), Ok(aw)) = (a.parse::<u32>(), b.parse::<u32>()) {
                        if h <= 99 && aw <= 99 {
                            return Some(GameData {
                                home_score: h,
                                away_score: aw,
                                period: self.last_period.clone(),
                                clock: self.last_clock.clone(),
                                home_penalties: Vec::new(),
                                away_penalties: Vec::new(),
                                home_penalty_details: Vec::new(),
                                away_penalty_details: Vec::new(),
                                parse_method: "ASCII scan".to_string(),
                                protocol_variant: Some("ascii".to_string()),
                                home_name: None,
                                away_name: None,
                                home_shots: None,
                                away_shots: None,
                                clock_tenths: self.last_tenths.clone(),
                                shot_clock: self.last_shot_clock.clone(),
                                home_extra: None,
                                away_extra: None,
                            });
                        }
                    }
                }
            }
        }
        None
    }

    fn parse_stramatel_54(&mut self, packet: &[u8]) -> Option<GameData> {
        if packet.len() != 54 || packet[0] != STRAMATEL_START || packet[53] != CR {
            return None;
        }
        let prev = (self.last_clock.clone(), self.last_period.clone());
        let h_raw = std::str::from_utf8(&packet[9..11]).ok()?.trim();
        let a_raw = std::str::from_utf8(&packet[12..14]).ok()?.trim();
        if (!h_raw.is_empty() && !h_raw.chars().all(|c| c.is_ascii_digit()))
            || (!a_raw.is_empty() && !a_raw.chars().all(|c| c.is_ascii_digit()))
        {
            return None;
        }
        let home_score: u32 = if h_raw.is_empty() { 0 } else { h_raw.parse().ok()? };
        let away_score: u32 = if a_raw.is_empty() { 0 } else { a_raw.parse().ok()? };
        if home_score > 99 || away_score > 99 {
            return None;
        }

        if let Ok(clk_raw) = std::str::from_utf8(&packet[4..8]) {
            let trimmed = clk_raw.trim();
            if trimmed.len() == 4 && trimmed.chars().all(|c| c.is_ascii_digit()) {
                let m: u32 = trimmed[0..2].parse().unwrap_or(0);
                let s: u32 = trimmed[2..4].parse().unwrap_or(0);
                if s < 60 {
                    self.last_clock = format!("{}:{:02}", m, s);
                    self.last_tenths = None;
                }
            } else if packet[7] == b' ' {
                let d: String = packet[4..7]
                    .iter()
                    .filter(|b| b.is_ascii_digit())
                    .map(|&b| b as char)
                    .collect();
                if d.len() == 3 {
                    let s: u32 = d[0..2].parse().unwrap_or(0);
                    self.last_clock = format!("0:{:02}", s);
                    self.last_tenths = Some(format!("0:{:02}.{}", s, &d[2..3]));
                }
            }
        }

        if let Ok(per_raw) = std::str::from_utf8(&packet[14..15]) {
            if let Some(p) = parse_period_str(per_raw.trim()) {
                self.last_period = p;
            }
        }
        self.clock_changed = prev != (self.last_clock.clone(), self.last_period.clone());

        let mut extra = serde_json::Map::new();
        extra.insert("horn_active".to_string(), serde_json::json!(packet[19] == b'1'));
        extra.insert("home_penalties_mask".to_string(), serde_json::json!(packet[15] as char));
        extra.insert("away_penalties_mask".to_string(), serde_json::json!(packet[16] as char));

        Some(GameData {
            home_score,
            away_score,
            period: self.last_period.clone(),
            clock: self.last_clock.clone(),
            home_penalties: Vec::new(),
            away_penalties: Vec::new(),
            home_penalty_details: Vec::new(),
            away_penalty_details: Vec::new(),
            parse_method: "Stramatel 54-byte Hockey (Beta)".to_string(),
            protocol_variant: Some("stramatel_hockey_54".to_string()),
            home_name: None,
            away_name: None,
            home_shots: None,
            away_shots: None,
            clock_tenths: self.last_tenths.clone(),
            shot_clock: None,
            home_extra: Some(serde_json::Value::Object(extra).to_string()),
            away_extra: None,
        })
    }

    fn parse_daktronics_rtd(&mut self, packet: &[u8]) -> Option<GameData> {
        let stx_pos = packet.iter().position(|&b| b == STX)?;
        let payload_end = packet[stx_pos + 1..]
            .iter()
            .position(|&b| b == ETX || b == EOT)
            .map(|p| stx_pos + 1 + p)
            .unwrap_or(packet.len());
        if payload_end <= stx_pos + 1 {
            return None;
        }

        let prev = (self.last_clock.clone(), self.last_period.clone());
        let text = String::from_utf8_lossy(&packet[stx_pos + 1..payload_end]).to_string();
        let tokens: Vec<String> = text
            .split(|c: char| c.is_whitespace() || c == ',' || c == '|')
            .filter(|s| !s.is_empty())
            .map(|s| s.to_string())
            .collect();
        if tokens.is_empty() {
            return None;
        }

        let mut home_score: Option<u32> = None;
        let mut away_score: Option<u32> = None;
        let mut home_shots: Option<u32> = None;
        let mut away_shots: Option<u32> = None;

        for idx in 0..tokens.len() {
            let tok = tokens[idx].trim();
            let upper = tok.to_ascii_uppercase();

            // Clock token: MM:SS or SS.t
            if let Some((m_s, s_s)) = tok.split_once(':') {
                if !m_s.is_empty()
                    && s_s.len() == 2
                    && m_s.chars().all(|c| c.is_ascii_digit())
                    && s_s.chars().all(|c| c.is_ascii_digit())
                {
                    if let (Ok(m), Ok(s)) = (m_s.parse::<u32>(), s_s.parse::<u32>()) {
                        if m < 100 && s < 60 {
                            self.last_clock = format!("{}:{:02}", m, s);
                            self.last_tenths = None;
                        }
                    }
                }
            } else if let Some((s_s, t_s)) = tok.split_once('.') {
                if !s_s.is_empty()
                    && t_s.len() == 1
                    && s_s.chars().all(|c| c.is_ascii_digit())
                    && t_s.chars().all(|c| c.is_ascii_digit())
                {
                    if let Ok(s) = s_s.parse::<u32>() {
                        if s < 60 {
                            self.last_clock = format!("0:{:02}", s);
                            self.last_tenths = Some(format!("0:{:02}.{}", s, t_s));
                        }
                    }
                }
            }

            if matches!(upper.as_str(), "HOME" | "H") {
                if let Some(val) = tokens.get(idx + 1).and_then(|v| v.parse::<u32>().ok()) {
                    if val <= 99 {
                        home_score = Some(val);
                    }
                }
            } else if matches!(upper.as_str(), "AWAY" | "GUEST" | "VIS" | "VISITOR" | "A" | "G") {
                if let Some(val) = tokens.get(idx + 1).and_then(|v| v.parse::<u32>().ok()) {
                    if val <= 99 {
                        away_score = Some(val);
                    }
                }
            } else if matches!(upper.as_str(), "PER" | "PERIOD") {
                if let Some(pval) = tokens.get(idx + 1).and_then(|v| parse_period_str(v)) {
                    self.last_period = pval;
                }
            } else if upper.starts_with('P') && upper.len() == 2 {
                if let Some(pval) = parse_period_str(&upper[1..2]) {
                    self.last_period = pval;
                }
            } else if upper == "OT" {
                self.last_period = "OT".to_string();
            } else if upper == "SOG" {
                if let Some((a, b)) = tokens.get(idx + 1).and_then(|v| v.split_once('-')) {
                    home_shots = a.parse::<u32>().ok();
                    away_shots = b.parse::<u32>().ok();
                }
            }
        }

        // Unlabeled positional RTD numeric fallback when explicit labels are absent
        if home_score.is_none() || away_score.is_none() {
            let nums: Vec<u32> = tokens
                .iter()
                .filter(|t| t.len() <= 2 && t.chars().all(|c| c.is_ascii_digit()))
                .filter_map(|t| t.parse::<u32>().ok())
                .filter(|&v| v <= 99)
                .collect();
            if nums.len() >= 2 {
                home_score = Some(nums[0]);
                away_score = Some(nums[1]);
                if nums.len() >= 3 && (1..=9).contains(&nums[2]) {
                    self.last_period = nums[2].to_string();
                }
            }
        }

        let h = home_score?;
        let a = away_score?;
        self.clock_changed = prev != (self.last_clock.clone(), self.last_period.clone());

        Some(GameData {
            home_score: h,
            away_score: a,
            period: self.last_period.clone(),
            clock: self.last_clock.clone(),
            home_penalties: Vec::new(),
            away_penalties: Vec::new(),
            home_penalty_details: Vec::new(),
            away_penalty_details: Vec::new(),
            parse_method: "Daktronics All Sport RTD (Beta)".to_string(),
            protocol_variant: Some("daktronics_rtd".to_string()),
            home_name: None,
            away_name: None,
            home_shots,
            away_shots,
            clock_tenths: self.last_tenths.clone(),
            shot_clock: self.last_shot_clock.clone(),
            home_extra: None,
            away_extra: None,
        })
    }

    fn finalize_score(&mut self, packet: &[u8], gd: GameData, tag: &str) -> GameData {
        let strat = gd.parse_method.clone();
        let var = gd.protocol_variant.clone();
        self.record_strategy_success(&strat, var.as_deref());
        self.record_packet(tag, true);

        let mut parts = Vec::new();
        for p in &gd.home_penalty_details {
            parts.push(format!("H#{} {}", p.player.as_deref().unwrap_or("?"), p.time));
        }
        for p in &gd.away_penalty_details {
            parts.push(format!("A#{} {}", p.player.as_deref().unwrap_or("?"), p.time));
        }
        let pen_str = if parts.is_empty() {
            String::new()
        } else {
            format!(" | Pens: {}", parts.join(", "))
        };
        let sog_str = match (gd.home_shots, gd.away_shots) {
            (Some(h), Some(a)) => format!(" | SOG {}-{}", h, a),
            _ => String::new(),
        };
        let summary = format!(
            "{}-{} P{} {}{}{}",
            gd.home_score, gd.away_score, gd.period, gd.clock, sog_str, pen_str
        );

        let changed = self
            .last_h_frame
            .as_ref()
            .map(|f| f.summary != summary)
            .unwrap_or(true);
        if changed {
            let fields = build_h_field_spans(packet, var.as_deref());
            self.push_frame_log(FrameLogEntry {
                time: Local::now().format("%H:%M:%S%.3f").to_string(),
                frame_type: tag.to_string(),
                length: packet.len(),
                variant: var,
                summary,
                ascii: to_ascii_clean(packet),
                hex: to_hex(packet),
                fields,
            });
        }
        gd
    }
}

fn build_h_field_spans(packet: &[u8], variant: Option<&str>) -> Vec<FieldSpan> {
    let half_size = match variant {
        Some("mp70_hockey_57") if packet.len() == 57 => 27usize,
        Some("mp70_hockey_55") if packet.len() == 55 => 26usize,
        _ => return Vec::new(),
    };
    let has_extra = half_size == 27;
    let slice_str = |a: usize, b: usize| -> String {
        String::from_utf8_lossy(&packet[a..b]).to_string()
    };

    let mut spans = vec![
        FieldSpan { start: 0, end: 1, label: "STX".into(), value: "0x02".into(), kind: "framing".into() },
        FieldSpan { start: 1, end: 2, label: "Type".into(), value: "H".into(), kind: "framing".into() },
    ];

    for (prefix, kind, base) in [("Home", "home", 2usize), ("Visitor", "away", 2 + half_size)] {
        spans.push(FieldSpan { start: base, end: base + 10, label: format!("{} Name", prefix), value: slice_str(base, base + 10), kind: kind.into() });
        spans.push(FieldSpan { start: base + 10, end: base + 12, label: format!("{} Score", prefix), value: slice_str(base + 10, base + 12), kind: kind.into() });
        spans.push(FieldSpan { start: base + 12, end: base + 14, label: format!("{} SOG", prefix), value: slice_str(base + 12, base + 14), kind: kind.into() });
        spans.push(FieldSpan { start: base + 14, end: base + 16, label: format!("{} P1 #", prefix), value: slice_str(base + 14, base + 16), kind: "penalty".into() });
        spans.push(FieldSpan { start: base + 16, end: base + 20, label: format!("{} P1 MMSS", prefix), value: slice_str(base + 16, base + 20), kind: "penalty".into() });
        spans.push(FieldSpan { start: base + 20, end: base + 22, label: format!("{} P2 #", prefix), value: slice_str(base + 20, base + 22), kind: "penalty".into() });
        spans.push(FieldSpan { start: base + 22, end: base + 26, label: format!("{} P2 MMSS", prefix), value: slice_str(base + 22, base + 26), kind: "penalty".into() });
        if has_extra {
            spans.push(FieldSpan { start: base + 26, end: base + 27, label: format!("{} Extra", prefix), value: slice_str(base + 26, base + 27), kind: "extra".into() });
        }
    }
    let last = packet.len() - 1;
    spans.push(FieldSpan { start: last, end: last + 1, label: "ETX".into(), value: "0x03".into(), kind: "framing".into() });
    spans
}

fn trimmed_opt(s: &str) -> Option<String> {
    let t = s.trim();
    if t.is_empty() { None } else { Some(t.to_string()) }
}

fn parse_period_str(text: &str) -> Option<String> {
    let t = text.trim();
    if t.is_empty() {
        return None;
    }
    if matches!(t, "1" | "2" | "3" | "4" | "5") {
        return Some(t.to_string());
    }
    let up = t.to_uppercase();
    if up == "O" || up == "OT" {
        return Some("OT".to_string());
    }
    if up == "S" || up == "SO" {
        return Some("SO".to_string());
    }
    if let Some(ch) = t.chars().next() {
        if ch.is_ascii_digit() && ch != '0' {
            return Some(ch.to_string());
        }
    }
    None
}

fn format_legacy_clock(raw: &[u8]) -> Option<String> {
    let text = std::str::from_utf8(raw).ok()?.trim();
    if text.is_empty() {
        return None;
    }
    if text.contains(':') {
        return Some(text.to_string());
    }
    if !text.chars().all(|c| c.is_ascii_digit()) {
        return None;
    }
    if text.len() >= 3 {
        let mins: u32 = text[..text.len() - 2].parse().ok()?;
        let secs: u32 = text[text.len() - 2..].parse().ok()?;
        if secs < 60 {
            return Some(format!("{}:{:02}", mins, secs));
        }
    } else {
        let secs: u32 = text.parse().ok()?;
        if secs < 60 {
            return Some(format!("0:{:02}", secs));
        }
    }
    None
}

fn parse_score_digits(raw: &[u8]) -> Option<u32> {
    let text = std::str::from_utf8(raw).ok()?.trim();
    if text.is_empty() {
        return Some(0);
    }
    let digits: String = text.chars().filter(|c| c.is_ascii_digit()).collect();
    if digits.is_empty() { None } else { digits.parse().ok() }
}

fn parse_mmss_secs(raw: &[u8]) -> Option<u32> {
    let text = std::str::from_utf8(raw).ok()?.trim();
    if text.is_empty() || text == "0000" {
        return None;
    }
    if text.len() >= 3 {
        let mins: u32 = text[..text.len() - 2].parse().ok()?;
        let secs: u32 = text[text.len() - 2..].parse().ok()?;
        if secs < 60 {
            let total = mins * 60 + secs;
            return if total > 0 { Some(total) } else { None };
        }
    }
    let val: u32 = text.parse().ok()?;
    if val > 0 { Some(val) } else { None }
}

pub fn to_hex(data: &[u8]) -> String {
    data.iter().map(|b| format!("{:02X}", b)).collect::<Vec<_>>().join(" ")
}

pub fn to_ascii_clean(data: &[u8]) -> String {
    data.iter()
        .map(|&b| if (32..=126).contains(&b) { b as char } else { '.' })
        .collect()
}
