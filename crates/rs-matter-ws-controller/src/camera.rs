//! Matter 1.6 Camera AV Stream Management (`0x0551`) and WebRTC Transport Provider (`0x0553`)
//! orchestration (`CameraStreamSessionManager`).

#![allow(clippy::result_large_err)]

use std::collections::{BTreeMap, BTreeSet};
use std::sync::{Arc, Mutex};

use base64::Engine as _;
use tokio::sync::broadcast;

use crate::services::{BoxServiceFuture, TimeSyncConnector, TimeSyncManager};

/// Matter 1.6 `CameraAVStreamManagement` cluster ID (`0x0551` = `1361`).
pub const CAMERA_AV_STREAM_MANAGEMENT_CLUSTER_ID: u32 = 0x0551;
/// Matter 1.6 `WebRTCTransportProvider` cluster ID (`0x0553` = `1363`).
pub const WEBRTC_TRANSPORT_PROVIDER_CLUSTER_ID: u32 = 0x0553;
/// Matter 1.6 `WebRTCTransportRequestor` cluster ID (`0x0554` = `1364`).
pub const WEBRTC_TRANSPORT_REQUESTOR_CLUSTER_ID: u32 = 0x0554;

/// Maximum ICE candidates queued for a single starting session (`64`).
pub const MAX_QUEUED_ICE_CANDIDATES: usize = 64;
/// Byte budget per `ProvideICECandidates` invoke (`1232 - 128 = 1104` bytes).
pub const ICE_CANDIDATES_BYTE_BUDGET: usize = 1104;
/// TLV framing overhead per `ICECandidateStruct` (`16` bytes).
pub const ICE_CANDIDATE_FRAMING_BYTES: usize = 16;

/// Default keyframe interval in milliseconds (`4000` ms) for `VideoStreamAllocate`.
pub const KEY_FRAME_INTERVAL_MS: u32 = 4000;
/// Default max video bitrate (`8_000_000` bps).
pub const DEFAULT_MAX_BIT_RATE: u32 = 8_000_000;
/// Default max video frame rate (`30` fps).
pub const DEFAULT_MAX_FRAME_RATE: u16 = 30;
/// Default audio bitrate (`64_000` bps).
pub const DEFAULT_AUDIO_BIT_RATE: u32 = 64_000;
/// Mandatory quality (`90`) for `SnapshotStreamAllocate`.
pub const SNAPSHOT_QUALITY: u8 = 90;
/// Maximum `VideoStreamAllocate` attempts per `camera_start_stream` (`32`).
pub const MAX_VIDEO_ASKS: usize = 32;
/// Maximum length of `client_session_key` (`128` characters).
pub const CLIENT_SESSION_KEY_MAX_LENGTH: usize = 128;
/// Pixels per 16x16 H.264 macroblock (`256`).
pub const PIXELS_PER_MACROBLOCK: u64 = 256;

/// Matter Interaction Model status codes used by camera clusters.
pub const IM_STATUS_SUCCESS: u8 = 0x00;
pub const IM_STATUS_RESOURCE_EXHAUSTED: u8 = 0x89;
pub const IM_STATUS_NOT_FOUND: u8 = 0x8B;
pub const IM_STATUS_INVALID_IN_STATE: u8 = 0xCB;
pub const IM_STATUS_DYNAMIC_CONSTRAINT_ERROR: u8 = 0xCF;

/// `StreamUsageEnum` values (`Internal = 0`, `Recording = 1`, `Analysis = 2`, `LiveView = 3`).
pub const STREAM_USAGE_INTERNAL: u8 = 0;
pub const STREAM_USAGE_RECORDING: u8 = 1;
pub const STREAM_USAGE_ANALYSIS: u8 = 2;
pub const STREAM_USAGE_LIVE_VIEW: u8 = 3;

/// `VideoCodecEnum` values (`H264 = 0`, `Hevc = 1`, `Vvc = 2`, `Av1 = 3`).
pub const VIDEO_CODEC_H264: u8 = 0;
pub const VIDEO_CODEC_HEVC: u8 = 1;
pub const VIDEO_CODEC_VVC: u8 = 2;
pub const VIDEO_CODEC_AV1: u8 = 3;

/// `AudioCodecEnum` values (`Opus = 0`, `AacLc = 1`).
pub const AUDIO_CODEC_OPUS: u8 = 0;
pub const AUDIO_CODEC_AAC_LC: u8 = 1;

/// `ImageCodecEnum` values (`Jpeg = 0`, `Heic = 1`).
pub const IMAGE_CODEC_JPEG: u8 = 0;
pub const IMAGE_CODEC_HEIC: u8 = 1;

/// Map a `VideoCodecEnum` integer to its SDP/wire name (`"H264"`, `"H265"`, `"H266"`, `"AV1"`).
#[must_use]
pub fn video_codec_name(codec: u8) -> String {
    match codec {
        VIDEO_CODEC_H264 => "H264".to_string(),
        VIDEO_CODEC_HEVC => "H265".to_string(),
        VIDEO_CODEC_VVC => "H266".to_string(),
        VIDEO_CODEC_AV1 => "AV1".to_string(),
        other => other.to_string(),
    }
}

/// Map an `AudioCodecEnum` integer to its SDP/wire name (`"OPUS"`, `"AAC"`).
#[must_use]
pub fn audio_codec_name(codec: u8) -> String {
    match codec {
        AUDIO_CODEC_OPUS => "OPUS".to_string(),
        AUDIO_CODEC_AAC_LC => "AAC".to_string(),
        other => other.to_string(),
    }
}

/// Map an `ImageCodecEnum` integer to its wire name (`"JPEG"`, `"HEIC"`).
#[must_use]
pub fn image_codec_name(codec: u8) -> String {
    match codec {
        IMAGE_CODEC_JPEG => "JPEG".to_string(),
        IMAGE_CODEC_HEIC => "HEIC".to_string(),
        other => other.to_string(),
    }
}

/// Parse an image codec wire name (`"JPEG"`, `"HEIC"`, or decimal string) into its numeric enum value.
#[must_use]
pub fn image_codec_by_name(name: &str) -> Option<u8> {
    let upper = name.trim().to_ascii_uppercase();
    match upper.as_str() {
        "JPEG" => Some(IMAGE_CODEC_JPEG),
        "HEIC" => Some(IMAGE_CODEC_HEIC),
        _ => name.trim().parse::<u8>().ok(),
    }
}

/// Map a `StreamUsageEnum` integer to its wire name (`"Internal"`, `"Recording"`, `"Analysis"`, `"LiveView"`).
#[must_use]
pub fn stream_usage_name(usage: u8) -> String {
    match usage {
        STREAM_USAGE_INTERNAL => "Internal".to_string(),
        STREAM_USAGE_RECORDING => "Recording".to_string(),
        STREAM_USAGE_ANALYSIS => "Analysis".to_string(),
        STREAM_USAGE_LIVE_VIEW => "LiveView".to_string(),
        other => other.to_string(),
    }
}

/// Parse a `StreamUsageEnum` wire name (case-insensitive) into its numeric enum value.
#[must_use]
pub fn stream_usage_by_name(name: &str) -> Option<u8> {
    match name.trim().to_ascii_uppercase().as_str() {
        "INTERNAL" => Some(STREAM_USAGE_INTERNAL),
        "RECORDING" => Some(STREAM_USAGE_RECORDING),
        "ANALYSIS" => Some(STREAM_USAGE_ANALYSIS),
        "LIVEVIEW" => Some(STREAM_USAGE_LIVE_VIEW),
        _ => None,
    }
}

/// Map `TwoWayTalkSupportTypeEnum` to its wire name.
#[must_use]
pub fn two_way_talk_support_name(support: u8) -> String {
    match support {
        0 => "NotSupported".to_string(),
        1 => "HalfDuplex".to_string(),
        2 => "FullDuplex".to_string(),
        other => other.to_string(),
    }
}

/// Bound mismatch detail inside [`CameraStreamIncompatibleErrorDetails`].
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(deny_unknown_fields)]
pub struct CameraStreamBoundDetail {
    pub field: String,
    pub requested: String,
    pub limit: String,
}

/// Structured error payload for `ServerErrorCode::CameraStreamIncompatible` (`102`).
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(deny_unknown_fields)]
pub struct CameraStreamIncompatibleErrorDetails {
    pub message: String,
    pub reason: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub track: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub feature: Option<String>,
    pub device: Vec<String>,
    pub requested: Vec<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub bound: Option<CameraStreamBoundDetail>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub device_status: Option<u8>,
}

/// Allocated stream summary inside [`CameraResourceExhaustedErrorDetails`].
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(deny_unknown_fields)]
pub struct CameraExhaustedAllocatedEntry {
    pub kind: String,
    pub stream_id: u16,
    pub reference_count: u16,
}

/// Structured error payload for `ServerErrorCode::CameraResourceExhausted` (`103`).
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(deny_unknown_fields)]
pub struct CameraResourceExhaustedErrorDetails {
    pub message: String,
    pub allocated: Vec<CameraExhaustedAllocatedEntry>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub max_concurrent_encoders: Option<u32>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub max_encoded_pixel_rate: Option<u64>,
}

/// Structured error payload for `ServerErrorCode::CameraStreamInUse` (`104`).
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(deny_unknown_fields)]
pub struct CameraStreamInUseErrorDetails {
    pub message: String,
    pub stream_id: u16,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub reference_count: Option<u16>,
}

/// Structured error payload for `ServerErrorCode::CameraNotSupported` (`105`).
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(deny_unknown_fields)]
pub struct CameraNotSupportedErrorDetails {
    pub message: String,
    pub missing_clusters: Vec<u32>,
}

/// Structured error payload for `ServerErrorCode::CameraPrivacyMode` (`106`).
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(deny_unknown_fields)]
pub struct CameraPrivacyModeErrorDetails {
    pub message: String,
    pub modes: Vec<String>,
    pub device_status: u8,
}

/// Typed error returned by [`CameraStreamSessionManager`] operations, mapping directly to
/// `ServerErrorCode` (`5`, `7`, `8`, and `102..=106`).
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum CameraStreamError {
    /// Node does not exist (`ServerErrorCode::NodeNotExists = 5`).
    #[error("Node {node_id} does not exist")]
    NodeNotExists { node_id: u64 },
    /// SDK or protocol stack error (`ServerErrorCode::SDKStackError = 7`).
    #[error("{message}")]
    StackError {
        message: String,
        status: Option<u8>,
        cluster_status: Option<u8>,
    },
    /// Invalid command arguments (`ServerErrorCode::InvalidArguments = 8`).
    #[error("{0}")]
    InvalidArguments(String),
    /// Camera stream incompatible (`ServerErrorCode::CameraStreamIncompatible = 102`).
    #[error("{}", .0.message)]
    StreamIncompatible(CameraStreamIncompatibleErrorDetails),
    /// Camera encoder/stream resources exhausted (`ServerErrorCode::CameraResourceExhausted = 103`).
    #[error("{}", .0.message)]
    ResourceExhausted(CameraResourceExhaustedErrorDetails),
    /// Stream is in use and cannot be deallocated (`ServerErrorCode::CameraStreamInUse = 104`).
    #[error("{}", .0.message)]
    StreamInUse(CameraStreamInUseErrorDetails),
    /// Endpoint does not support required camera clusters (`ServerErrorCode::CameraNotSupported = 105`).
    #[error("{}", .0.message)]
    NotSupported(CameraNotSupportedErrorDetails),
    /// Camera privacy mode blocks streaming/snapshot (`ServerErrorCode::CameraPrivacyMode = 106`).
    #[error("{}", .0.message)]
    PrivacyMode(CameraPrivacyModeErrorDetails),
}

impl CameraStreamError {
    /// Return the numeric `ServerErrorCode` (`5`, `7`, `8`, or `102..=106`).
    #[must_use]
    pub const fn error_code(&self) -> u16 {
        match self {
            Self::NodeNotExists { .. } => 5,
            Self::StackError { .. } => 7,
            Self::InvalidArguments(_) => 8,
            Self::StreamIncompatible(_) => 102,
            Self::ResourceExhausted(_) => 103,
            Self::StreamInUse(_) => 104,
            Self::NotSupported(_) => 105,
            Self::PrivacyMode(_) => 106,
        }
    }

    /// Return the wire `details` string (JSON-serialized for `102..=106`, plain text for `5`/`7`/`8`).
    #[must_use]
    pub fn details_string(&self) -> String {
        match self {
            Self::NodeNotExists { node_id } => format!("Node {node_id} does not exist"),
            Self::StackError { message, .. } | Self::InvalidArguments(message) => message.clone(),
            Self::StreamIncompatible(d) => {
                serde_json::to_string(d).unwrap_or_else(|_| d.message.clone())
            }
            Self::ResourceExhausted(d) => {
                serde_json::to_string(d).unwrap_or_else(|_| d.message.clone())
            }
            Self::StreamInUse(d) => serde_json::to_string(d).unwrap_or_else(|_| d.message.clone()),
            Self::NotSupported(d) => serde_json::to_string(d).unwrap_or_else(|_| d.message.clone()),
            Self::PrivacyMode(d) => serde_json::to_string(d).unwrap_or_else(|_| d.message.clone()),
        }
    }

    /// Return the Matter Interaction Model status code if attached.
    #[must_use]
    pub const fn status(&self) -> Option<u8> {
        match self {
            Self::StackError { status, .. } => *status,
            Self::StreamIncompatible(d) => d.device_status,
            Self::ResourceExhausted(_) => Some(IM_STATUS_RESOURCE_EXHAUSTED),
            Self::StreamInUse(_) => Some(IM_STATUS_INVALID_IN_STATE),
            Self::PrivacyMode(d) => Some(d.device_status),
            _ => None,
        }
    }
}

/// 2D frame resolution (`width x height`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(deny_unknown_fields)]
pub struct CameraResolution {
    pub width: u16,
    pub height: u16,
}

impl CameraResolution {
    /// Total pixel count (`width * height`).
    #[must_use]
    pub const fn pixels(self) -> u64 {
        (self.width as u64) * (self.height as u64)
    }

    /// Return `true` if `self` fits within `ceiling` on both axes.
    #[must_use]
    pub const fn fits_under(self, ceiling: Self) -> bool {
        self.width <= ceiling.width && self.height <= ceiling.height
    }
}

/// Optional target resolution for `camera_snapshot` (`width`, `height`, or both).
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(deny_unknown_fields)]
pub struct CameraResolutionTarget {
    #[serde(skip_serializing_if = "Option::is_none")]
    pub width: Option<u16>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub height: Option<u16>,
}

/// Decode ceiling limits extracted from an SDP `a=fmtp` H.264/HEVC level or parameter.
#[derive(Debug, Clone, Copy, Default, PartialEq, serde::Serialize, serde::Deserialize)]
#[serde(deny_unknown_fields)]
pub struct CodecLevelLimits {
    pub max_pixels: Option<u64>,
    pub max_pixels_per_second: Option<u64>,
    pub max_frame_rate: Option<f64>,
    pub max_bit_rate: Option<u32>,
}

/// Parse an RFC 6184 H.264 6-hex-char `profile-level-id` into [`CodecLevelLimits`] (ITU-T H.264 Table A-1).
#[must_use]
pub fn h264_profile_level_id_limits(profile_level_id: &str) -> Option<CodecLevelLimits> {
    if profile_level_id.len() != 6 || !profile_level_id.bytes().all(|b| b.is_ascii_hexdigit()) {
        return None;
    }
    let profile_idc = u8::from_str_radix(&profile_level_id[0..2], 16).ok()?;
    let profile_iop = u8::from_str_radix(&profile_level_id[2..4], 16).ok()?;
    let level_idc = u8::from_str_radix(&profile_level_id[4..6], 16).ok()?;

    let is_level_1b = level_idc == 9
        || (level_idc == 11 && (profile_iop & 0x10) != 0 && matches!(profile_idc, 66 | 77 | 88));

    let (max_mbps, max_fs, max_br_kbps): (u64, u64, u32) = if is_level_1b {
        (1485, 99, 128)
    } else {
        match level_idc {
            10 => (1485, 99, 64),
            11 => (3000, 396, 192),
            12 => (6000, 396, 384),
            13 => (11880, 396, 768),
            20 => (11880, 396, 2000),
            21 => (19800, 792, 4000),
            22 => (20250, 1620, 4000),
            30 => (40500, 1620, 10000),
            31 => (108000, 3600, 14000),
            32 => (216000, 5120, 20000),
            40 => (245760, 8192, 20000),
            41 => (245760, 8192, 50000),
            42 => (522240, 8704, 50000),
            50 => (589824, 22080, 135000),
            51 => (983040, 36864, 240000),
            52 => (2073600, 36864, 240000),
            60 => (4177920, 139264, 240000),
            61 => (8355840, 139264, 480000),
            62 => (16711680, 139264, 800000),
            _ => return None,
        }
    };

    Some(CodecLevelLimits {
        max_pixels: Some(max_fs * PIXELS_PER_MACROBLOCK),
        max_pixels_per_second: Some(max_mbps * PIXELS_PER_MACROBLOCK),
        max_frame_rate: None,
        max_bit_rate: Some(max_br_kbps.saturating_mul(1000)),
    })
}

/// Parse an RFC 7798 H.265 `level-id` (`general_level_idc`) into [`CodecLevelLimits`] (ITU-T H.265 Tables A.8/A.9).
#[must_use]
pub fn h265_level_id_limits(level_id: &str) -> Option<CodecLevelLimits> {
    if level_id.is_empty() || level_id.len() > 3 || !level_id.bytes().all(|b| b.is_ascii_digit()) {
        return None;
    }
    let idc = level_id.parse::<u16>().ok()?;
    let (max_luma_ps, max_luma_sr): (u64, u64) = match idc {
        30 => (36864, 552960),
        60 => (122880, 3686400),
        63 => (245760, 7372800),
        90 => (552960, 16588800),
        93 => (983040, 33177600),
        120 => (2228224, 66846720),
        123 => (2228224, 133693440),
        150 => (8912896, 267386880),
        153 => (8912896, 534773760),
        156 => (8912896, 1069547520),
        180 => (35651584, 1069547520),
        183 => (35651584, 2139095040),
        186 => (35651584, 4278190080),
        _ => return None,
    };
    Some(CodecLevelLimits {
        max_pixels: Some(max_luma_ps),
        max_pixels_per_second: Some(max_luma_sr),
        max_frame_rate: None,
        max_bit_rate: None,
    })
}

/// Disposition of a media type (`video` or `audio`) in an SDP offer.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum MediaDisposition {
    Absent,
    Refused,
    NotReceiving { direction: String },
    Receiving { codecs: Option<Vec<String>> },
}

/// Live audio section in an SDP offer whose direction allows sending (`sendrecv` or `sendonly`).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SendingAudioSection {
    pub index: usize,
    pub direction: String,
}

/// Parsed SDP offer constraints for video/audio codecs, decode ceilings, and talkback sections.
#[derive(Debug, Clone)]
pub struct SdpVideoConstraints {
    pub video: MediaDisposition,
    pub audio: MediaDisposition,
    pub sending_audio_sections: Vec<SendingAudioSection>,
    pub limits_by_codec: BTreeMap<String, CodecLevelLimits>,
    pub unreadable_ceiling_codecs: BTreeSet<String>,
}

fn extract_fmtp_param<'a>(config: &'a str, key: &str) -> Option<&'a str> {
    for part in config.split(';') {
        let trimmed = part.trim();
        if let Some((k, v)) = trimmed.split_once('=') {
            if k.trim().eq_ignore_ascii_case(key) {
                return Some(v.trim());
            }
        }
    }
    None
}

fn tighten_codec_limits(
    into: &mut BTreeMap<String, CodecLevelLimits>,
    codec: &str,
    limits: CodecLevelLimits,
) {
    let entry = into.entry(codec.to_string()).or_default();
    entry.max_pixels = match (entry.max_pixels, limits.max_pixels) {
        (Some(a), Some(b)) => Some(a.min(b)),
        (Some(a), None) => Some(a),
        (None, Some(b)) => Some(b),
        (None, None) => None,
    };
    entry.max_pixels_per_second = match (entry.max_pixels_per_second, limits.max_pixels_per_second)
    {
        (Some(a), Some(b)) => Some(a.min(b)),
        (Some(a), None) => Some(a),
        (None, Some(b)) => Some(b),
        (None, None) => None,
    };
    entry.max_frame_rate = match (entry.max_frame_rate, limits.max_frame_rate) {
        (Some(a), Some(b)) => Some(a.min(b)),
        (Some(a), None) => Some(a),
        (None, Some(b)) => Some(b),
        (None, None) => None,
    };
    entry.max_bit_rate = match (entry.max_bit_rate, limits.max_bit_rate) {
        (Some(a), Some(b)) => Some(a.min(b)),
        (Some(a), None) => Some(a),
        (None, Some(b)) => Some(b),
        (None, None) => None,
    };
}

/// Parse an SDP offer into [`SdpVideoConstraints`].
#[must_use]
pub fn parse_sdp_video_constraints(sdp: &str) -> SdpVideoConstraints {
    let mut limits_by_codec = BTreeMap::new();
    let mut unreadable_ceiling_codecs = BTreeSet::new();
    let mut sending_audio_sections = Vec::new();

    if !sdp.contains("v=0") && !sdp.contains("m=") {
        return SdpVideoConstraints {
            video: MediaDisposition::Absent,
            audio: MediaDisposition::Absent,
            sending_audio_sections,
            limits_by_codec,
            unreadable_ceiling_codecs,
        };
    }

    let mut session_direction: Option<String> = None;
    let mut sections: Vec<(String, u16, Vec<String>)> = Vec::new();
    let mut current_section: Option<(String, u16, Vec<String>)> = None;

    for raw_line in sdp.lines() {
        let line = raw_line.trim();
        if let Some(rest) = line.strip_prefix("m=") {
            if let Some(sec) = current_section.take() {
                sections.push(sec);
            }
            let mut parts = rest.split_whitespace();
            let media_type = parts.next().unwrap_or("").to_ascii_lowercase();
            let port = parts
                .next()
                .and_then(|p| p.split('/').next())
                .and_then(|p| p.parse::<u16>().ok())
                .unwrap_or(0);
            current_section = Some((media_type, port, Vec::new()));
        } else if let Some((_, _, ref mut lines)) = current_section {
            lines.push(line.to_string());
        } else if let Some(attr) = line.strip_prefix("a=") {
            if matches!(attr, "sendrecv" | "sendonly" | "recvonly" | "inactive") {
                session_direction = Some(attr.to_string());
            }
        }
    }
    if let Some(sec) = current_section.take() {
        sections.push(sec);
    }

    let mut video_receiving = false;
    let mut video_not_receiving: Option<String> = None;
    let mut video_refused = false;
    let mut video_codecs: Vec<String> = Vec::new();

    let mut audio_receiving = false;
    let mut audio_not_receiving: Option<String> = None;
    let mut audio_refused = false;
    let mut audio_codecs: Vec<String> = Vec::new();

    for (sec_idx, (media_type, port, lines)) in sections.into_iter().enumerate() {
        if media_type != "video" && media_type != "audio" {
            continue;
        }
        let has_bundle_only = lines.iter().any(|l| l == "a=bundle-only");
        if port == 0 && !has_bundle_only {
            if media_type == "video" {
                video_refused = true;
            } else {
                audio_refused = true;
            }
            continue;
        }

        let sec_dir = lines
            .iter()
            .find_map(|l| {
                let a = l.strip_prefix("a=")?;
                if matches!(a, "sendrecv" | "sendonly" | "recvonly" | "inactive") {
                    Some(a.to_string())
                } else {
                    None
                }
            })
            .or_else(|| session_direction.clone())
            .unwrap_or_else(|| "sendrecv".to_string());

        if media_type == "audio" && (sec_dir == "sendrecv" || sec_dir == "sendonly") {
            sending_audio_sections.push(SendingAudioSection {
                index: sec_idx,
                direction: sec_dir.clone(),
            });
        }

        if sec_dir == "sendonly" || sec_dir == "inactive" {
            if media_type == "video" && video_not_receiving.is_none() {
                video_not_receiving = Some(sec_dir);
            } else if media_type == "audio" && audio_not_receiving.is_none() {
                audio_not_receiving = Some(sec_dir);
            }
            continue;
        }

        let mut rtp_codecs: BTreeMap<u16, String> = BTreeMap::new();
        let mut fmtp_lines: Vec<(u16, String)> = Vec::new();

        for l in &lines {
            if let Some(rtpmap) = l.strip_prefix("a=rtpmap:") {
                if let Some((pt_str, codec_rest)) = rtpmap.split_once(char::is_whitespace) {
                    if let Ok(pt) = pt_str.trim().parse::<u16>() {
                        let codec_name = codec_rest
                            .trim()
                            .split('/')
                            .next()
                            .unwrap_or("")
                            .to_ascii_uppercase();
                        if !codec_name.is_empty() {
                            rtp_codecs.insert(pt, codec_name);
                        }
                    }
                }
            } else if let Some(fmtp) = l.strip_prefix("a=fmtp:") {
                if let Some((pt_str, config)) = fmtp.split_once(char::is_whitespace) {
                    if let Ok(pt) = pt_str.trim().parse::<u16>() {
                        fmtp_lines.push((pt, config.trim().to_string()));
                    }
                }
            }
        }

        if media_type == "video" {
            video_receiving = true;
            for codec in rtp_codecs.values() {
                if !video_codecs.contains(codec) {
                    video_codecs.push(codec.clone());
                }
            }
            for (pt, config) in fmtp_lines {
                let Some(codec) = rtp_codecs.get(&pt).cloned() else {
                    continue;
                };
                let is_h265 = codec == "H265" || codec == "HEVC";
                let normalized_codec = if is_h265 {
                    "H265".to_string()
                } else {
                    codec.clone()
                };

                let base_limits = if normalized_codec == "H264" {
                    if let Some(plid) = extract_fmtp_param(&config, "profile-level-id") {
                        let Some(lim) = h264_profile_level_id_limits(plid) else {
                            unreadable_ceiling_codecs.insert(normalized_codec);
                            continue;
                        };
                        Some(lim)
                    } else {
                        None
                    }
                } else if normalized_codec == "H265" {
                    if let Some(lid) = extract_fmtp_param(&config, "level-id") {
                        let Some(lim) = h265_level_id_limits(lid) else {
                            unreadable_ceiling_codecs.insert(normalized_codec);
                            continue;
                        };
                        Some(lim)
                    } else {
                        None
                    }
                } else {
                    None
                };

                let (fs_key, sr_key, fr_key, px_unit, fr_div) = if normalized_codec == "H265" {
                    ("max-lps", "max-lsr", "max-fps", 1u64, 100.0f64)
                } else {
                    (
                        "max-fs",
                        "max-mbps",
                        "max-fr",
                        PIXELS_PER_MACROBLOCK,
                        1.0f64,
                    )
                };

                let mut parse_err = false;
                let mut parse_opt_u64 = |key: &str| -> Option<u64> {
                    let raw = extract_fmtp_param(&config, key)?;
                    if let Ok(v) = raw.parse::<u64>() {
                        Some(v)
                    } else {
                        parse_err = true;
                        None
                    }
                };

                let fs_val = parse_opt_u64(fs_key);
                let sr_val = parse_opt_u64(sr_key);
                let fr_val = parse_opt_u64(fr_key);
                let br_val = parse_opt_u64("max-br");

                if parse_err {
                    unreadable_ceiling_codecs.insert(normalized_codec);
                    continue;
                }

                let max_pixels = fs_val
                    .map(|v| v.saturating_mul(px_unit))
                    .or_else(|| base_limits.and_then(|l| l.max_pixels));
                let max_pixels_per_second = sr_val
                    .map(|v| v.saturating_mul(px_unit))
                    .or_else(|| base_limits.and_then(|l| l.max_pixels_per_second));
                let max_frame_rate = fr_val.map(|v| (v as f64) / fr_div);
                let max_bit_rate = br_val
                    .and_then(|v| u32::try_from(v.saturating_mul(1000)).ok())
                    .or_else(|| base_limits.and_then(|l| l.max_bit_rate));

                tighten_codec_limits(
                    &mut limits_by_codec,
                    &normalized_codec,
                    CodecLevelLimits {
                        max_pixels,
                        max_pixels_per_second,
                        max_frame_rate,
                        max_bit_rate,
                    },
                );
            }
        } else {
            audio_receiving = true;
            for codec in rtp_codecs.values() {
                if !audio_codecs.contains(codec) {
                    audio_codecs.push(codec.clone());
                }
            }
        }
    }

    let build_disposition = |receiving: bool,
                             not_receiving: Option<String>,
                             refused: bool,
                             codecs: Vec<String>|
     -> MediaDisposition {
        if receiving {
            MediaDisposition::Receiving {
                codecs: if codecs.is_empty() {
                    None
                } else {
                    Some(codecs)
                },
            }
        } else if let Some(direction) = not_receiving {
            MediaDisposition::NotReceiving { direction }
        } else if refused {
            MediaDisposition::Refused
        } else {
            MediaDisposition::Absent
        }
    };

    SdpVideoConstraints {
        video: build_disposition(
            video_receiving,
            video_not_receiving,
            video_refused,
            video_codecs,
        ),
        audio: build_disposition(
            audio_receiving,
            audio_not_receiving,
            audio_refused,
            audio_codecs,
        ),
        sending_audio_sections,
        limits_by_codec,
        unreadable_ceiling_codecs,
    }
}

/// Rewrite sending audio sections (`sendrecv` -> `recvonly`, `sendonly` -> `inactive`) when `talkback` is false.
#[must_use]
pub fn without_talkback(sdp: &str, sections: &[SendingAudioSection]) -> String {
    if sections.is_empty() {
        return sdp.to_string();
    }
    let target_map: BTreeMap<usize, &'static str> = sections
        .iter()
        .map(|s| {
            let new_dir = if s.direction == "sendonly" {
                "inactive"
            } else {
                "recvonly"
            };
            (s.index, new_dir)
        })
        .collect();

    let eol = if sdp.contains("\r\n") { "\r\n" } else { "\n" };
    let mut lines: Vec<String> = sdp.lines().map(str::to_string).collect();
    let trailing_newline = sdp.ends_with('\n');

    let mut m_indices = Vec::new();
    for (idx, line) in lines.iter().enumerate() {
        if line.starts_with("m=") {
            m_indices.push(idx);
        }
    }

    for (&sec_idx, &new_dir) in target_map.iter().rev() {
        let Some(&start) = m_indices.get(sec_idx) else {
            continue;
        };
        let end = m_indices.get(sec_idx + 1).copied().unwrap_or(lines.len());
        let mut replaced = false;
        for line in &mut lines[start..end] {
            if matches!(
                line.trim(),
                "a=sendrecv" | "a=sendonly" | "a=recvonly" | "a=inactive"
            ) {
                *line = format!("a={new_dir}");
                replaced = true;
            }
        }
        if !replaced {
            lines.insert(end, format!("a={new_dir}"));
        }
    }

    let mut out = lines.join(eol);
    if trailing_newline {
        out.push_str(eol);
    }
    out
}

/// Narrow each media section's direction in `answer` to what the corresponding section in `offer`
/// allows per RFC 3264 Section 6.1, returning `(rewritten_sdp, corrected_section_indices)`.
#[must_use]
pub fn answer_within_offered_directions(answer: &str, offer: &str) -> (String, Vec<usize>) {
    let parse_directions = |sdp_text: &str| -> Vec<String> {
        let mut session_dir: Option<String> = None;
        let mut sec_dirs = Vec::new();
        let mut current: Option<Option<String>> = None;
        for raw_line in sdp_text.lines() {
            let line = raw_line.trim();
            if line.starts_with("m=") {
                if let Some(sec) = current.take() {
                    sec_dirs.push(
                        sec.or_else(|| session_dir.clone())
                            .unwrap_or_else(|| "sendrecv".to_string()),
                    );
                }
                current = Some(None);
            } else if let Some(attr) = line.strip_prefix("a=") {
                if matches!(attr, "sendrecv" | "sendonly" | "recvonly" | "inactive") {
                    if let Some(ref mut sec) = current {
                        if sec.is_none() {
                            *sec = Some(attr.to_string());
                        }
                    } else {
                        session_dir = Some(attr.to_string());
                    }
                }
            }
        }
        if let Some(sec) = current.take() {
            sec_dirs.push(
                sec.or(session_dir)
                    .unwrap_or_else(|| "sendrecv".to_string()),
            );
        }
        sec_dirs
    };

    let offered_dirs = parse_directions(offer);
    let answered_dirs = parse_directions(answer);

    let sends = |d: &str| d == "sendrecv" || d == "sendonly";
    let receives = |d: &str| d == "sendrecv" || d == "recvonly";

    let mut narrowed_map: BTreeMap<usize, &'static str> = BTreeMap::new();
    let mut corrected = Vec::new();

    for (idx, ans_dir) in answered_dirs.iter().enumerate() {
        let Some(off_dir) = offered_dirs.get(idx) else {
            continue;
        };
        let can_send = sends(ans_dir) && receives(off_dir);
        let can_recv = receives(ans_dir) && sends(off_dir);
        let allowed = match (can_send, can_recv) {
            (true, true) => "sendrecv",
            (true, false) => "sendonly",
            (false, true) => "recvonly",
            (false, false) => "inactive",
        };
        if allowed != ans_dir {
            narrowed_map.insert(idx, allowed);
            corrected.push(idx);
        }
    }

    if narrowed_map.is_empty() {
        return (answer.to_string(), corrected);
    }

    let eol = if answer.contains("\r\n") {
        "\r\n"
    } else {
        "\n"
    };
    let mut lines: Vec<String> = answer.lines().map(str::to_string).collect();
    let trailing_newline = answer.ends_with('\n');
    let mut m_indices = Vec::new();
    for (idx, line) in lines.iter().enumerate() {
        if line.starts_with("m=") {
            m_indices.push(idx);
        }
    }
    for (&sec_idx, &new_dir) in narrowed_map.iter().rev() {
        let Some(&start) = m_indices.get(sec_idx) else {
            continue;
        };
        let end = m_indices.get(sec_idx + 1).copied().unwrap_or(lines.len());
        let mut replaced = false;
        for line in &mut lines[start..end] {
            if matches!(
                line.trim(),
                "a=sendrecv" | "a=sendonly" | "a=recvonly" | "a=inactive"
            ) {
                *line = format!("a={new_dir}");
                replaced = true;
            }
        }
        if !replaced {
            lines.insert(end, format!("a={new_dir}"));
        }
    }
    let mut out = lines.join(eol);
    if trailing_newline {
        out.push_str(eol);
    }
    (out, corrected)
}

/// Rate-distortion trade-off point reported by `CameraAVStreamManagement`.
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(deny_unknown_fields)]
pub struct CameraRateDistortionPoint {
    pub codec: u8,
    pub resolution: CameraResolution,
    pub min_bit_rate: u32,
}

/// Wire representation of [`CameraRateDistortionPoint`].
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(deny_unknown_fields)]
pub struct CameraRateDistortionPointWire {
    pub codec: String,
    pub resolution: CameraResolution,
    pub min_bit_rate: u32,
}

/// Snapshot capability entry reported by `CameraAVStreamManagement`.
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(deny_unknown_fields)]
pub struct CameraSnapshotCapability {
    pub resolution: CameraResolution,
    pub max_frame_rate: u16,
    pub image_codec: u8,
    pub requires_encoded_pixels: bool,
    pub requires_hardware_encoder: bool,
}

/// Wire representation of [`CameraSnapshotCapability`].
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(deny_unknown_fields)]
pub struct CameraSnapshotCapabilityWire {
    pub resolution: CameraResolution,
    pub max_frame_rate: u16,
    pub image_codec: String,
    pub requires_encoded_pixels: bool,
    pub requires_hardware_encoder: bool,
}

/// Allocated video stream on a camera endpoint.
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct AllocatedVideoStream {
    pub video_stream_id: u16,
    pub stream_usage: u8,
    pub video_codec: u8,
    pub min_resolution: CameraResolution,
    pub max_resolution: CameraResolution,
    pub min_frame_rate: u16,
    pub max_frame_rate: u16,
    pub min_bit_rate: u32,
    pub max_bit_rate: u32,
    pub key_frame_interval: u32,
    pub reference_count: u16,
    pub watermark_enabled: Option<bool>,
    pub osd_enabled: Option<bool>,
}

/// Wire representation of [`AllocatedVideoStream`].
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(deny_unknown_fields)]
pub struct CameraAllocatedVideoStreamWire {
    pub video_stream_id: u16,
    pub stream_usage: String,
    pub video_codec: String,
    pub min_resolution: CameraResolution,
    pub max_resolution: CameraResolution,
    pub min_frame_rate: u16,
    pub max_frame_rate: u16,
    pub min_bit_rate: u32,
    pub max_bit_rate: u32,
    pub reference_count: u16,
    pub allocated_by_server: bool,
    pub watermark_enabled: bool,
    pub osd_enabled: bool,
}

/// Allocated audio stream on a camera endpoint.
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct AllocatedAudioStream {
    pub audio_stream_id: u16,
    pub stream_usage: u8,
    pub audio_codec: u8,
    pub channel_count: u8,
    pub sample_rate: u32,
    pub bit_rate: u32,
    pub bit_depth: u8,
    pub reference_count: u16,
}

/// Wire representation of [`AllocatedAudioStream`].
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(deny_unknown_fields)]
pub struct CameraAllocatedAudioStreamWire {
    pub audio_stream_id: u16,
    pub stream_usage: String,
    pub audio_codec: String,
    pub channel_count: u8,
    pub sample_rate: u32,
    pub bit_rate: u32,
    pub bit_depth: u8,
    pub reference_count: u16,
    pub allocated_by_server: bool,
}

/// Allocated snapshot stream on a camera endpoint.
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct AllocatedSnapshotStream {
    pub snapshot_stream_id: u16,
    pub image_codec: u8,
    pub frame_rate: u16,
    pub min_resolution: CameraResolution,
    pub max_resolution: CameraResolution,
    pub quality: u8,
    pub reference_count: u16,
    pub encoded_pixels: bool,
    pub hardware_encoder: bool,
    pub watermark_enabled: Option<bool>,
    pub osd_enabled: Option<bool>,
}

/// Wire representation of [`AllocatedSnapshotStream`].
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(deny_unknown_fields)]
pub struct CameraAllocatedSnapshotStreamWire {
    pub snapshot_stream_id: u16,
    pub image_codec: String,
    pub min_resolution: CameraResolution,
    pub max_resolution: CameraResolution,
    pub reference_count: u16,
    pub allocated_by_server: bool,
    pub frame_rate: u16,
    pub encoded_pixels: bool,
    pub hardware_encoder: bool,
    pub watermark_enabled: bool,
    pub osd_enabled: bool,
}

/// Active WebRTC session entry from `WebRTCTransportProvider::CurrentSessions` (`0x0553`).
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct DeviceWebRtcSession {
    pub webrtc_session_id: u16,
    pub peer_node_id: u64,
    pub peer_endpoint_id: u16,
    pub stream_usage: u8,
    pub video_stream_ids: Vec<u16>,
    pub audio_stream_ids: Vec<u16>,
    pub established_by_this_server: bool,
}

/// Wire representation of [`DeviceWebRtcSession`].
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(deny_unknown_fields)]
pub struct CameraWebRtcSessionWire {
    pub webrtc_session_id: u16,
    pub peer_node_id: u64,
    pub peer_endpoint_id: u16,
    pub stream_usage: String,
    pub video_stream_ids: Vec<u16>,
    pub audio_stream_ids: Vec<u16>,
    pub established_by_this_server: bool,
}

/// Feature flags advertised by `CameraAVStreamManagement` (`FeatureMap`).
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct CameraFeatures {
    pub audio: bool,
    pub video: bool,
    pub snapshot: bool,
    pub privacy: bool,
    pub speaker: bool,
    pub image_control: bool,
    pub watermark: bool,
    pub on_screen_display: bool,
    pub local_storage: bool,
    pub high_dynamic_range: bool,
    pub night_vision: bool,
}

impl CameraFeatures {
    /// Decode a 32-bit `CameraAVStreamManagement` `FeatureMap` integer.
    #[must_use]
    pub const fn from_feature_map(bits: u32) -> Self {
        Self {
            audio: (bits & (1 << 0)) != 0,
            video: (bits & (1 << 1)) != 0,
            snapshot: (bits & (1 << 2)) != 0,
            privacy: (bits & (1 << 3)) != 0,
            speaker: (bits & (1 << 4)) != 0,
            image_control: (bits & (1 << 5)) != 0,
            watermark: (bits & (1 << 6)) != 0,
            on_screen_display: (bits & (1 << 7)) != 0,
            local_storage: (bits & (1 << 8)) != 0,
            high_dynamic_range: (bits & (1 << 9)) != 0,
            night_vision: (bits & (1 << 10)) != 0,
        }
    }

    /// Return `true` if any mandatory media feature (`audio`, `video`, or `snapshot`) is stated.
    #[must_use]
    pub const fn is_stated(self) -> bool {
        self.audio || self.video || self.snapshot
    }

    /// Return the ordered list of advertised spec feature names when [`Self::is_stated`] is `true`.
    #[must_use]
    pub fn stated_feature_names(self) -> Option<Vec<String>> {
        if !self.is_stated() {
            return None;
        }
        let mut names = Vec::new();
        for (flag, name) in [
            (self.audio, "Audio"),
            (self.video, "Video"),
            (self.snapshot, "Snapshot"),
            (self.privacy, "Privacy"),
            (self.speaker, "Speaker"),
            (self.image_control, "ImageControl"),
            (self.watermark, "Watermark"),
            (self.on_screen_display, "OnScreenDisplay"),
            (self.local_storage, "LocalStorage"),
            (self.high_dynamic_range, "HighDynamicRange"),
            (self.night_vision, "NightVision"),
        ] {
            if flag {
                names.push(name.to_string());
            }
        }
        Some(names)
    }
}

/// Privacy state attributes from `CameraAVStreamManagement`.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(deny_unknown_fields)]
pub struct CameraPrivacyState {
    #[serde(skip_serializing_if = "Option::is_none")]
    pub soft_recording_mode_enabled: Option<bool>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub soft_livestream_mode_enabled: Option<bool>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub hard_mode_on: Option<bool>,
}

impl CameraPrivacyState {
    /// Return active privacy mode wire names blocking a stream with `stream_usage`.
    #[must_use]
    pub fn active_session_modes(&self, stream_usage: u8) -> Vec<String> {
        let mut modes = Vec::new();
        if self.hard_mode_on == Some(true) {
            modes.push("hard_mode_on".to_string());
        }
        if self.soft_livestream_mode_enabled == Some(true) && stream_usage == STREAM_USAGE_LIVE_VIEW
        {
            modes.push("soft_livestream_mode_enabled".to_string());
        }
        if self.soft_recording_mode_enabled == Some(true)
            && (stream_usage == STREAM_USAGE_RECORDING || stream_usage == STREAM_USAGE_ANALYSIS)
        {
            modes.push("soft_recording_mode_enabled".to_string());
        }
        modes
    }

    /// Return active privacy mode wire names blocking `CaptureSnapshot`.
    #[must_use]
    pub fn active_snapshot_modes(&self) -> Vec<String> {
        let mut modes = Vec::new();
        if self.hard_mode_on == Some(true) {
            modes.push("hard_mode_on".to_string());
        }
        if self.soft_livestream_mode_enabled == Some(true) {
            modes.push("soft_livestream_mode_enabled".to_string());
        }
        modes
    }
}

/// Microphone capabilities from `CameraAVStreamManagement`.
#[derive(Debug, Clone, Default, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct CameraMicrophoneCapabilities {
    pub supported_codecs: Vec<u8>,
    pub max_number_of_channels: u8,
    pub supported_sample_rates: Vec<u32>,
    pub supported_bit_depths: Vec<u8>,
}

/// Complete camera state read from `CameraAVStreamManagement` (`0x0551`) on an endpoint.
#[derive(Debug, Clone, Default, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct CameraEndpointState {
    pub features: CameraFeatures,
    pub privacy: CameraPrivacyState,
    pub max_concurrent_encoders: Option<u32>,
    pub max_encoded_pixel_rate: Option<u64>,
    pub max_network_bandwidth: Option<u32>,
    pub sensor_resolution: Option<CameraResolution>,
    pub max_fps: Option<u16>,
    pub max_hdr_fps: Option<u16>,
    pub min_viewport_resolution: Option<CameraResolution>,
    pub rate_distortion_trade_off_points: Vec<CameraRateDistortionPoint>,
    pub snapshot_capabilities: Vec<CameraSnapshotCapability>,
    pub supported_stream_usages: Vec<u8>,
    pub stream_usage_priorities: Vec<u8>,
    pub allocated_video_streams: Vec<AllocatedVideoStream>,
    pub allocated_audio_streams: Vec<AllocatedAudioStream>,
    pub allocated_snapshot_streams: Vec<AllocatedSnapshotStream>,
    pub microphone_capabilities: Option<CameraMicrophoneCapabilities>,
    pub two_way_talk_support: Option<u8>,
    pub webrtc_provider_cluster_revision: Option<u16>,
}

/// Wire response for `camera_get_capabilities`.
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(deny_unknown_fields)]
pub struct CameraCapabilitiesResult {
    #[serde(skip_serializing_if = "Option::is_none")]
    pub features: Option<Vec<String>>,
    pub privacy: CameraPrivacyState,
    pub video: CameraVideoCapabilitiesWire,
    pub audio: CameraAudioCapabilitiesWire,
    pub snapshot: CameraSnapshotCapabilitiesWire,
    pub limits: CameraLimitsWire,
    pub allocated: CameraAllocatedStreamsWire,
    pub sessions: Vec<CameraWebRtcSessionWire>,
}

/// Video section in [`CameraCapabilitiesResult`].
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(deny_unknown_fields)]
pub struct CameraVideoCapabilitiesWire {
    #[serde(skip_serializing_if = "Option::is_none")]
    pub sensor: Option<CameraResolution>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub min_viewport: Option<CameraResolution>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub max_fps: Option<u16>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub max_hdr_fps: Option<u16>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub hdr_capable: Option<bool>,
    pub rate_distortion_points: Vec<CameraRateDistortionPointWire>,
    pub codecs: Vec<String>,
}

/// Audio section in [`CameraCapabilitiesResult`].
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(deny_unknown_fields)]
pub struct CameraAudioCapabilitiesWire {
    pub codecs: Vec<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub channels: Option<u8>,
    pub sample_rates: Vec<u32>,
    pub bit_depths: Vec<u8>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub two_way_talk_support: Option<String>,
}

/// Snapshot section in [`CameraCapabilitiesResult`].
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(deny_unknown_fields)]
pub struct CameraSnapshotCapabilitiesWire {
    pub capabilities: Vec<CameraSnapshotCapabilityWire>,
}

/// Resource limits section in [`CameraCapabilitiesResult`].
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(deny_unknown_fields)]
pub struct CameraLimitsWire {
    #[serde(skip_serializing_if = "Option::is_none")]
    pub max_encoded_pixel_rate: Option<u64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub max_concurrent_encoders: Option<u32>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub max_network_bandwidth: Option<u32>,
    pub supported_stream_usages: Vec<String>,
    pub stream_usage_priorities: Vec<String>,
}

/// Allocated streams section in [`CameraCapabilitiesResult`].
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(deny_unknown_fields)]
pub struct CameraAllocatedStreamsWire {
    pub video: Vec<CameraAllocatedVideoStreamWire>,
    pub audio: Vec<CameraAllocatedAudioStreamWire>,
    pub snapshot: Vec<CameraAllocatedSnapshotStreamWire>,
}

/// Caller hints for the video track in `camera_start_stream`.
#[derive(Debug, Clone, Default, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(deny_unknown_fields)]
pub struct CameraVideoHints {
    #[serde(skip_serializing_if = "Option::is_none")]
    pub codecs: Option<Vec<String>>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub min_resolution: Option<CameraResolution>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub max_resolution: Option<CameraResolution>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub min_frame_rate: Option<u16>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub max_frame_rate: Option<u16>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub min_bit_rate: Option<u32>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub max_bit_rate: Option<u32>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub watermark_enabled: Option<bool>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub osd_enabled: Option<bool>,
}

/// Caller hints for the audio track in `camera_start_stream`.
#[derive(Debug, Clone, Default, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(deny_unknown_fields)]
pub struct CameraAudioHints {
    #[serde(skip_serializing_if = "Option::is_none")]
    pub codecs: Option<Vec<String>>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub channel_count: Option<u8>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub sample_rate: Option<u32>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub bit_rate: Option<u32>,
}

/// Track preference (`Demanded(hints)`, `Declined` for `false`, or `Deferred` when omitted).
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub enum CameraTrackOption<H> {
    #[default]
    Deferred,
    Declined,
    Demanded(H),
}

/// ICE server entry (`ICEServerStruct`).
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(deny_unknown_fields)]
pub struct CameraIceServer {
    pub urls: Vec<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub username: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub credential: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub caid: Option<u16>,
}

/// ICE candidate entry (`ICECandidateStruct`).
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(deny_unknown_fields)]
pub struct WebRtcIceCandidate {
    pub candidate: String,
    #[serde(
        rename = "sdpMid",
        alias = "sdp_mid",
        skip_serializing_if = "Option::is_none"
    )]
    pub sdp_mid: Option<String>,
    #[serde(
        rename = "sdpMLineIndex",
        alias = "sdp_m_line_index",
        skip_serializing_if = "Option::is_none"
    )]
    pub sdp_m_line_index: Option<u16>,
}

impl WebRtcIceCandidate {
    /// Compute the estimated Matter TLV byte footprint of this candidate (`16 + candidate.len() + sdp_mid.len()`).
    #[must_use]
    pub fn estimated_tlv_bytes(&self) -> usize {
        ICE_CANDIDATE_FRAMING_BYTES
            + self.candidate.len()
            + self.sdp_mid.as_ref().map_or(0, String::len)
    }
}

/// Request arguments for `camera_start_stream`.
#[derive(Debug, Clone, Default)]
pub struct CameraStartStreamRequest {
    pub node_id: u64,
    pub endpoint_id: u16,
    pub connection_id: String,
    pub stream_usage: String,
    pub sdp: Option<String>,
    pub video: CameraTrackOption<CameraVideoHints>,
    pub audio: CameraTrackOption<CameraAudioHints>,
    pub ice_servers: Option<Vec<CameraIceServer>>,
    pub ice_transport_policy: Option<String>,
    pub metadata_enabled: Option<bool>,
    pub allow_eviction: Option<bool>,
    pub talkback: Option<bool>,
    pub client_session_key: Option<String>,
}

/// Min/max range pair in [`CameraStartStreamVideoResult`].
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(deny_unknown_fields)]
pub struct CameraRangePair<T> {
    pub min: T,
    pub max: T,
}

/// Narrowing applied by the encoder pixel-rate budget before asking the camera.
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(deny_unknown_fields)]
pub struct VideoBudgetNarrowing {
    #[serde(skip_serializing_if = "Option::is_none")]
    pub max_frame_rate: Option<u16>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub max_resolution: Option<CameraResolution>,
}

/// Resolved video stream details in [`CameraStartStreamResult`].
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(deny_unknown_fields)]
pub struct CameraStartStreamVideoResult {
    pub stream_id: u16,
    pub codec: String,
    pub resolution: CameraRangePair<CameraResolution>,
    pub frame_rate: CameraRangePair<u16>,
    pub bit_rate: CameraRangePair<u32>,
    pub provenance: String,
    pub watermark_enabled: bool,
    pub osd_enabled: bool,
    pub degraded: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub evicted_stream_ids: Option<Vec<u16>>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub narrowed_by_encoder_budget: Option<VideoBudgetNarrowing>,
}

/// Resolved audio stream details in [`CameraStartStreamResult`].
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(deny_unknown_fields)]
pub struct CameraStartStreamAudioResult {
    pub stream_id: u16,
    pub codec: String,
    pub channel_count: u8,
    pub sample_rate: u32,
    pub bit_rate: u32,
    pub bit_depth: u8,
    pub provenance: String,
}

/// Response returned by `camera_start_stream`.
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(deny_unknown_fields)]
pub struct CameraStartStreamResult {
    pub webrtc_session_id: u16,
    pub mode: String,
    pub video: Option<CameraStartStreamVideoResult>,
    pub audio: Option<CameraStartStreamAudioResult>,
    pub talkback: bool,
}

/// Response returned by `camera_stop_stream`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(deny_unknown_fields)]
pub struct CameraStopStreamResult {
    pub ended: bool,
}

/// Request arguments for `camera_snapshot`.
#[derive(Debug, Clone, Default)]
pub struct CameraSnapshotRequest {
    pub node_id: u64,
    pub endpoint_id: u16,
    pub max_resolution: Option<CameraResolution>,
    pub resolution: Option<CameraResolutionTarget>,
    pub codec: Option<String>,
    pub watermark_enabled: Option<bool>,
    pub osd_enabled: Option<bool>,
}

/// Response returned by `camera_snapshot`.
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(deny_unknown_fields)]
pub struct CameraSnapshotResult {
    pub data: String,
    pub codec: String,
    pub resolution: CameraResolution,
    pub degraded: bool,
    pub stream_id: u16,
    pub provenance: String,
}

/// Event notifications emitted by [`CameraStreamSessionManager`].
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(tag = "event", content = "data")]
pub enum CameraEventNotification {
    #[serde(rename = "webrtc_callback")]
    WebRtcCallback(WebRtcCallbackData),
    #[serde(rename = "camera_session_ended")]
    CameraSessionEnded(CameraSessionEndedData),
    #[serde(rename = "camera_stream_evicted")]
    CameraStreamEvicted(CameraStreamEvictedData),
}

/// Payload for `webrtc_callback` Event Notifications.
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct WebRtcCallbackData {
    pub webrtc_session_id: u16,
    pub node_id: u64,
    pub endpoint_id: u16,
    pub fabric_index: u8,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub client_session_key: Option<String>,
    pub event_type: String,
    pub data: Option<serde_json::Value>,
}

/// Payload for `camera_session_ended` Event Notifications.
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(deny_unknown_fields)]
pub struct CameraSessionEndedData {
    pub node_id: u64,
    pub endpoint_id: u16,
    pub webrtc_session_id: u16,
    pub cause: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub reason: Option<u8>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub client_session_key: Option<String>,
}

/// Payload for `camera_stream_evicted` Event Notifications.
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(deny_unknown_fields)]
pub struct CameraStreamEvictedData {
    pub node_id: u64,
    pub endpoint_id: u16,
    pub kind: String,
    pub stream_id: u16,
}

/// Reference to an active or starting WebRTC session (either by `webrtc_session_id` or `client_session_key`).
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum CameraSessionReference {
    SessionId(u16),
    ClientKey(String),
}

impl CameraSessionReference {
    /// Parse from optional `webrtc_session_id` and `client_session_key`, requiring exactly one.
    pub fn parse(
        command: &str,
        webrtc_session_id: Option<u16>,
        client_session_key: Option<String>,
    ) -> Result<Self, CameraStreamError> {
        match (webrtc_session_id, client_session_key) {
            (Some(_), Some(_)) | (None, None) => Err(CameraStreamError::InvalidArguments(format!(
                "{command} requires exactly one of webrtc_session_id and client_session_key"
            ))),
            (Some(id), None) => Ok(Self::SessionId(id)),
            (None, Some(key)) => {
                if key.is_empty() || key.len() > CLIENT_SESSION_KEY_MAX_LENGTH {
                    return Err(CameraStreamError::InvalidArguments(format!(
                        "{command} client_session_key must be between 1 and {CLIENT_SESSION_KEY_MAX_LENGTH} characters"
                    )));
                }
                Ok(Self::ClientKey(key))
            }
        }
    }
}

/// Normalize a field key by stripping non-alphanumeric characters and ASCII-lowercasing
/// (so `webrtc_session_id` matches `webRtcSessionId` and `sdp_m_line_index` matches `sdpMLineIndex`).
#[must_use]
pub fn canonical_key(key: &str) -> String {
    key.chars()
        .filter(char::is_ascii_alphanumeric)
        .map(|c| c.to_ascii_lowercase())
        .collect()
}

/// Reconcile `videoStreams`/`audioStreams` vs deprecated `videoStreamId`/`audioStreamId`
/// based on `WebRTCTransportProvider` `cluster_revision`.
///
/// - Rejects payloads that specify both a stream list and a singular stream ID.
/// - Rejects empty stream lists.
/// - When `cluster_revision < Some(2)` (or `None`), rewrites 1-element `videoStreams`/`audioStreams`
///   into `videoStreamId`/`audioStreamId` and rejects multi-element lists.
pub fn select_webrtc_stream_fields(
    fields: &mut serde_json::Map<String, serde_json::Value>,
    cluster_revision: Option<u16>,
) -> Result<(), CameraStreamError> {
    let has_list = fields.contains_key("videoStreams") || fields.contains_key("audioStreams");
    let has_singular = fields.contains_key("videoStreamId") || fields.contains_key("audioStreamId");
    if has_list && has_singular {
        return Err(CameraStreamError::InvalidArguments(
            "videoStreams/audioStreams cannot be sent together with videoStreamId/audioStreamId"
                .to_string(),
        ));
    }

    for (list_key, kind) in [("videoStreams", "video"), ("audioStreams", "audio")] {
        if let Some(val) = fields.get(list_key) {
            let Some(arr) = val.as_array() else {
                return Err(CameraStreamError::InvalidArguments(format!(
                    "{list_key} must be an array of stream ids"
                )));
            };
            if arr.is_empty() {
                return Err(CameraStreamError::InvalidArguments(format!(
                    "{list_key} names no stream. Leave it out to ask for no {kind} stream."
                )));
            }
            for (idx, item) in arr.iter().enumerate() {
                let valid = item.as_u64().is_some_and(|u| u <= u64::from(u16::MAX));
                if !valid {
                    return Err(CameraStreamError::InvalidArguments(format!(
                        "{list_key}[{idx}] must be a uint16 stream id"
                    )));
                }
            }
        }
    }

    if cluster_revision.is_some_and(|rev| rev >= 2) {
        return Ok(());
    }

    for (list_key, singular_key, kind) in [
        ("videoStreams", "videoStreamId", "video"),
        ("audioStreams", "audioStreamId", "audio"),
    ] {
        if let Some(val) = fields.get(list_key) {
            if let Some(arr) = val.as_array() {
                if arr.len() > 1 {
                    return Err(CameraStreamError::InvalidArguments(format!(
                        "{list_key} names {} streams, but camera cluster revision < 2 supports at most one {kind} stream",
                        arr.len()
                    )));
                }
            }
        }
        if let Some(val) = fields.remove(list_key) {
            if let Some(first) = val.as_array().and_then(|a| a.first()).cloned() {
                fields.insert(singular_key.to_string(), first);
            }
        }
    }

    Ok(())
}

/// Normalize a `send_webrtc_provider_command` payload object using case/separator-insensitive keys,
/// dropping any caller-supplied `originatingEndpointId` so the server can inject its own.
pub fn normalize_webrtc_provider_payload(
    command_name: &str,
    payload: &serde_json::Value,
) -> Result<serde_json::Map<String, serde_json::Value>, CameraStreamError> {
    let Some(obj) = payload.as_object() else {
        return Err(CameraStreamError::InvalidArguments(format!(
            "{command_name} payload must be an object"
        )));
    };

    let (accepted_fields, mandatory_fields): (&[(&str, &str)], &[&str]) = match command_name {
        "ProvideOffer" => (
            &[
                ("webrtcsessionid", "webRtcSessionId"),
                ("sdp", "sdp"),
                ("streamusage", "streamUsage"),
                ("videostreamid", "videoStreamId"),
                ("audiostreamid", "audioStreamId"),
                ("videostreams", "videoStreams"),
                ("audiostreams", "audioStreams"),
                ("iceservers", "iceServers"),
                ("icetransportpolicy", "iceTransportPolicy"),
                ("metadataenabled", "metadataEnabled"),
            ],
            &["webRtcSessionId", "sdp"],
        ),
        "SolicitOffer" => (
            &[
                ("streamusage", "streamUsage"),
                ("videostreamid", "videoStreamId"),
                ("audiostreamid", "audioStreamId"),
                ("videostreams", "videoStreams"),
                ("audiostreams", "audioStreams"),
                ("iceservers", "iceServers"),
                ("icetransportpolicy", "iceTransportPolicy"),
                ("metadataenabled", "metadataEnabled"),
            ],
            &["streamUsage"],
        ),
        "ProvideAnswer" => (
            &[("webrtcsessionid", "webRtcSessionId"), ("sdp", "sdp")],
            &["webRtcSessionId", "sdp"],
        ),
        "ProvideIceCandidates" => (
            &[
                ("webrtcsessionid", "webRtcSessionId"),
                ("icecandidates", "iceCandidates"),
            ],
            &["webRtcSessionId", "iceCandidates"],
        ),
        other => {
            return Err(CameraStreamError::InvalidArguments(format!(
                "Unsupported WebRTC provider command: {other}"
            )));
        }
    };

    let mut out = serde_json::Map::new();
    let mut seen_canonical = BTreeSet::new();

    for (raw_key, val) in obj {
        let canon = canonical_key(raw_key);
        if canon == "originatingendpointid" {
            continue;
        }
        let Some(&(_, prop_name)) = accepted_fields.iter().find(|&&(k, _)| k == canon) else {
            return Err(CameraStreamError::InvalidArguments(format!(
                "unknown {command_name} payload key: {raw_key}"
            )));
        };
        if !seen_canonical.insert(canon) {
            return Err(CameraStreamError::InvalidArguments(format!(
                "{command_name} payload states {prop_name} twice"
            )));
        }
        if val.is_null()
            && prop_name != "webRtcSessionId"
            && prop_name != "videoStreamId"
            && prop_name != "audioStreamId"
        {
            if mandatory_fields.contains(&prop_name) {
                return Err(CameraStreamError::InvalidArguments(format!(
                    "{raw_key} must not be null"
                )));
            }
            continue;
        }
        out.insert(prop_name.to_string(), val.clone());
    }

    for &req in mandatory_fields {
        if !out.contains_key(req) {
            return Err(CameraStreamError::InvalidArguments(format!(
                "{command_name} payload requires {req}"
            )));
        }
    }

    Ok(out)
}

/// Split a sequence of [`WebRtcIceCandidate`]s into batches where each batch's estimated TLV size
/// fits within [`ICE_CANDIDATES_BYTE_BUDGET`] (`1104` bytes). A single candidate exceeding `1104`
/// bytes is placed in its own 1-element batch.
#[must_use]
pub fn batch_ice_candidates(candidates: &[WebRtcIceCandidate]) -> Vec<Vec<WebRtcIceCandidate>> {
    let mut batches: Vec<Vec<WebRtcIceCandidate>> = Vec::new();
    let mut current: Vec<WebRtcIceCandidate> = Vec::new();
    let mut current_bytes = 0usize;

    for candidate in candidates {
        let bytes = candidate.estimated_tlv_bytes();
        if !current.is_empty() && current_bytes + bytes > ICE_CANDIDATES_BYTE_BUDGET {
            batches.push(current);
            current = Vec::new();
            current_bytes = 0;
        }
        current.push(candidate.clone());
        current_bytes += bytes;
    }
    if !current.is_empty() {
        batches.push(current);
    }
    batches
}

struct HeldStartEntry {
    start_id: u64,
    node_id: u64,
    endpoint_id: u16,
    client_session_key: Option<String>,
    webrtc_session_id: Option<u16>,
    holding: bool,
    held_events: Vec<CameraEventNotification>,
    queued_candidates: Vec<WebRtcIceCandidate>,
}

/// Holds early `webrtc_callback` and `camera_session_ended` events for in-flight `camera_start_stream`
/// requests until the start response is sent, and queues up to `MAX_QUEUED_ICE_CANDIDATES = 64`
/// early ICE candidates by `client_session_key` to be flushed in `1104`-byte batches.
#[derive(Clone, Default)]
pub struct StartingSessionSignalling {
    inner: Arc<Mutex<Vec<HeldStartEntry>>>,
    next_id: Arc<Mutex<u64>>,
}

impl std::fmt::Debug for StartingSessionSignalling {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        let count = self.inner.lock().unwrap_or_else(|e| e.into_inner()).len();
        f.debug_struct("StartingSessionSignalling")
            .field("active_starts", &count)
            .finish()
    }
}

impl StartingSessionSignalling {
    /// Create a new [`StartingSessionSignalling`] coordinator.
    #[must_use]
    pub fn new() -> Self {
        Self::default()
    }

    /// Begin holding events and ICE candidates for an in-flight `camera_start_stream`.
    /// Returns a unique `start_id` handle.
    #[must_use]
    pub fn begin(&self, node_id: u64, endpoint_id: u16, client_session_key: Option<String>) -> u64 {
        let start_id = {
            let mut id_guard = self.next_id.lock().unwrap_or_else(|e| e.into_inner());
            *id_guard = id_guard.saturating_add(1);
            *id_guard
        };
        let mut guard = self.inner.lock().unwrap_or_else(|e| e.into_inner());
        guard.push(HeldStartEntry {
            start_id,
            node_id,
            endpoint_id,
            client_session_key,
            webrtc_session_id: None,
            holding: true,
            held_events: Vec::new(),
            queued_candidates: Vec::new(),
        });
        start_id
    }

    /// Bind the camera-assigned `webrtc_session_id` to `start_id` as soon as `ProvideOffer` / `SolicitOffer` returns.
    pub fn established(&self, start_id: u64, webrtc_session_id: u16) {
        let mut guard = self.inner.lock().unwrap_or_else(|e| e.into_inner());
        if let Some(entry) = guard.iter_mut().find(|e| e.start_id == start_id) {
            entry.webrtc_session_id = Some(webrtc_session_id);
        }
    }

    /// Attempt to hold an early [`CameraEventNotification`] (`webrtc_callback` or `camera_session_ended`).
    /// Returns `true` if the event belongs to an in-flight start and was buffered.
    pub fn hold_if_starting(
        &self,
        node_id: u64,
        endpoint_id: u16,
        webrtc_session_id: u16,
        event: &CameraEventNotification,
    ) -> bool {
        let mut guard = self.inner.lock().unwrap_or_else(|e| e.into_inner());
        for entry in guard.iter_mut() {
            if entry.holding
                && entry.node_id == node_id
                && entry.endpoint_id == endpoint_id
                && entry.webrtc_session_id == Some(webrtc_session_id)
            {
                entry.held_events.push(event.clone());
                return true;
            }
        }
        false
    }

    /// Queue early ICE candidates for an in-flight session identified by `client_session_key`.
    /// Returns:
    /// - `Ok(true)` if `client_session_key` matched a starting session and candidates were queued,
    /// - `Ok(false)` if no starting session matches `client_session_key`,
    /// - `Err(CameraStreamError::InvalidArguments)` if queuing would exceed `MAX_QUEUED_ICE_CANDIDATES` (`64`).
    pub fn queue_candidates(
        &self,
        node_id: u64,
        endpoint_id: u16,
        client_session_key: &str,
        candidates: &[WebRtcIceCandidate],
    ) -> Result<bool, CameraStreamError> {
        let mut guard = self.inner.lock().unwrap_or_else(|e| e.into_inner());
        let Some(entry) = guard.iter_mut().rev().find(|e| {
            e.node_id == node_id
                && e.endpoint_id == endpoint_id
                && e.client_session_key.as_deref() == Some(client_session_key)
        }) else {
            return Ok(false);
        };
        if entry.queued_candidates.len() + candidates.len() > MAX_QUEUED_ICE_CANDIDATES {
            return Err(CameraStreamError::InvalidArguments(format!(
                "client_session_key \"{client_session_key}\": at most {MAX_QUEUED_ICE_CANDIDATES} ICE candidates wait for a session that is still starting"
            )));
        }
        entry.queued_candidates.extend_from_slice(candidates);
        Ok(true)
    }

    /// Release `start_id` after the `camera_start_stream` response is sent, returning all held events
    /// in arrival order and all queued ICE candidates split into `1104`-byte batches.
    pub fn release(
        &self,
        start_id: u64,
    ) -> (
        Option<u16>,
        Vec<CameraEventNotification>,
        Vec<Vec<WebRtcIceCandidate>>,
    ) {
        let mut guard = self.inner.lock().unwrap_or_else(|e| e.into_inner());
        let Some(pos) = guard.iter().position(|e| e.start_id == start_id) else {
            return (None, Vec::new(), Vec::new());
        };
        let entry = guard.remove(pos);
        let batches = batch_ice_candidates(&entry.queued_candidates);
        (entry.webrtc_session_id, entry.held_events, batches)
    }

    /// Drop `start_id` on `camera_start_stream` failure, discarding any held events.
    pub fn drop_start(&self, start_id: u64) {
        let mut guard = self.inner.lock().unwrap_or_else(|e| e.into_inner());
        guard.retain(|e| e.start_id != start_id);
    }
}

/// Compute the aspect-ratio-fitted `RequestedResolution` (`CaptureSnapshot`) for `available` given `target`.
#[must_use]
pub fn requested_snapshot_resolution(
    available: CameraResolution,
    target: Option<CameraResolutionTarget>,
) -> CameraResolution {
    let Some(target) = target else {
        return available;
    };
    if available.width == 0 || available.height == 0 {
        return available;
    }
    let scale_w = target
        .width
        .map_or(1.0, |w| f64::from(w) / f64::from(available.width));
    let scale_h = target
        .height
        .map_or(1.0, |h| f64::from(h) / f64::from(available.height));
    let scale = 1.0_f64.min(scale_w).min(scale_h);
    let width = ((f64::from(available.width) * scale).round() as u16).max(1);
    let height = ((f64::from(available.height) * scale).round() as u16).max(1);
    CameraResolution { width, height }
}

fn scale_to_pixels(res: CameraResolution, max_pixels: u64) -> CameraResolution {
    if res.pixels() <= max_pixels || res.pixels() == 0 {
        return res;
    }
    let factor = ((max_pixels as f64) / (res.pixels() as f64)).sqrt();
    let even = |v: u16| -> u16 {
        let scaled = ((f64::from(v) * factor).floor() as u16) / 2 * 2;
        scaled.max(2)
    };
    CameraResolution {
        width: even(res.width),
        height: even(res.height),
    }
}

fn clamp_down(res: CameraResolution, ceiling: CameraResolution) -> CameraResolution {
    CameraResolution {
        width: res.width.min(ceiling.width),
        height: res.height.min(ceiling.height),
    }
}

fn clamp_up(res: CameraResolution, floor: CameraResolution) -> CameraResolution {
    CameraResolution {
        width: res.width.max(floor.width),
        height: res.height.max(floor.height),
    }
}

fn halve_resolution(res: CameraResolution, floor: CameraResolution) -> CameraResolution {
    clamp_up(scale_to_pixels(res, res.pixels() / 4), floor)
}

/// Parameters for `VideoStreamAllocate`.
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct VideoAllocateEnvelope {
    pub stream_usage: u8,
    pub video_codec: u8,
    pub min_frame_rate: u16,
    pub max_frame_rate: u16,
    pub min_resolution: CameraResolution,
    pub max_resolution: CameraResolution,
    pub min_bit_rate: u32,
    pub max_bit_rate: u32,
    pub key_frame_interval: u32,
    pub watermark_enabled: Option<bool>,
    pub osd_enabled: Option<bool>,
}

/// Parameters for `AudioStreamAllocate`.
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct AudioAllocateEnvelope {
    pub stream_usage: u8,
    pub audio_codec: u8,
    pub channel_count: u8,
    pub sample_rate: u32,
    pub bit_rate: u32,
    pub bit_depth: u8,
}

/// Parameters for `SnapshotStreamAllocate`.
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct SnapshotAllocateEnvelope {
    pub image_codec: u8,
    pub max_frame_rate: u16,
    pub min_resolution: CameraResolution,
    pub max_resolution: CameraResolution,
    pub quality: u8,
    pub watermark_enabled: Option<bool>,
    pub osd_enabled: Option<bool>,
}

/// Raw image response from `CaptureSnapshot`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CapturedSnapshotFrame {
    pub data: Vec<u8>,
    pub image_codec: u8,
    pub resolution: CameraResolution,
}

/// Trait abstracting device-side `CameraAVStreamManagement` (`0x0551`) and
/// `WebRTCTransportProvider` (`0x0553`) interactions.
pub trait CameraDeviceIo: Send + Sync + 'static {
    /// Return the missing camera cluster IDs (`1361`, `1363`) on `(node_id, endpoint_id)`,
    /// or `Err(CameraStreamError::NodeNotExists)` if `node_id` does not exist.
    fn missing_camera_clusters<'a>(
        &'a self,
        node_id: u64,
        endpoint_id: u16,
    ) -> BoxServiceFuture<'a, Result<Vec<u32>, CameraStreamError>>;

    /// Read the current [`CameraEndpointState`] from `CameraAVStreamManagement` (`0x0551`).
    fn read_camera_state<'a>(
        &'a self,
        node_id: u64,
        endpoint_id: u16,
    ) -> BoxServiceFuture<'a, Result<Option<CameraEndpointState>, CameraStreamError>>;

    /// Read `CurrentSessions` from `WebRTCTransportProvider` (`0x0553`).
    fn read_webrtc_sessions<'a>(
        &'a self,
        node_id: u64,
        endpoint_id: u16,
    ) -> BoxServiceFuture<'a, Result<Option<Vec<DeviceWebRtcSession>>, CameraStreamError>>;

    /// Invoke `VideoStreamAllocate` on `0x0551`, returning the allocated `video_stream_id`.
    fn allocate_video_stream<'a>(
        &'a self,
        node_id: u64,
        endpoint_id: u16,
        envelope: VideoAllocateEnvelope,
    ) -> BoxServiceFuture<'a, Result<u16, CameraStreamError>>;

    /// Invoke `VideoStreamDeallocate` on `0x0551`.
    fn deallocate_video_stream<'a>(
        &'a self,
        node_id: u64,
        endpoint_id: u16,
        stream_id: u16,
    ) -> BoxServiceFuture<'a, Result<(), CameraStreamError>>;

    /// Invoke `AudioStreamAllocate` on `0x0551`, returning the allocated `audio_stream_id`.
    fn allocate_audio_stream<'a>(
        &'a self,
        node_id: u64,
        endpoint_id: u16,
        envelope: AudioAllocateEnvelope,
    ) -> BoxServiceFuture<'a, Result<u16, CameraStreamError>>;

    /// Invoke `AudioStreamDeallocate` on `0x0551`.
    fn deallocate_audio_stream<'a>(
        &'a self,
        node_id: u64,
        endpoint_id: u16,
        stream_id: u16,
    ) -> BoxServiceFuture<'a, Result<(), CameraStreamError>>;

    /// Invoke `SnapshotStreamAllocate` on `0x0551`, returning the allocated `snapshot_stream_id`.
    fn allocate_snapshot_stream<'a>(
        &'a self,
        node_id: u64,
        endpoint_id: u16,
        envelope: SnapshotAllocateEnvelope,
    ) -> BoxServiceFuture<'a, Result<u16, CameraStreamError>>;

    /// Invoke `SnapshotStreamDeallocate` on `0x0551`.
    fn deallocate_snapshot_stream<'a>(
        &'a self,
        node_id: u64,
        endpoint_id: u16,
        stream_id: u16,
    ) -> BoxServiceFuture<'a, Result<(), CameraStreamError>>;

    /// Invoke `CaptureSnapshot` on `0x0551`.
    fn capture_snapshot<'a>(
        &'a self,
        node_id: u64,
        endpoint_id: u16,
        stream_id: u16,
        requested_resolution: CameraResolution,
    ) -> BoxServiceFuture<'a, Result<CapturedSnapshotFrame, CameraStreamError>>;

    /// Invoke a `WebRTCTransportProvider` (`0x0553`) command (`ProvideOffer`, `SolicitOffer`,
    /// `ProvideAnswer`, `ProvideIceCandidates`, `EndSession`).
    fn invoke_webrtc_provider<'a>(
        &'a self,
        node_id: u64,
        endpoint_id: u16,
        command_name: &'a str,
        fields: serde_json::Map<String, serde_json::Value>,
    ) -> BoxServiceFuture<'a, Result<serde_json::Value, CameraStreamError>>;
}

#[derive(Debug, Clone)]
struct TrackedCameraSession {
    node_id: u64,
    endpoint_id: u16,
    webrtc_session_id: u16,
    connection_id: String,
    client_session_key: Option<String>,
}

struct CameraManagerState {
    server_allocated_video: BTreeSet<(u64, u16, u16)>,
    server_allocated_audio: BTreeSet<(u64, u16, u16)>,
    server_allocated_snapshot: BTreeSet<(u64, u16, u16)>,
    active_sessions: BTreeMap<(u64, u16, u16), TrackedCameraSession>,
    cancelled_client_keys: BTreeSet<(u64, u16, String, String)>,
}

/// Orchestrator for Matter 1.6 `CameraAVStreamManagement` (`0x0551`) and
/// `WebRTCTransportProvider` (`0x0553`) commands, 5-rung video stream resolution ladder,
/// SDP decode ceiling validation, and `StartingSessionSignalling`.
#[derive(Clone)]
pub struct CameraStreamSessionManager<I: CameraDeviceIo> {
    io: Arc<I>,
    signalling: StartingSessionSignalling,
    state: Arc<Mutex<CameraManagerState>>,
    event_tx: broadcast::Sender<CameraEventNotification>,
}

impl<I: CameraDeviceIo> std::fmt::Debug for CameraStreamSessionManager<I> {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        let active_count = self
            .state
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .active_sessions
            .len();
        f.debug_struct("CameraStreamSessionManager")
            .field("active_session_count", &active_count)
            .finish()
    }
}

impl<I: CameraDeviceIo> CameraStreamSessionManager<I> {
    /// Construct a new [`CameraStreamSessionManager`] wrapping `io`.
    #[must_use]
    pub fn new(io: Arc<I>) -> Self {
        let (event_tx, _) = broadcast::channel(128);
        Self {
            io,
            signalling: StartingSessionSignalling::new(),
            state: Arc::new(Mutex::new(CameraManagerState {
                server_allocated_video: BTreeSet::new(),
                server_allocated_audio: BTreeSet::new(),
                server_allocated_snapshot: BTreeSet::new(),
                active_sessions: BTreeMap::new(),
                cancelled_client_keys: BTreeSet::new(),
            })),
            event_tx,
        }
    }

    /// Return a reference to the [`StartingSessionSignalling`] coordinator.
    #[must_use]
    pub const fn signalling(&self) -> &StartingSessionSignalling {
        &self.signalling
    }

    /// Subscribe to [`CameraEventNotification`] events (`webrtc_callback`, `camera_session_ended`, `camera_stream_evicted`).
    #[must_use]
    pub fn subscribe_events(&self) -> broadcast::Receiver<CameraEventNotification> {
        self.event_tx.subscribe()
    }

    /// Return the count of currently tracked WebRTC camera sessions.
    #[must_use]
    pub fn active_session_count(&self) -> usize {
        self.state
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .active_sessions
            .len()
    }

    /// Mark a stream ID as having been allocated by this server.
    pub fn mark_server_allocated(
        &self,
        node_id: u64,
        endpoint_id: u16,
        kind: &str,
        stream_id: u16,
    ) {
        let mut st = self.state.lock().unwrap_or_else(|e| e.into_inner());
        match kind {
            "video" => {
                st.server_allocated_video
                    .insert((node_id, endpoint_id, stream_id));
            }
            "audio" => {
                st.server_allocated_audio
                    .insert((node_id, endpoint_id, stream_id));
            }
            "snapshot" => {
                st.server_allocated_snapshot
                    .insert((node_id, endpoint_id, stream_id));
            }
            _ => {}
        }
    }

    /// Emit or hold a `webrtc_callback` or `camera_session_ended` notification.
    /// If the session is still in flight inside `StartingSessionSignalling`, holds the event until
    /// `release_starting_session` is called.
    pub fn emit_or_hold_session_event(
        &self,
        node_id: u64,
        endpoint_id: u16,
        webrtc_session_id: u16,
        event: CameraEventNotification,
    ) {
        if self
            .signalling
            .hold_if_starting(node_id, endpoint_id, webrtc_session_id, &event)
        {
            return;
        }
        self.event_tx.send(event).ok();
    }

    /// Execute `camera_get_capabilities`:
    /// - Checks `0x0551` (`1361`) presence, returning error code `105` (`CameraNotSupported`) with
    ///   `missing_clusters: [1361]` when absent.
    /// - Reads features, privacy modes, video/audio/snapshot capabilities, resource limits,
    ///   allocated streams, and `0x0553` `CurrentSessions`.
    pub async fn camera_get_capabilities(
        &self,
        node_id: u64,
        endpoint_id: u16,
    ) -> Result<CameraCapabilitiesResult, CameraStreamError> {
        let Some(cam) = self.io.read_camera_state(node_id, endpoint_id).await? else {
            return Err(CameraStreamError::NotSupported(
                CameraNotSupportedErrorDetails {
                    message: "Endpoint does not support camera streaming".to_string(),
                    missing_clusters: vec![CAMERA_AV_STREAM_MANAGEMENT_CLUSTER_ID],
                },
            ));
        };

        let sessions = self
            .io
            .read_webrtc_sessions(node_id, endpoint_id)
            .await?
            .unwrap_or_default();

        let (alloc_video_set, alloc_audio_set, alloc_snap_set) = {
            let st = self.state.lock().unwrap_or_else(|e| e.into_inner());
            (
                st.server_allocated_video.clone(),
                st.server_allocated_audio.clone(),
                st.server_allocated_snapshot.clone(),
            )
        };

        let mut video_codecs = Vec::new();
        for pt in &cam.rate_distortion_trade_off_points {
            let cname = video_codec_name(pt.codec);
            if !video_codecs.contains(&cname) {
                video_codecs.push(cname);
            }
        }

        let (audio_codecs, channels, sample_rates, bit_depths) =
            if let Some(ref mic) = cam.microphone_capabilities {
                (
                    mic.supported_codecs
                        .iter()
                        .copied()
                        .map(audio_codec_name)
                        .collect(),
                    Some(mic.max_number_of_channels),
                    mic.supported_sample_rates.clone(),
                    mic.supported_bit_depths.clone(),
                )
            } else {
                (Vec::new(), None, Vec::new(), Vec::new())
            };

        Ok(CameraCapabilitiesResult {
            features: cam.features.stated_feature_names(),
            privacy: cam.privacy,
            video: CameraVideoCapabilitiesWire {
                sensor: cam.sensor_resolution,
                min_viewport: cam.min_viewport_resolution,
                max_fps: cam.max_fps,
                max_hdr_fps: cam.max_hdr_fps,
                hdr_capable: if cam.sensor_resolution.is_some() {
                    Some(cam.features.high_dynamic_range)
                } else {
                    None
                },
                rate_distortion_points: cam
                    .rate_distortion_trade_off_points
                    .iter()
                    .map(|p| CameraRateDistortionPointWire {
                        codec: video_codec_name(p.codec),
                        resolution: p.resolution,
                        min_bit_rate: p.min_bit_rate,
                    })
                    .collect(),
                codecs: video_codecs,
            },
            audio: CameraAudioCapabilitiesWire {
                codecs: audio_codecs,
                channels,
                sample_rates,
                bit_depths,
                two_way_talk_support: cam.two_way_talk_support.map(two_way_talk_support_name),
            },
            snapshot: CameraSnapshotCapabilitiesWire {
                capabilities: cam
                    .snapshot_capabilities
                    .iter()
                    .map(|s| CameraSnapshotCapabilityWire {
                        resolution: s.resolution,
                        max_frame_rate: s.max_frame_rate,
                        image_codec: image_codec_name(s.image_codec),
                        requires_encoded_pixels: s.requires_encoded_pixels,
                        requires_hardware_encoder: s.requires_hardware_encoder,
                    })
                    .collect(),
            },
            limits: CameraLimitsWire {
                max_encoded_pixel_rate: cam.max_encoded_pixel_rate,
                max_concurrent_encoders: cam.max_concurrent_encoders,
                max_network_bandwidth: cam.max_network_bandwidth,
                supported_stream_usages: cam
                    .supported_stream_usages
                    .iter()
                    .copied()
                    .map(stream_usage_name)
                    .collect(),
                stream_usage_priorities: cam
                    .stream_usage_priorities
                    .iter()
                    .copied()
                    .map(stream_usage_name)
                    .collect(),
            },
            allocated: CameraAllocatedStreamsWire {
                video: cam
                    .allocated_video_streams
                    .iter()
                    .map(|v| CameraAllocatedVideoStreamWire {
                        video_stream_id: v.video_stream_id,
                        stream_usage: stream_usage_name(v.stream_usage),
                        video_codec: video_codec_name(v.video_codec),
                        min_resolution: v.min_resolution,
                        max_resolution: v.max_resolution,
                        min_frame_rate: v.min_frame_rate,
                        max_frame_rate: v.max_frame_rate,
                        min_bit_rate: v.min_bit_rate,
                        max_bit_rate: v.max_bit_rate,
                        reference_count: v.reference_count,
                        allocated_by_server: alloc_video_set.contains(&(
                            node_id,
                            endpoint_id,
                            v.video_stream_id,
                        )),
                        watermark_enabled: v.watermark_enabled.unwrap_or(false),
                        osd_enabled: v.osd_enabled.unwrap_or(false),
                    })
                    .collect(),
                audio: cam
                    .allocated_audio_streams
                    .iter()
                    .map(|a| CameraAllocatedAudioStreamWire {
                        audio_stream_id: a.audio_stream_id,
                        stream_usage: stream_usage_name(a.stream_usage),
                        audio_codec: audio_codec_name(a.audio_codec),
                        channel_count: a.channel_count,
                        sample_rate: a.sample_rate,
                        bit_rate: a.bit_rate,
                        bit_depth: a.bit_depth,
                        reference_count: a.reference_count,
                        allocated_by_server: alloc_audio_set.contains(&(
                            node_id,
                            endpoint_id,
                            a.audio_stream_id,
                        )),
                    })
                    .collect(),
                snapshot: cam
                    .allocated_snapshot_streams
                    .iter()
                    .map(|s| CameraAllocatedSnapshotStreamWire {
                        snapshot_stream_id: s.snapshot_stream_id,
                        image_codec: image_codec_name(s.image_codec),
                        min_resolution: s.min_resolution,
                        max_resolution: s.max_resolution,
                        reference_count: s.reference_count,
                        allocated_by_server: alloc_snap_set.contains(&(
                            node_id,
                            endpoint_id,
                            s.snapshot_stream_id,
                        )),
                        frame_rate: s.frame_rate,
                        encoded_pixels: s.encoded_pixels,
                        hardware_encoder: s.hardware_encoder,
                        watermark_enabled: s.watermark_enabled.unwrap_or(false),
                        osd_enabled: s.osd_enabled.unwrap_or(false),
                    })
                    .collect(),
            },
            sessions: sessions
                .into_iter()
                .map(|s| CameraWebRtcSessionWire {
                    webrtc_session_id: s.webrtc_session_id,
                    peer_node_id: s.peer_node_id,
                    peer_endpoint_id: s.peer_endpoint_id,
                    stream_usage: stream_usage_name(s.stream_usage),
                    video_stream_ids: s.video_stream_ids,
                    audio_stream_ids: s.audio_stream_ids,
                    established_by_this_server: s.established_by_this_server,
                })
                .collect(),
        })
    }

    /// Begin and execute `camera_start_stream`, returning `(start_id, CameraStartStreamResult)`.
    /// Call [`Self::release_starting_session`] once the `camera_start_stream` response is sent to
    /// flush any held `webrtc_callback` / `camera_session_ended` events and queued ICE candidate batches.
    pub async fn camera_start_stream_holding(
        &self,
        req: CameraStartStreamRequest,
    ) -> Result<(u64, CameraStartStreamResult), CameraStreamError> {
        let Some(usage) = stream_usage_by_name(&req.stream_usage) else {
            return Err(CameraStreamError::InvalidArguments(format!(
                "Unknown or device-only stream_usage \"{}\"",
                req.stream_usage
            )));
        };
        if usage == STREAM_USAGE_INTERNAL {
            return Err(CameraStreamError::InvalidArguments(
                "Unknown or device-only stream_usage \"Internal\"".to_string(),
            ));
        }
        if req.talkback == Some(true) && req.sdp.is_none() {
            return Err(CameraStreamError::InvalidArguments(
                "talkback: true requires sdp; without it the answer decides talkback".to_string(),
            ));
        }
        if let Some(ref key) = req.client_session_key {
            if key.is_empty() || key.len() > CLIENT_SESSION_KEY_MAX_LENGTH {
                return Err(CameraStreamError::InvalidArguments(format!(
                    "client_session_key must be 1..={CLIENT_SESSION_KEY_MAX_LENGTH} characters"
                )));
            }
            let in_use = self
                .state
                .lock()
                .unwrap_or_else(|e| e.into_inner())
                .active_sessions
                .values()
                .any(|s| {
                    s.connection_id == req.connection_id
                        && s.client_session_key.as_deref() == Some(key.as_str())
                });
            if in_use {
                return Err(CameraStreamError::InvalidArguments(format!(
                    "client_session_key \"{key}\" is already in use by this connection"
                )));
            }
        }

        let start_id =
            self.signalling
                .begin(req.node_id, req.endpoint_id, req.client_session_key.clone());

        match self.execute_start_stream(start_id, &req, usage).await {
            Ok(res) => Ok((start_id, res)),
            Err(err) => {
                self.signalling.drop_start(start_id);
                Err(err)
            }
        }
    }

    /// Execute `camera_start_stream` and immediately release held events and queued ICE candidates.
    pub async fn camera_start_stream(
        &self,
        req: CameraStartStreamRequest,
    ) -> Result<CameraStartStreamResult, CameraStreamError> {
        let node_id = req.node_id;
        let endpoint_id = req.endpoint_id;
        let (start_id, result) = self.camera_start_stream_holding(req).await?;
        self.release_starting_session(node_id, endpoint_id, start_id)
            .await;
        Ok(result)
    }

    /// Flush held `webrtc_callback` / `camera_session_ended` events and send queued ICE candidates
    /// in `1104`-byte batches after the `camera_start_stream` response has been sent.
    pub async fn release_starting_session(&self, node_id: u64, endpoint_id: u16, start_id: u64) {
        let (maybe_session_id, held_events, candidate_batches) = self.signalling.release(start_id);
        for ev in held_events {
            self.event_tx.send(ev).ok();
        }
        let Some(session_id) = maybe_session_id else {
            return;
        };
        for batch in candidate_batches {
            let candidates_json: Vec<serde_json::Value> = batch
                .into_iter()
                .filter_map(|c| serde_json::to_value(c).ok())
                .collect();
            let mut fields = serde_json::Map::new();
            fields.insert(
                "webRtcSessionId".to_string(),
                serde_json::Value::Number(serde_json::Number::from(session_id)),
            );
            fields.insert(
                "iceCandidates".to_string(),
                serde_json::Value::Array(candidates_json),
            );
            if let Err(err) = self
                .io
                .invoke_webrtc_provider(node_id, endpoint_id, "ProvideIceCandidates", fields)
                .await
            {
                tracing::warn!(
                    node_id,
                    endpoint_id,
                    webrtc_session_id = session_id,
                    error = %err,
                    "Failed to flush queued ICE candidate batch"
                );
                break;
            }
        }
    }

    async fn execute_start_stream(
        &self,
        start_id: u64,
        req: &CameraStartStreamRequest,
        usage: u8,
    ) -> Result<CameraStartStreamResult, CameraStreamError> {
        let missing = self
            .io
            .missing_camera_clusters(req.node_id, req.endpoint_id)
            .await?;
        if !missing.is_empty() {
            return Err(CameraStreamError::NotSupported(
                CameraNotSupportedErrorDetails {
                    message: "Endpoint does not support camera streaming".to_string(),
                    missing_clusters: missing,
                },
            ));
        }

        let Some(mut cam) = self
            .io
            .read_camera_state(req.node_id, req.endpoint_id)
            .await?
        else {
            return Err(CameraStreamError::NotSupported(
                CameraNotSupportedErrorDetails {
                    message: "Endpoint does not support camera streaming".to_string(),
                    missing_clusters: vec![CAMERA_AV_STREAM_MANAGEMENT_CLUSTER_ID],
                },
            ));
        };

        let privacy_modes = cam.privacy.active_session_modes(usage);
        if !privacy_modes.is_empty() {
            return Err(CameraStreamError::PrivacyMode(
                CameraPrivacyModeErrorDetails {
                    message: "Camera privacy mode is enabled".to_string(),
                    modes: privacy_modes,
                    device_status: IM_STATUS_INVALID_IN_STATE,
                },
            ));
        }

        if !cam.supported_stream_usages.is_empty() && !cam.supported_stream_usages.contains(&usage)
        {
            return Err(CameraStreamError::StreamIncompatible(
                CameraStreamIncompatibleErrorDetails {
                    message: format!(
                        "Camera does not support stream usage {}",
                        stream_usage_name(usage)
                    ),
                    reason: "capability".to_string(),
                    track: None,
                    feature: None,
                    device: cam
                        .supported_stream_usages
                        .iter()
                        .copied()
                        .map(stream_usage_name)
                        .collect(),
                    requested: vec![stream_usage_name(usage)],
                    bound: None,
                    device_status: None,
                },
            ));
        }

        if matches!(req.video, CameraTrackOption::Declined)
            && matches!(req.audio, CameraTrackOption::Declined)
        {
            return Err(CameraStreamError::StreamIncompatible(
                CameraStreamIncompatibleErrorDetails {
                    message: "Both video and audio tracks were declined".to_string(),
                    reason: "no_media".to_string(),
                    track: None,
                    feature: None,
                    device: Vec::new(),
                    requested: Vec::new(),
                    bound: None,
                    device_status: None,
                },
            ));
        }

        let sdp_constraints = req.sdp.as_deref().map(parse_sdp_video_constraints);

        let want_video = match (&req.video, &sdp_constraints) {
            (CameraTrackOption::Declined, _) => false,
            (CameraTrackOption::Demanded(_), Some(sdp)) => match sdp.video {
                MediaDisposition::Receiving { .. } => true,
                _ => {
                    return Err(CameraStreamError::StreamIncompatible(
                        CameraStreamIncompatibleErrorDetails {
                            message: "SDP offer does not receive video".to_string(),
                            reason: "offer".to_string(),
                            track: Some("video".to_string()),
                            feature: None,
                            device: Vec::new(),
                            requested: Vec::new(),
                            bound: None,
                            device_status: None,
                        },
                    ));
                }
            },
            (CameraTrackOption::Demanded(_), None) => true,
            (CameraTrackOption::Deferred, Some(sdp)) => {
                matches!(sdp.video, MediaDisposition::Receiving { .. })
                    && (!cam.features.is_stated() || cam.features.video)
            }
            (CameraTrackOption::Deferred, None) => !cam.features.is_stated() || cam.features.video,
        };

        let want_audio = match (&req.audio, &sdp_constraints) {
            (CameraTrackOption::Declined, _) => false,
            (CameraTrackOption::Demanded(_), Some(sdp)) => match sdp.audio {
                MediaDisposition::Receiving { .. } => true,
                _ => {
                    return Err(CameraStreamError::StreamIncompatible(
                        CameraStreamIncompatibleErrorDetails {
                            message: "SDP offer does not receive audio".to_string(),
                            reason: "offer".to_string(),
                            track: Some("audio".to_string()),
                            feature: None,
                            device: Vec::new(),
                            requested: Vec::new(),
                            bound: None,
                            device_status: None,
                        },
                    ));
                }
            },
            (CameraTrackOption::Demanded(_), None) => true,
            (CameraTrackOption::Deferred, Some(sdp)) => {
                matches!(sdp.audio, MediaDisposition::Receiving { .. })
                    && cam.features.audio
                    && cam.microphone_capabilities.is_some()
            }
            (CameraTrackOption::Deferred, None) => {
                cam.features.audio && cam.microphone_capabilities.is_some()
            }
        };

        if !want_video && !want_audio {
            return Err(CameraStreamError::StreamIncompatible(
                CameraStreamIncompatibleErrorDetails {
                    message: "No media track is receivable".to_string(),
                    reason: "no_media".to_string(),
                    track: None,
                    feature: None,
                    device: Vec::new(),
                    requested: Vec::new(),
                    bound: None,
                    device_status: None,
                },
            ));
        }

        let video_hints = match &req.video {
            CameraTrackOption::Demanded(h) => Some(h),
            _ => None,
        };
        let audio_hints = match &req.audio {
            CameraTrackOption::Demanded(h) => Some(h),
            _ => None,
        };

        let resolved_video = if want_video {
            Some(
                self.resolve_video_stream(
                    req.node_id,
                    req.endpoint_id,
                    usage,
                    &mut cam,
                    video_hints,
                    sdp_constraints.as_ref(),
                    req.allow_eviction.unwrap_or(true),
                )
                .await?,
            )
        } else {
            None
        };

        let resolved_audio = if want_audio {
            self.resolve_audio_stream(
                req.node_id,
                req.endpoint_id,
                usage,
                &mut cam,
                audio_hints,
                sdp_constraints.as_ref(),
                matches!(req.audio, CameraTrackOption::Demanded(_)),
            )
            .await?
        } else {
            None
        };

        if resolved_video.is_none() && resolved_audio.is_none() {
            return Err(CameraStreamError::StreamIncompatible(
                CameraStreamIncompatibleErrorDetails {
                    message: "No video or audio stream could be resolved".to_string(),
                    reason: "no_media".to_string(),
                    track: None,
                    feature: None,
                    device: Vec::new(),
                    requested: Vec::new(),
                    bound: None,
                    device_status: None,
                },
            ));
        }

        let speaker_supported =
            cam.features.speaker && cam.two_way_talk_support.is_some_and(|t| t != 0);
        let offer_has_sending_audio = sdp_constraints
            .as_ref()
            .is_some_and(|s| !s.sending_audio_sections.is_empty());

        if req.talkback == Some(true) {
            if !speaker_supported {
                return Err(CameraStreamError::StreamIncompatible(
                    CameraStreamIncompatibleErrorDetails {
                        message: "Camera does not support two-way talkback".to_string(),
                        reason: "feature".to_string(),
                        track: Some("audio".to_string()),
                        feature: Some("Speaker".to_string()),
                        device: Vec::new(),
                        requested: vec!["Speaker".to_string()],
                        bound: None,
                        device_status: None,
                    },
                ));
            }
            if !offer_has_sending_audio {
                return Err(CameraStreamError::StreamIncompatible(
                    CameraStreamIncompatibleErrorDetails {
                        message: "SDP offer has no sending audio section for talkback".to_string(),
                        reason: "offer".to_string(),
                        track: Some("audio".to_string()),
                        feature: None,
                        device: Vec::new(),
                        requested: Vec::new(),
                        bound: None,
                        device_status: None,
                    },
                ));
            }
        }

        let effective_talkback = match req.talkback {
            Some(true) => true,
            Some(false) => false,
            None => {
                if req.sdp.is_some() {
                    speaker_supported && offer_has_sending_audio
                } else {
                    speaker_supported && resolved_audio.is_some()
                }
            }
        };

        let effective_sdp = match (&req.sdp, &sdp_constraints) {
            (Some(raw_sdp), Some(constraints)) if !effective_talkback => Some(without_talkback(
                raw_sdp,
                &constraints.sending_audio_sections,
            )),
            (Some(raw_sdp), _) => Some(raw_sdp.clone()),
            (None, _) => None,
        };

        let mut provider_fields = serde_json::Map::new();
        provider_fields.insert(
            "originatingEndpointId".to_string(),
            serde_json::Value::Number(serde_json::Number::from(1u16)),
        );
        provider_fields.insert(
            "streamUsage".to_string(),
            serde_json::Value::Number(serde_json::Number::from(usage)),
        );
        if let Some(ref v) = resolved_video {
            provider_fields.insert("videoStreams".to_string(), serde_json::json!([v.stream_id]));
        }
        if let Some(ref a) = resolved_audio {
            provider_fields.insert("audioStreams".to_string(), serde_json::json!([a.stream_id]));
        }
        if let Some(ref servers) = req.ice_servers {
            provider_fields.insert(
                "iceServers".to_string(),
                serde_json::to_value(servers).unwrap_or(serde_json::Value::Null),
            );
        }
        if let Some(ref policy) = req.ice_transport_policy {
            provider_fields.insert(
                "iceTransportPolicy".to_string(),
                serde_json::Value::String(policy.clone()),
            );
        }
        if let Some(meta) = req.metadata_enabled {
            provider_fields.insert("metadataEnabled".to_string(), serde_json::Value::Bool(meta));
        }

        select_webrtc_stream_fields(
            &mut provider_fields,
            cam.webrtc_provider_cluster_revision.or(Some(2)),
        )?;

        let (command_name, mode_name) = if let Some(sdp) = effective_sdp {
            provider_fields.insert("webRtcSessionId".to_string(), serde_json::Value::Null);
            provider_fields.insert("sdp".to_string(), serde_json::Value::String(sdp));
            ("ProvideOffer", "provide_offer")
        } else {
            ("SolicitOffer", "solicit_offer")
        };

        let resp = self
            .io
            .invoke_webrtc_provider(req.node_id, req.endpoint_id, command_name, provider_fields)
            .await?;

        let Some(webrtc_session_id) = resp
            .get("webRtcSessionId")
            .or_else(|| resp.get("webrtc_session_id"))
            .and_then(serde_json::Value::as_u64)
            .and_then(|u| u16::try_from(u).ok())
        else {
            return Err(CameraStreamError::StackError {
                message: format!(
                    "{command_name} did not return a WebRTCSessionID for node {}",
                    req.node_id
                ),
                status: None,
                cluster_status: None,
            });
        };

        self.signalling.established(start_id, webrtc_session_id);

        // Check if cancelled by `camera_stop_stream(client_session_key)` while establishing
        let was_cancelled = if let Some(ref key) = req.client_session_key {
            let mut st = self.state.lock().unwrap_or_else(|e| e.into_inner());
            st.cancelled_client_keys.remove(&(
                req.node_id,
                req.endpoint_id,
                req.connection_id.clone(),
                key.clone(),
            ))
        } else {
            false
        };

        if was_cancelled {
            let mut end_fields = serde_json::Map::new();
            end_fields.insert(
                "webRtcSessionId".to_string(),
                serde_json::Value::Number(serde_json::Number::from(webrtc_session_id)),
            );
            end_fields.insert(
                "reason".to_string(),
                serde_json::Value::Number(serde_json::Number::from(2u8)),
            );
            self.io
                .invoke_webrtc_provider(req.node_id, req.endpoint_id, "EndSession", end_fields)
                .await
                .ok();
            return Err(CameraStreamError::StackError {
                message: "camera_start_stream was cancelled by camera_stop_stream".to_string(),
                status: None,
                cluster_status: None,
            });
        }

        {
            let mut st = self.state.lock().unwrap_or_else(|e| e.into_inner());
            st.active_sessions.insert(
                (req.node_id, req.endpoint_id, webrtc_session_id),
                TrackedCameraSession {
                    node_id: req.node_id,
                    endpoint_id: req.endpoint_id,
                    webrtc_session_id,
                    connection_id: req.connection_id.clone(),
                    client_session_key: req.client_session_key.clone(),
                },
            );
        }

        Ok(CameraStartStreamResult {
            webrtc_session_id,
            mode: mode_name.to_string(),
            video: resolved_video,
            audio: resolved_audio,
            talkback: effective_talkback,
        })
    }

    #[allow(clippy::too_many_arguments)]
    async fn resolve_video_stream(
        &self,
        node_id: u64,
        endpoint_id: u16,
        usage: u8,
        cam: &mut CameraEndpointState,
        hints: Option<&CameraVideoHints>,
        sdp: Option<&SdpVideoConstraints>,
        allow_eviction: bool,
    ) -> Result<CameraStartStreamVideoResult, CameraStreamError> {
        if cam.features.is_stated() && !cam.features.video {
            return Err(CameraStreamError::StreamIncompatible(
                CameraStreamIncompatibleErrorDetails {
                    message: "Camera does not advertise Video feature".to_string(),
                    reason: "feature".to_string(),
                    track: Some("video".to_string()),
                    feature: Some("Video".to_string()),
                    device: Vec::new(),
                    requested: vec!["Video".to_string()],
                    bound: None,
                    device_status: None,
                },
            ));
        }

        let Some(sensor) = cam.sensor_resolution else {
            return Err(CameraStreamError::StreamIncompatible(
                CameraStreamIncompatibleErrorDetails {
                    message: "Camera reports no video sensor parameters".to_string(),
                    reason: "capability".to_string(),
                    track: Some("video".to_string()),
                    feature: None,
                    device: Vec::new(),
                    requested: Vec::new(),
                    bound: None,
                    device_status: None,
                },
            ));
        };
        let device_max_fps = cam.max_fps.unwrap_or(DEFAULT_MAX_FRAME_RATE);

        let mut device_codecs: Vec<u8> = Vec::new();
        for pt in &cam.rate_distortion_trade_off_points {
            if !device_codecs.contains(&pt.codec) {
                device_codecs.push(pt.codec);
            }
        }
        if device_codecs.is_empty() {
            device_codecs = vec![
                VIDEO_CODEC_H264,
                VIDEO_CODEC_HEVC,
                VIDEO_CODEC_VVC,
                VIDEO_CODEC_AV1,
            ];
        }

        let mut candidate_codecs = device_codecs.clone();
        if let Some(sdp_c) = sdp {
            if let MediaDisposition::Receiving {
                codecs: Some(ref offered),
            } = sdp_c.video
            {
                let decodable: Vec<String> = offered
                    .iter()
                    .filter(|c| !sdp_c.unreadable_ceiling_codecs.contains(*c))
                    .cloned()
                    .collect();
                let matching_offered: Vec<u8> = candidate_codecs
                    .iter()
                    .copied()
                    .filter(|&c| offered.contains(&video_codec_name(c)))
                    .collect();
                if matching_offered.is_empty() {
                    return Err(CameraStreamError::StreamIncompatible(
                        CameraStreamIncompatibleErrorDetails {
                            message: "No video codec in common with SDP offer".to_string(),
                            reason: "codec".to_string(),
                            track: Some("video".to_string()),
                            feature: None,
                            device: device_codecs
                                .iter()
                                .copied()
                                .map(video_codec_name)
                                .collect(),
                            requested: offered.clone(),
                            bound: None,
                            device_status: None,
                        },
                    ));
                }
                candidate_codecs.retain(|&c| decodable.contains(&video_codec_name(c)));
                if candidate_codecs.is_empty() {
                    return Err(CameraStreamError::StreamIncompatible(
                        CameraStreamIncompatibleErrorDetails {
                            message: "SDP offer states unreadable codec level/fmtp ceiling"
                                .to_string(),
                            reason: "level".to_string(),
                            track: Some("video".to_string()),
                            feature: None,
                            device: device_codecs
                                .iter()
                                .copied()
                                .map(video_codec_name)
                                .collect(),
                            requested: offered.clone(),
                            bound: None,
                            device_status: None,
                        },
                    ));
                }
            }
        }

        if let Some(hint_codecs) = hints.and_then(|h| h.codecs.as_ref()) {
            let upper_hints: Vec<String> =
                hint_codecs.iter().map(|c| c.to_ascii_uppercase()).collect();
            candidate_codecs.retain(|&c| upper_hints.contains(&video_codec_name(c)));
            if candidate_codecs.is_empty() {
                return Err(CameraStreamError::StreamIncompatible(
                    CameraStreamIncompatibleErrorDetails {
                        message: "No video codec matches caller hints".to_string(),
                        reason: "codec".to_string(),
                        track: Some("video".to_string()),
                        feature: None,
                        device: device_codecs
                            .iter()
                            .copied()
                            .map(video_codec_name)
                            .collect(),
                        requested: upper_hints,
                        bound: None,
                        device_status: None,
                    },
                ));
            }
        }

        let chosen_codec = candidate_codecs[0];
        let codec_name = video_codec_name(chosen_codec);
        let offer_limits = sdp
            .and_then(|s| s.limits_by_codec.get(&codec_name).copied())
            .unwrap_or_default();

        // Compute target video envelope and check caller bounds
        let mut max_res = sensor;
        if let Some(hint_max) = hints.and_then(|h| h.max_resolution) {
            max_res = clamp_down(max_res, hint_max);
        }
        if let Some(max_px) = offer_limits.max_pixels {
            max_res = scale_to_pixels(max_res, max_px);
        }
        if let Some(max_pps) = offer_limits.max_pixels_per_second {
            max_res = scale_to_pixels(max_res, max_pps);
        }

        if let Some(hint_min) = hints.and_then(|h| h.min_resolution) {
            if !hint_min.fits_under(max_res) {
                return Err(CameraStreamError::StreamIncompatible(
                    CameraStreamIncompatibleErrorDetails {
                        message: "Requested min_resolution exceeds camera or SDP limit".to_string(),
                        reason: "bounds".to_string(),
                        track: Some("video".to_string()),
                        feature: None,
                        device: Vec::new(),
                        requested: Vec::new(),
                        bound: Some(CameraStreamBoundDetail {
                            field: "min_resolution".to_string(),
                            requested: format!("{}x{}", hint_min.width, hint_min.height),
                            limit: format!("{}x{}", max_res.width, max_res.height),
                        }),
                        device_status: None,
                    },
                ));
            }
        }

        let allowed_fps = hints
            .and_then(|h| h.max_frame_rate)
            .map_or(device_max_fps, |m| device_max_fps.min(m));
        let fps_ceiling = if hints.and_then(|h| h.max_frame_rate).is_some() {
            allowed_fps
        } else {
            let min_f = hints.and_then(|h| h.min_frame_rate).unwrap_or(0);
            allowed_fps.min(DEFAULT_MAX_FRAME_RATE.max(min_f))
        };
        let offer_fps_ceiling = {
            let mut c: Option<u16> = None;
            if let Some(pps) = offer_limits.max_pixels_per_second {
                let px = max_res.pixels().max(1);
                let fps = u16::try_from(pps / px).unwrap_or(u16::MAX);
                c = Some(c.map_or(fps, |cur| cur.min(fps)));
            }
            if let Some(mfr) = offer_limits.max_frame_rate {
                let fps = mfr.floor() as u16;
                c = Some(c.map_or(fps, |cur| cur.min(fps)));
            }
            c
        };
        let max_fps = offer_fps_ceiling.map_or(fps_ceiling, |oc| fps_ceiling.min(oc));
        if let Some(hint_min_fps) = hints.and_then(|h| h.min_frame_rate) {
            if hint_min_fps > max_fps {
                return Err(CameraStreamError::StreamIncompatible(
                    CameraStreamIncompatibleErrorDetails {
                        message: "Requested min_frame_rate exceeds camera or SDP limit".to_string(),
                        reason: "bounds".to_string(),
                        track: Some("video".to_string()),
                        feature: None,
                        device: Vec::new(),
                        requested: Vec::new(),
                        bound: Some(CameraStreamBoundDetail {
                            field: "min_frame_rate".to_string(),
                            requested: hint_min_fps.to_string(),
                            limit: max_fps.to_string(),
                        }),
                        device_status: None,
                    },
                ));
            }
        }

        let mut bit_rate_ceiling: Option<u32> = None;
        for b in [
            hints.and_then(|h| h.max_bit_rate),
            offer_limits.max_bit_rate,
            cam.max_network_bandwidth,
        ]
        .into_iter()
        .flatten()
        {
            bit_rate_ceiling = Some(bit_rate_ceiling.map_or(b, |cur| cur.min(b)));
        }

        if let (Some(hint_min_br), Some(br_lim)) =
            (hints.and_then(|h| h.min_bit_rate), bit_rate_ceiling)
        {
            if hint_min_br > br_lim {
                return Err(CameraStreamError::StreamIncompatible(
                    CameraStreamIncompatibleErrorDetails {
                        message: "Requested min_bit_rate exceeds camera or SDP limit".to_string(),
                        reason: "bounds".to_string(),
                        track: Some("video".to_string()),
                        feature: None,
                        device: Vec::new(),
                        requested: Vec::new(),
                        bound: Some(CameraStreamBoundDetail {
                            field: "min_bit_rate".to_string(),
                            requested: hint_min_br.to_string(),
                            limit: br_lim.to_string(),
                        }),
                        device_status: None,
                    },
                ));
            }
        }

        let max_bit_rate = bit_rate_ceiling
            .unwrap_or(DEFAULT_MAX_BIT_RATE)
            .max(hints.and_then(|h| h.min_bit_rate).unwrap_or(0));
        let codec_points: Vec<CameraRateDistortionPoint> = cam
            .rate_distortion_trade_off_points
            .iter()
            .filter(|p| p.codec == chosen_codec)
            .cloned()
            .collect();
        let point_floor = codec_points
            .iter()
            .filter(|p| p.resolution.fits_under(max_res))
            .max_by_key(|p| p.resolution.pixels())
            .map(|p| p.min_bit_rate)
            .or_else(|| codec_points.iter().map(|p| p.min_bit_rate).min())
            .filter(|&f| f <= max_bit_rate);
        let min_bit_rate = hints
            .and_then(|h| h.min_bit_rate)
            .or(point_floor)
            .unwrap_or(1);

        let smallest_point_res = codec_points
            .iter()
            .min_by_key(|p| p.resolution.pixels())
            .map(|p| p.resolution);
        let derived_floor = clamp_down(
            cam.min_viewport_resolution
                .or(smallest_point_res)
                .unwrap_or(max_res),
            max_res,
        );
        let min_res = hints
            .and_then(|h| h.min_resolution)
            .map_or(derived_floor, |hm| clamp_up(derived_floor, hm));

        let watermark_enabled = if cam.features.watermark {
            Some(hints.and_then(|h| h.watermark_enabled).unwrap_or(false))
        } else {
            None
        };
        let osd_enabled = if cam.features.on_screen_display {
            Some(hints.and_then(|h| h.osd_enabled).unwrap_or(false))
        } else {
            None
        };

        let server_alloc_set = self
            .state
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .server_allocated_video
            .clone();

        let satisfies_bounds = |s: &AllocatedVideoStream| -> bool {
            if s.video_codec != chosen_codec {
                return false;
            }
            if let Some(max_px) = offer_limits.max_pixels {
                if s.max_resolution.pixels() > max_px {
                    return false;
                }
            }
            if let Some(pps) = offer_limits.max_pixels_per_second {
                let px = s.max_resolution.pixels().max(1);
                if u64::from(s.max_frame_rate) > pps / px {
                    return false;
                }
            }
            if let Some(br_lim) = offer_limits.max_bit_rate {
                if s.max_bit_rate > br_lim {
                    return false;
                }
            }
            if let Some(h_min_r) = hints.and_then(|h| h.min_resolution) {
                if !h_min_r.fits_under(s.min_resolution) {
                    return false;
                }
            }
            if let Some(h_max_r) = hints.and_then(|h| h.max_resolution) {
                if !s.max_resolution.fits_under(h_max_r) {
                    return false;
                }
            }
            if let Some(h_min_f) = hints.and_then(|h| h.min_frame_rate) {
                if s.min_frame_rate < h_min_f {
                    return false;
                }
            }
            if let Some(h_max_f) = hints.and_then(|h| h.max_frame_rate) {
                if s.max_frame_rate > h_max_f {
                    return false;
                }
            }
            true
        };

        let fits_plan = |s: &AllocatedVideoStream| -> bool {
            satisfies_bounds(s) && s.max_resolution == max_res && s.max_frame_rate >= max_fps
        };

        // RUNG 1: Reuse server's own allocated stream fitting the plan
        if let Some(reused) = cam
            .allocated_video_streams
            .iter()
            .filter(|s| {
                server_alloc_set.contains(&(node_id, endpoint_id, s.video_stream_id))
                    && fits_plan(s)
            })
            .max_by_key(|s| (u8::from(s.stream_usage == usage), s.reference_count))
        {
            return Ok(Self::build_video_result_from_allocated(
                reused, "reused", false, None, None,
            ));
        }

        // RUNG 2: Allocate a new stream (trying resolution/frameRate/bitRate steps)
        let mut evicted_ids: Vec<u16> = Vec::new();
        let mut saw_capacity_refusal = false;

        let try_allocate = |cam_state: &CameraEndpointState,
                            evicted: &[u16]|
         -> (Vec<VideoAllocateEnvelope>, Option<VideoBudgetNarrowing>) {
            let committed_px_rate: u64 = cam_state
                .allocated_video_streams
                .iter()
                .filter(|s| !evicted.contains(&s.video_stream_id))
                .map(|s| s.max_resolution.pixels() * u64::from(s.max_frame_rate))
                .sum::<u64>()
                + cam_state
                    .allocated_snapshot_streams
                    .iter()
                    .filter(|s| s.encoded_pixels)
                    .map(|s| s.max_resolution.pixels() * u64::from(s.frame_rate))
                    .sum::<u64>();
            let free_px_rate = cam_state
                .max_encoded_pixel_rate
                .map(|max| max.saturating_sub(committed_px_rate));

            let mut windows = Vec::new();
            let mut narrowed: Option<VideoBudgetNarrowing> = None;

            for res_step in 0..=2u8 {
                let mut step_res = max_res;
                for _ in 0..res_step {
                    step_res = halve_resolution(step_res, min_res);
                }
                for fps_step in 0..=2u8 {
                    let mut step_fps = max_fps;
                    for _ in 0..fps_step {
                        step_fps =
                            (step_fps / 2).max(hints.and_then(|h| h.min_frame_rate).unwrap_or(1));
                    }
                    if let Some(free) = free_px_rate {
                        if step_res.pixels() * u64::from(step_fps) > free
                            && (res_step < 2 || fps_step < 2)
                        {
                            if narrowed.is_none() {
                                narrowed = Some(VideoBudgetNarrowing {
                                    max_frame_rate: Some(max_fps),
                                    max_resolution: Some(max_res),
                                });
                            }
                            continue;
                        }
                    }
                    let env = VideoAllocateEnvelope {
                        stream_usage: usage,
                        video_codec: chosen_codec,
                        min_frame_rate: step_fps,
                        max_frame_rate: step_fps,
                        min_resolution: min_res,
                        max_resolution: step_res,
                        min_bit_rate,
                        max_bit_rate,
                        key_frame_interval: KEY_FRAME_INTERVAL_MS,
                        watermark_enabled,
                        osd_enabled,
                    };
                    if !windows.contains(&env) {
                        windows.push(env);
                    }
                }
            }
            (windows, narrowed)
        };

        let (initial_windows, initial_narrowed) = try_allocate(cam, &evicted_ids);
        for window in initial_windows {
            match self
                .io
                .allocate_video_stream(node_id, endpoint_id, window.clone())
                .await
            {
                Ok(stream_id) => {
                    self.mark_server_allocated(node_id, endpoint_id, "video", stream_id);
                    return Ok(Self::build_video_result_from_envelope(
                        stream_id,
                        &window,
                        "allocated",
                        false,
                        None,
                        initial_narrowed,
                    ));
                }
                Err(err) => {
                    if err.status() == Some(IM_STATUS_RESOURCE_EXHAUSTED) {
                        saw_capacity_refusal = true;
                        break;
                    }
                }
            }
        }

        // RUNG 3: Adopt another controller's allocated stream fitting the plan
        if let Some(adopted) = cam
            .allocated_video_streams
            .iter()
            .filter(|s| {
                !server_alloc_set.contains(&(node_id, endpoint_id, s.video_stream_id))
                    && fits_plan(s)
            })
            .max_by_key(|s| (u8::from(s.stream_usage == usage), s.reference_count))
        {
            return Ok(Self::build_video_result_from_allocated(
                adopted, "adopted", false, None, None,
            ));
        }

        // RUNG 4: Evict unreferenced streams if allowed and capacity was refused, then retry allocation
        if allow_eviction && saw_capacity_refusal {
            let mut candidates_to_evict: Vec<AllocatedVideoStream> = cam
                .allocated_video_streams
                .iter()
                .filter(|s| s.reference_count == 0 && s.stream_usage != STREAM_USAGE_INTERNAL)
                .cloned()
                .collect();
            let priorities = cam.stream_usage_priorities.clone();
            candidates_to_evict.sort_by(|a, b| {
                let a_ours = server_alloc_set.contains(&(node_id, endpoint_id, a.video_stream_id));
                let b_ours = server_alloc_set.contains(&(node_id, endpoint_id, b.video_stream_id));
                let rank_a = priorities
                    .iter()
                    .position(|&u| u == a.stream_usage)
                    .unwrap_or(usize::MAX);
                let rank_b = priorities
                    .iter()
                    .position(|&u| u == b.stream_usage)
                    .unwrap_or(usize::MAX);
                b_ours.cmp(&a_ours).then_with(|| rank_b.cmp(&rank_a))
            });

            for victim in candidates_to_evict {
                if self
                    .io
                    .deallocate_video_stream(node_id, endpoint_id, victim.video_stream_id)
                    .await
                    .is_ok()
                {
                    evicted_ids.push(victim.video_stream_id);
                    cam.allocated_video_streams
                        .retain(|s| s.video_stream_id != victim.video_stream_id);
                    self.event_tx
                        .send(CameraEventNotification::CameraStreamEvicted(
                            CameraStreamEvictedData {
                                node_id,
                                endpoint_id,
                                kind: "video".to_string(),
                                stream_id: victim.video_stream_id,
                            },
                        ))
                        .ok();

                    let (retry_windows, retry_narrowed) = try_allocate(cam, &evicted_ids);
                    for window in retry_windows {
                        if let Ok(stream_id) = self
                            .io
                            .allocate_video_stream(node_id, endpoint_id, window.clone())
                            .await
                        {
                            self.mark_server_allocated(node_id, endpoint_id, "video", stream_id);
                            return Ok(Self::build_video_result_from_envelope(
                                stream_id,
                                &window,
                                "allocated",
                                false,
                                Some(evicted_ids),
                                retry_narrowed,
                            ));
                        }
                    }
                }
            }
        }

        // RUNG 5: Degraded fallback (reuse or adopt any existing stream satisfying caller bounds)
        if let Some(degraded_stream) = cam
            .allocated_video_streams
            .iter()
            .filter(|s| satisfies_bounds(s))
            .max_by_key(|s| (u8::from(s.stream_usage == usage), s.max_resolution.pixels()))
        {
            let prov = if server_alloc_set.contains(&(
                node_id,
                endpoint_id,
                degraded_stream.video_stream_id,
            )) {
                "reused"
            } else {
                "adopted"
            };
            return Ok(Self::build_video_result_from_allocated(
                degraded_stream,
                prov,
                true,
                if evicted_ids.is_empty() {
                    None
                } else {
                    Some(evicted_ids)
                },
                None,
            ));
        }

        if saw_capacity_refusal {
            let mut allocated = Vec::new();
            for v in &cam.allocated_video_streams {
                allocated.push(CameraExhaustedAllocatedEntry {
                    kind: "video".to_string(),
                    stream_id: v.video_stream_id,
                    reference_count: v.reference_count,
                });
            }
            for a in &cam.allocated_audio_streams {
                allocated.push(CameraExhaustedAllocatedEntry {
                    kind: "audio".to_string(),
                    stream_id: a.audio_stream_id,
                    reference_count: a.reference_count,
                });
            }
            for s in &cam.allocated_snapshot_streams {
                allocated.push(CameraExhaustedAllocatedEntry {
                    kind: "snapshot".to_string(),
                    stream_id: s.snapshot_stream_id,
                    reference_count: s.reference_count,
                });
            }
            Err(CameraStreamError::ResourceExhausted(
                CameraResourceExhaustedErrorDetails {
                    message: "Camera has no capacity for this stream".to_string(),
                    allocated,
                    max_concurrent_encoders: cam.max_concurrent_encoders,
                    max_encoded_pixel_rate: cam.max_encoded_pixel_rate,
                },
            ))
        } else {
            Err(CameraStreamError::StreamIncompatible(
                CameraStreamIncompatibleErrorDetails {
                    message: "Camera rejected all candidate video stream parameters".to_string(),
                    reason: "bounds".to_string(),
                    track: Some("video".to_string()),
                    feature: None,
                    device: Vec::new(),
                    requested: Vec::new(),
                    bound: None,
                    device_status: Some(IM_STATUS_DYNAMIC_CONSTRAINT_ERROR),
                },
            ))
        }
    }

    fn build_video_result_from_allocated(
        s: &AllocatedVideoStream,
        provenance: &str,
        degraded: bool,
        evicted_stream_ids: Option<Vec<u16>>,
        narrowed_by_encoder_budget: Option<VideoBudgetNarrowing>,
    ) -> CameraStartStreamVideoResult {
        CameraStartStreamVideoResult {
            stream_id: s.video_stream_id,
            codec: video_codec_name(s.video_codec),
            resolution: CameraRangePair {
                min: s.min_resolution,
                max: s.max_resolution,
            },
            frame_rate: CameraRangePair {
                min: s.min_frame_rate,
                max: s.max_frame_rate,
            },
            bit_rate: CameraRangePair {
                min: s.min_bit_rate,
                max: s.max_bit_rate,
            },
            provenance: provenance.to_string(),
            watermark_enabled: s.watermark_enabled.unwrap_or(false),
            osd_enabled: s.osd_enabled.unwrap_or(false),
            degraded,
            evicted_stream_ids,
            narrowed_by_encoder_budget,
        }
    }

    fn build_video_result_from_envelope(
        stream_id: u16,
        env: &VideoAllocateEnvelope,
        provenance: &str,
        degraded: bool,
        evicted_stream_ids: Option<Vec<u16>>,
        narrowed_by_encoder_budget: Option<VideoBudgetNarrowing>,
    ) -> CameraStartStreamVideoResult {
        CameraStartStreamVideoResult {
            stream_id,
            codec: video_codec_name(env.video_codec),
            resolution: CameraRangePair {
                min: env.min_resolution,
                max: env.max_resolution,
            },
            frame_rate: CameraRangePair {
                min: env.min_frame_rate,
                max: env.max_frame_rate,
            },
            bit_rate: CameraRangePair {
                min: env.min_bit_rate,
                max: env.max_bit_rate,
            },
            provenance: provenance.to_string(),
            watermark_enabled: env.watermark_enabled.unwrap_or(false),
            osd_enabled: env.osd_enabled.unwrap_or(false),
            degraded,
            evicted_stream_ids,
            narrowed_by_encoder_budget,
        }
    }

    #[allow(clippy::too_many_arguments)]
    async fn resolve_audio_stream(
        &self,
        node_id: u64,
        endpoint_id: u16,
        usage: u8,
        cam: &mut CameraEndpointState,
        hints: Option<&CameraAudioHints>,
        sdp: Option<&SdpVideoConstraints>,
        demanded: bool,
    ) -> Result<Option<CameraStartStreamAudioResult>, CameraStreamError> {
        if cam.features.is_stated() && !cam.features.audio {
            if demanded {
                return Err(CameraStreamError::StreamIncompatible(
                    CameraStreamIncompatibleErrorDetails {
                        message: "Camera does not advertise Audio feature".to_string(),
                        reason: "feature".to_string(),
                        track: Some("audio".to_string()),
                        feature: Some("Audio".to_string()),
                        device: Vec::new(),
                        requested: vec!["Audio".to_string()],
                        bound: None,
                        device_status: None,
                    },
                ));
            }
            return Ok(None);
        }

        let Some(ref mic) = cam.microphone_capabilities else {
            if demanded {
                return Err(CameraStreamError::StreamIncompatible(
                    CameraStreamIncompatibleErrorDetails {
                        message: "Camera reports no microphone capabilities".to_string(),
                        reason: "capability".to_string(),
                        track: Some("audio".to_string()),
                        feature: None,
                        device: Vec::new(),
                        requested: Vec::new(),
                        bound: None,
                        device_status: None,
                    },
                ));
            }
            return Ok(None);
        };

        if let Some(sr) = hints.and_then(|h| h.sample_rate) {
            if !mic.supported_sample_rates.contains(&sr) {
                return Err(CameraStreamError::StreamIncompatible(
                    CameraStreamIncompatibleErrorDetails {
                        message: "Requested audio sample_rate is not supported".to_string(),
                        reason: "bounds".to_string(),
                        track: Some("audio".to_string()),
                        feature: None,
                        device: Vec::new(),
                        requested: Vec::new(),
                        bound: Some(CameraStreamBoundDetail {
                            field: "sample_rate".to_string(),
                            requested: sr.to_string(),
                            limit: mic
                                .supported_sample_rates
                                .iter()
                                .map(u32::to_string)
                                .collect::<Vec<_>>()
                                .join(", "),
                        }),
                        device_status: None,
                    },
                ));
            }
        }

        if let Some(ch) = hints.and_then(|h| h.channel_count) {
            if ch > mic.max_number_of_channels {
                return Err(CameraStreamError::StreamIncompatible(
                    CameraStreamIncompatibleErrorDetails {
                        message: "Requested audio channel_count exceeds camera maximum".to_string(),
                        reason: "bounds".to_string(),
                        track: Some("audio".to_string()),
                        feature: None,
                        device: Vec::new(),
                        requested: Vec::new(),
                        bound: Some(CameraStreamBoundDetail {
                            field: "channel_count".to_string(),
                            requested: ch.to_string(),
                            limit: mic.max_number_of_channels.to_string(),
                        }),
                        device_status: None,
                    },
                ));
            }
        }

        let mut codecs = mic.supported_codecs.clone();
        if let Some(sdp_c) = sdp {
            if let MediaDisposition::Receiving {
                codecs: Some(ref offered),
            } = sdp_c.audio
            {
                codecs.retain(|&c| offered.contains(&audio_codec_name(c)));
            }
        }
        if let Some(hint_codecs) = hints.and_then(|h| h.codecs.as_ref()) {
            let upper: Vec<String> = hint_codecs.iter().map(|c| c.to_ascii_uppercase()).collect();
            codecs.retain(|&c| upper.contains(&audio_codec_name(c)));
        }

        let Some(&chosen_codec) = codecs.first() else {
            if demanded {
                return Err(CameraStreamError::StreamIncompatible(
                    CameraStreamIncompatibleErrorDetails {
                        message: "No audio codec in common with camera".to_string(),
                        reason: "codec".to_string(),
                        track: Some("audio".to_string()),
                        feature: None,
                        device: mic
                            .supported_codecs
                            .iter()
                            .copied()
                            .map(audio_codec_name)
                            .collect(),
                        requested: Vec::new(),
                        bound: None,
                        device_status: None,
                    },
                ));
            }
            return Ok(None);
        };

        let channel_count = hints
            .and_then(|h| h.channel_count)
            .unwrap_or(mic.max_number_of_channels);
        let sample_rate = hints
            .and_then(|h| h.sample_rate)
            .or_else(|| mic.supported_sample_rates.iter().copied().max())
            .unwrap_or(48_000);
        let bit_rate = hints
            .and_then(|h| h.bit_rate)
            .unwrap_or(DEFAULT_AUDIO_BIT_RATE);
        let bit_depth = mic.supported_bit_depths.iter().copied().max().unwrap_or(16);

        let server_alloc_audio = self
            .state
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .server_allocated_audio
            .clone();

        if let Some(reused) = cam.allocated_audio_streams.iter().find(|a| {
            server_alloc_audio.contains(&(node_id, endpoint_id, a.audio_stream_id))
                && a.audio_codec == chosen_codec
                && a.channel_count == channel_count
                && a.sample_rate == sample_rate
                && a.bit_rate == bit_rate
        }) {
            return Ok(Some(CameraStartStreamAudioResult {
                stream_id: reused.audio_stream_id,
                codec: audio_codec_name(reused.audio_codec),
                channel_count: reused.channel_count,
                sample_rate: reused.sample_rate,
                bit_rate: reused.bit_rate,
                bit_depth: reused.bit_depth,
                provenance: "reused".to_string(),
            }));
        }

        let env = AudioAllocateEnvelope {
            stream_usage: usage,
            audio_codec: chosen_codec,
            channel_count,
            sample_rate,
            bit_rate,
            bit_depth,
        };
        let stream_id = self
            .io
            .allocate_audio_stream(node_id, endpoint_id, env)
            .await?;
        self.mark_server_allocated(node_id, endpoint_id, "audio", stream_id);

        Ok(Some(CameraStartStreamAudioResult {
            stream_id,
            codec: audio_codec_name(chosen_codec),
            channel_count,
            sample_rate,
            bit_rate,
            bit_depth,
            provenance: "allocated".to_string(),
        }))
    }

    /// Execute `camera_stop_stream` (supporting `webrtc_session_id` or in-flight/established `client_session_key`,
    /// returning `{ ended: false }` when the device responds `NOT_FOUND`).
    pub async fn camera_stop_stream(
        &self,
        node_id: u64,
        endpoint_id: u16,
        connection_id: &str,
        session_ref: CameraSessionReference,
    ) -> Result<CameraStopStreamResult, CameraStreamError> {
        let session_id = match session_ref {
            CameraSessionReference::SessionId(id) => id,
            CameraSessionReference::ClientKey(key) => {
                let maybe_tracked = {
                    let mut st = self.state.lock().unwrap_or_else(|e| e.into_inner());
                    st.active_sessions
                        .values()
                        .find(|s| {
                            s.node_id == node_id
                                && s.endpoint_id == endpoint_id
                                && s.connection_id == connection_id
                                && s.client_session_key.as_deref() == Some(key.as_str())
                        })
                        .map(|s| s.webrtc_session_id)
                        .or_else(|| {
                            st.cancelled_client_keys.insert((
                                node_id,
                                endpoint_id,
                                connection_id.to_string(),
                                key.clone(),
                            ));
                            None
                        })
                };
                let Some(id) = maybe_tracked else {
                    return Ok(CameraStopStreamResult { ended: false });
                };
                id
            }
        };

        let mut fields = serde_json::Map::new();
        fields.insert(
            "webRtcSessionId".to_string(),
            serde_json::Value::Number(serde_json::Number::from(session_id)),
        );
        fields.insert(
            "reason".to_string(),
            serde_json::Value::Number(serde_json::Number::from(2u8)),
        );

        let res = self
            .io
            .invoke_webrtc_provider(node_id, endpoint_id, "EndSession", fields)
            .await;

        let removed = self
            .state
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .active_sessions
            .remove(&(node_id, endpoint_id, session_id));

        match res {
            Ok(_) => {
                if let Some(tracked) = removed {
                    if tracked.connection_id != connection_id {
                        self.event_tx
                            .send(CameraEventNotification::CameraSessionEnded(
                                CameraSessionEndedData {
                                    node_id,
                                    endpoint_id,
                                    webrtc_session_id: session_id,
                                    cause: "other_connection".to_string(),
                                    reason: None,
                                    client_session_key: tracked.client_session_key,
                                },
                            ))
                            .ok();
                    }
                }
                Ok(CameraStopStreamResult { ended: true })
            }
            Err(err) if err.status() == Some(IM_STATUS_NOT_FOUND) => {
                Ok(CameraStopStreamResult { ended: false })
            }
            Err(err) => Err(err),
        }
    }

    /// Execute `camera_provide_answer` (`ProvideAnswer` on `0x0553`).
    pub async fn camera_provide_answer(
        &self,
        node_id: u64,
        endpoint_id: u16,
        webrtc_session_id: u16,
        sdp: String,
    ) -> Result<(), CameraStreamError> {
        if sdp.is_empty() {
            return Err(CameraStreamError::InvalidArguments(
                "camera_provide_answer requires non-empty sdp".to_string(),
            ));
        }
        let mut fields = serde_json::Map::new();
        fields.insert(
            "webRtcSessionId".to_string(),
            serde_json::Value::Number(serde_json::Number::from(webrtc_session_id)),
        );
        fields.insert("sdp".to_string(), serde_json::Value::String(sdp));
        self.io
            .invoke_webrtc_provider(node_id, endpoint_id, "ProvideAnswer", fields)
            .await?;
        Ok(())
    }

    /// Execute `camera_provide_ice_candidates` (queuing up to 64 candidates if `client_session_key`
    /// names a session that is still starting, or sending in `1104`-byte batches if already established).
    pub async fn camera_provide_ice_candidates(
        &self,
        node_id: u64,
        endpoint_id: u16,
        connection_id: &str,
        session_ref: CameraSessionReference,
        candidates: Vec<WebRtcIceCandidate>,
    ) -> Result<(), CameraStreamError> {
        if candidates.is_empty() {
            return Err(CameraStreamError::InvalidArguments(
                "camera_provide_ice_candidates requires at least 1 candidate".to_string(),
            ));
        }

        let session_id = match session_ref {
            CameraSessionReference::SessionId(id) => id,
            CameraSessionReference::ClientKey(ref key) => {
                if self
                    .signalling
                    .queue_candidates(node_id, endpoint_id, key, &candidates)?
                {
                    return Ok(());
                }
                let tracked_id = self
                    .state
                    .lock()
                    .unwrap_or_else(|e| e.into_inner())
                    .active_sessions
                    .values()
                    .find(|s| {
                        s.node_id == node_id
                            && s.endpoint_id == endpoint_id
                            && s.connection_id == connection_id
                            && s.client_session_key.as_deref() == Some(key.as_str())
                    })
                    .map(|s| s.webrtc_session_id);
                let Some(id) = tracked_id else {
                    return Err(CameraStreamError::InvalidArguments(format!(
                        "client_session_key \"{key}\" names no session of this connection that is starting or open on node {node_id} endpoint {endpoint_id}"
                    )));
                };
                id
            }
        };

        for batch in batch_ice_candidates(&candidates) {
            let candidates_json: Vec<serde_json::Value> = batch
                .into_iter()
                .filter_map(|c| serde_json::to_value(c).ok())
                .collect();
            let mut fields = serde_json::Map::new();
            fields.insert(
                "webRtcSessionId".to_string(),
                serde_json::Value::Number(serde_json::Number::from(session_id)),
            );
            fields.insert(
                "iceCandidates".to_string(),
                serde_json::Value::Array(candidates_json),
            );
            self.io
                .invoke_webrtc_provider(node_id, endpoint_id, "ProvideIceCandidates", fields)
                .await?;
        }
        Ok(())
    }

    /// Execute `camera_snapshot` (`CaptureSnapshot` with aspect-ratio-fitted resolution and base64 payload).
    pub async fn camera_snapshot(
        &self,
        req: CameraSnapshotRequest,
    ) -> Result<CameraSnapshotResult, CameraStreamError> {
        let Some(cam) = self
            .io
            .read_camera_state(req.node_id, req.endpoint_id)
            .await?
        else {
            return Err(CameraStreamError::NotSupported(
                CameraNotSupportedErrorDetails {
                    message: "Endpoint does not support camera streaming".to_string(),
                    missing_clusters: vec![CAMERA_AV_STREAM_MANAGEMENT_CLUSTER_ID],
                },
            ));
        };

        if cam.features.is_stated() && !cam.features.snapshot {
            return Err(CameraStreamError::StreamIncompatible(
                CameraStreamIncompatibleErrorDetails {
                    message: "Camera does not advertise Snapshot feature".to_string(),
                    reason: "feature".to_string(),
                    track: None,
                    feature: Some("Snapshot".to_string()),
                    device: Vec::new(),
                    requested: vec!["Snapshot".to_string()],
                    bound: None,
                    device_status: None,
                },
            ));
        }

        let privacy_modes = cam.privacy.active_snapshot_modes();
        if !privacy_modes.is_empty() {
            return Err(CameraStreamError::PrivacyMode(
                CameraPrivacyModeErrorDetails {
                    message: "Camera privacy mode is enabled".to_string(),
                    modes: privacy_modes,
                    device_status: IM_STATUS_INVALID_IN_STATE,
                },
            ));
        }

        let requested_codec = match req.codec.as_deref() {
            Some(c) => Some(image_codec_by_name(c).ok_or_else(|| {
                CameraStreamError::InvalidArguments(format!(
                    "camera_snapshot codec must be an image codec name such as \"JPEG\" or \"HEIC\", not \"{c}\""
                ))
            })?),
            None => None,
        };

        let mut eligible = cam.snapshot_capabilities.clone();
        if let Some(codec) = requested_codec {
            eligible.retain(|c| c.image_codec == codec);
            if eligible.is_empty() {
                return Err(CameraStreamError::StreamIncompatible(
                    CameraStreamIncompatibleErrorDetails {
                        message: "Camera does not support requested snapshot codec".to_string(),
                        reason: "codec".to_string(),
                        track: None,
                        feature: None,
                        device: cam
                            .snapshot_capabilities
                            .iter()
                            .map(|c| image_codec_name(c.image_codec))
                            .collect(),
                        requested: vec![image_codec_name(codec)],
                        bound: None,
                        device_status: None,
                    },
                ));
            }
        }
        if let Some(ceiling) = req.max_resolution {
            eligible.retain(|c| c.resolution.fits_under(ceiling));
            if eligible.is_empty() {
                return Err(CameraStreamError::StreamIncompatible(
                    CameraStreamIncompatibleErrorDetails {
                        message: "No snapshot capability fits under max_resolution".to_string(),
                        reason: "bounds".to_string(),
                        track: None,
                        feature: None,
                        device: Vec::new(),
                        requested: Vec::new(),
                        bound: None,
                        device_status: None,
                    },
                ));
            }
        }

        eligible.sort_by_key(|a| std::cmp::Reverse(a.resolution.pixels()));
        let Some(best_cap) = eligible.first().cloned() else {
            return Err(CameraStreamError::StreamIncompatible(
                CameraStreamIncompatibleErrorDetails {
                    message: "Camera advertises no snapshot capabilities".to_string(),
                    reason: "capability".to_string(),
                    track: None,
                    feature: None,
                    device: Vec::new(),
                    requested: Vec::new(),
                    bound: None,
                    device_status: None,
                },
            ));
        };

        let server_alloc_snap = self
            .state
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .server_allocated_snapshot
            .clone();

        let (stream_id, source_res, provenance) = if let Some(existing) =
            cam.allocated_snapshot_streams.iter().find(|s| {
                s.image_codec == best_cap.image_codec
                    && req
                        .max_resolution
                        .is_none_or(|ceil| s.max_resolution.fits_under(ceil))
            }) {
            let prov = if server_alloc_snap.contains(&(
                req.node_id,
                req.endpoint_id,
                existing.snapshot_stream_id,
            )) {
                "reused"
            } else {
                "adopted"
            };
            (
                existing.snapshot_stream_id,
                existing.max_resolution,
                prov.to_string(),
            )
        } else {
            let env = SnapshotAllocateEnvelope {
                image_codec: best_cap.image_codec,
                max_frame_rate: best_cap.max_frame_rate,
                min_resolution: best_cap.resolution,
                max_resolution: best_cap.resolution,
                quality: SNAPSHOT_QUALITY,
                watermark_enabled: if cam.features.watermark {
                    Some(req.watermark_enabled.unwrap_or(false))
                } else {
                    None
                },
                osd_enabled: if cam.features.on_screen_display {
                    Some(req.osd_enabled.unwrap_or(false))
                } else {
                    None
                },
            };
            let id = self
                .io
                .allocate_snapshot_stream(req.node_id, req.endpoint_id, env)
                .await?;
            self.mark_server_allocated(req.node_id, req.endpoint_id, "snapshot", id);
            (id, best_cap.resolution, "allocated".to_string())
        };

        let req_res = requested_snapshot_resolution(source_res, req.resolution);
        let frame = self
            .io
            .capture_snapshot(req.node_id, req.endpoint_id, stream_id, req_res)
            .await?;

        let degraded = match req.resolution {
            None => frame.resolution.pixels() < best_cap.resolution.pixels(),
            Some(target) => {
                let short_w = target
                    .width
                    .is_none_or(|tw| frame.resolution.width < tw.min(best_cap.resolution.width));
                let short_h = target
                    .height
                    .is_none_or(|th| frame.resolution.height < th.min(best_cap.resolution.height));
                short_w && short_h
            }
        };

        Ok(CameraSnapshotResult {
            data: base64::engine::general_purpose::STANDARD.encode(&frame.data),
            codec: image_codec_name(frame.image_codec),
            resolution: frame.resolution,
            degraded,
            stream_id,
            provenance,
        })
    }

    /// Execute `camera_release_stream`, mapping device `INVALID_IN_STATE` (`0xCB`) to
    /// `ServerErrorCode::CameraStreamInUse` (`104`).
    pub async fn camera_release_stream(
        &self,
        node_id: u64,
        endpoint_id: u16,
        kind: &str,
        stream_id: u16,
    ) -> Result<(), CameraStreamError> {
        let res = match kind {
            "video" => {
                self.io
                    .deallocate_video_stream(node_id, endpoint_id, stream_id)
                    .await
            }
            "audio" => {
                self.io
                    .deallocate_audio_stream(node_id, endpoint_id, stream_id)
                    .await
            }
            "snapshot" => {
                self.io
                    .deallocate_snapshot_stream(node_id, endpoint_id, stream_id)
                    .await
            }
            _ => {
                return Err(CameraStreamError::InvalidArguments(
                    "camera_release_stream requires kind to be \"video\", \"audio\", or \"snapshot\""
                        .to_string(),
                ));
            }
        };

        match res {
            Ok(()) => {
                let mut st = self.state.lock().unwrap_or_else(|e| e.into_inner());
                match kind {
                    "video" => {
                        st.server_allocated_video
                            .remove(&(node_id, endpoint_id, stream_id));
                    }
                    "audio" => {
                        st.server_allocated_audio
                            .remove(&(node_id, endpoint_id, stream_id));
                    }
                    "snapshot" => {
                        st.server_allocated_snapshot
                            .remove(&(node_id, endpoint_id, stream_id));
                    }
                    _ => {}
                }
                Ok(())
            }
            Err(err) if err.status() == Some(IM_STATUS_INVALID_IN_STATE) => {
                let ref_count = self
                    .io
                    .read_camera_state(node_id, endpoint_id)
                    .await
                    .ok()
                    .flatten()
                    .and_then(|cam| match kind {
                        "video" => cam
                            .allocated_video_streams
                            .iter()
                            .find(|s| s.video_stream_id == stream_id)
                            .map(|s| s.reference_count),
                        "audio" => cam
                            .allocated_audio_streams
                            .iter()
                            .find(|s| s.audio_stream_id == stream_id)
                            .map(|s| s.reference_count),
                        "snapshot" => cam
                            .allocated_snapshot_streams
                            .iter()
                            .find(|s| s.snapshot_stream_id == stream_id)
                            .map(|s| s.reference_count),
                        _ => None,
                    });
                Err(CameraStreamError::StreamInUse(
                    CameraStreamInUseErrorDetails {
                        message: "Stream is in use and cannot be released".to_string(),
                        stream_id,
                        reference_count: ref_count,
                    },
                ))
            }
            Err(err) => Err(err),
        }
    }

    /// Execute `send_webrtc_provider_command` (`ProvideOffer`, `SolicitOffer`, `ProvideAnswer`,
    /// `ProvideIceCandidates`), with case/separator-insensitive argument normalization,
    /// `originatingEndpointId` injection, cluster revision `< 2` stream ID reconciliation,
    /// and optional one-shot `TimeSyncManager` retry when a `ProvideOffer` with `stuns:`/`turns:`
    /// fails with `INVALID_IN_STATE`.
    pub async fn send_webrtc_provider_command<C: TimeSyncConnector>(
        &self,
        node_id: u64,
        endpoint_id: u16,
        command_name: &str,
        payload: &serde_json::Value,
        time_sync: Option<&TimeSyncManager<C>>,
    ) -> Result<serde_json::Value, CameraStreamError> {
        let mut fields = normalize_webrtc_provider_payload(command_name, payload)?;
        let is_establishing = matches!(command_name, "ProvideOffer" | "SolicitOffer");

        if is_establishing {
            let cluster_rev = self
                .io
                .read_camera_state(node_id, endpoint_id)
                .await
                .ok()
                .flatten()
                .and_then(|s| s.webrtc_provider_cluster_revision);
            fields.insert(
                "originatingEndpointId".to_string(),
                serde_json::Value::Number(serde_json::Number::from(1u16)),
            );
            select_webrtc_stream_fields(&mut fields, cluster_rev)?;
        }

        let sdp_or_ice_text = serde_json::to_string(&fields).unwrap_or_default();

        match self
            .io
            .invoke_webrtc_provider(node_id, endpoint_id, command_name, fields.clone())
            .await
        {
            Ok(resp) => {
                if matches!(command_name, "ProvideAnswer" | "ProvideIceCandidates") {
                    Ok(serde_json::Value::Null)
                } else {
                    Ok(resp)
                }
            }
            Err(first_err) => {
                if command_name == "ProvideOffer" {
                    if let Some(ts) = time_sync {
                        if ts
                            .sync_before_webrtc_retry(node_id, &sdp_or_ice_text, first_err.status())
                            .await
                        {
                            let retry_resp = self
                                .io
                                .invoke_webrtc_provider(node_id, endpoint_id, command_name, fields)
                                .await?;
                            return Ok(retry_resp);
                        }
                    }
                }
                Err(first_err)
            }
        }
    }
}
