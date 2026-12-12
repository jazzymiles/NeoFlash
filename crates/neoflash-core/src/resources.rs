//! Portable, immutable document bytes. Logical resource paths never access files.
use crate::Id;
use crate::timeline_video::VideoDeploymentMode;
use base64::{Engine, engine::general_purpose::STANDARD};
use serde::{Deserialize, Serialize};
use std::sync::Arc;

pub const MAX_RESOURCE_BYTES: usize = 16 * 1024 * 1024;
pub const MAX_RESOURCE_TOTAL_BYTES: usize = 64 * 1024 * 1024;
pub const MAX_RESOURCES: usize = 1024;
/// Includes base64 expansion of resources and the existing authoring document.
pub const MAX_PROJECT_JSON_BYTES: usize = 128 * 1024 * 1024;
const MAX_ENCODED_RESOURCE_BYTES: usize = MAX_RESOURCE_BYTES.div_ceil(3) * 4;
pub(crate) const MAX_ENCODED_TOTAL_BYTES: usize =
    MAX_RESOURCE_TOTAL_BYTES.div_ceil(3) * 4 + MAX_RESOURCES * 4;

/// Maximum decoded byte size of a single binary resource inside an `NFLASHB1` bundle (`128 MiB`).
pub const MAX_BUNDLE_RESOURCE_BYTES: usize = 128 * 1024 * 1024;
/// Maximum combined decoded byte size of all resources inside an `NFLASHB1` bundle (`512 MiB`).
pub const MAX_BUNDLE_RESOURCE_TOTAL_BYTES: usize = 512 * 1024 * 1024;
/// Maximum number of resources inside an `NFLASHB1` bundle (`4096`).
pub const MAX_BUNDLE_RESOURCES: usize = 4096;
/// Maximum total container byte size of an `NFLASHB1` `.nflash` bundle (`640 MiB`).
pub const MAX_NFLASH_BUNDLE_BYTES: usize = 640 * 1024 * 1024;
const MAX_ENCODED_BUNDLE_RESOURCE_BYTES: usize = MAX_BUNDLE_RESOURCE_BYTES.div_ceil(3) * 4;
pub(crate) const MAX_ENCODED_BUNDLE_TOTAL_BYTES: usize =
    MAX_BUNDLE_RESOURCE_TOTAL_BYTES.div_ceil(3) * 4 + MAX_BUNDLE_RESOURCES * 4;

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum SoundCompression {
    /// Follow the project-wide publish audio policy (`PublishOptions.audio`).
    #[default]
    Default,
    /// Publish source audio bytes without re-encoding.
    Original,
    /// Re-encode to MPEG Layer III CBR at publish time.
    Mp3,
    /// Re-encode to 16-bit PCM RIFF/WAVE at publish time.
    Wav,
}

impl SoundCompression {
    pub const ALL: [Self; 4] = [Self::Mp3, Self::Default, Self::Wav, Self::Original];

    pub const fn label(self) -> &'static str {
        match self {
            Self::Default => "Default",
            Self::Original => "Original",
            Self::Mp3 => "MP3",
            Self::Wav => "WAV (PCM)",
        }
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum SoundExportQuality {
    Fast,
    Medium,
    #[default]
    Best,
}

impl SoundExportQuality {
    pub const ALL: [Self; 3] = [Self::Fast, Self::Medium, Self::Best];

    pub const fn label(self) -> &'static str {
        match self {
            Self::Fast => "Fast",
            Self::Medium => "Medium",
            Self::Best => "Best",
        }
    }
}

pub const VALID_AUDIO_BIT_RATES_KBPS: [u32; 7] = [64, 96, 128, 160, 192, 256, 320];
pub const VALID_JPEG_QUALITY_RANGE: std::ops::RangeInclusive<u8> = 0..=100;

const fn default_audio_bit_rate_kbps() -> u32 {
    128
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct SoundExportSettings {
    #[serde(default)]
    pub compression: SoundCompression,
    #[serde(default = "default_audio_bit_rate_kbps")]
    pub bit_rate_kbps: u32,
    #[serde(default)]
    pub quality: SoundExportQuality,
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub convert_to_mono: bool,
}

impl Default for SoundExportSettings {
    fn default() -> Self {
        Self {
            compression: SoundCompression::Default,
            bit_rate_kbps: 128,
            quality: SoundExportQuality::Best,
            convert_to_mono: false,
        }
    }
}

impl SoundExportSettings {
    pub const fn mp3_default() -> Self {
        Self {
            compression: SoundCompression::Mp3,
            bit_rate_kbps: 128,
            quality: SoundExportQuality::Best,
            convert_to_mono: false,
        }
    }

    pub fn is_default(&self) -> bool {
        *self == Self::default()
    }

    pub fn is_valid_bit_rate(kbps: u32) -> bool {
        VALID_AUDIO_BIT_RATES_KBPS.contains(&kbps)
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum BitmapCompression {
    #[default]
    PhotoJpeg,
    LosslessPng,
    Webp,
}

impl BitmapCompression {
    pub const ALL: [Self; 3] = [Self::PhotoJpeg, Self::LosslessPng, Self::Webp];

    pub const fn label(self) -> &'static str {
        match self {
            Self::PhotoJpeg => "Photo (JPEG)",
            Self::LosslessPng => "Lossless (PNG/GIF)",
            Self::Webp => "WebP (Lossless)",
        }
    }
}

const fn default_true() -> bool {
    true
}

fn is_true(v: &bool) -> bool {
    *v
}

const fn default_jpeg_quality() -> u8 {
    80
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct BitmapExportSettings {
    #[serde(default)]
    pub compression: BitmapCompression,
    #[serde(default = "default_true", skip_serializing_if = "is_true")]
    pub use_imported_jpeg_data: bool,
    #[serde(default = "default_jpeg_quality")]
    pub jpeg_quality: u8,
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub allow_smoothing: bool,
}

impl Default for BitmapExportSettings {
    fn default() -> Self {
        Self {
            compression: BitmapCompression::PhotoJpeg,
            use_imported_jpeg_data: true,
            jpeg_quality: 80,
            allow_smoothing: false,
        }
    }
}

impl BitmapExportSettings {
    pub const fn lossless_default() -> Self {
        Self {
            compression: BitmapCompression::LosslessPng,
            use_imported_jpeg_data: true,
            jpeg_quality: 80,
            allow_smoothing: false,
        }
    }

    pub const fn webp_default() -> Self {
        Self {
            compression: BitmapCompression::Webp,
            use_imported_jpeg_data: true,
            jpeg_quality: 80,
            allow_smoothing: false,
        }
    }

    pub fn is_default(&self) -> bool {
        *self == Self::default()
    }
}

/// Resource-level deployment source metadata for a video Library item (`ED-02`).
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct ResourceVideoSource {
    #[serde(default)]
    pub deployment: VideoDeploymentMode,
    pub source_url_or_path: String,
}

fn shared_empty_bytes() -> Arc<[u8]> {
    static EMPTY: std::sync::OnceLock<Arc<[u8]>> = std::sync::OnceLock::new();
    EMPTY.get_or_init(|| Arc::from(&[][..])).clone()
}

/// Zero-copy in-memory binary resource payload (`Arc<[u8]>`) that serializes to and from
/// canonical standard base64 in JSON without storing 33%-inflated base64 strings on the heap.
///
/// Uncanonical or over-budget base64 strings loaded through `From<&str>` or `Deserialize` are
/// retained in `PayloadRepr::InvalidBase64` only so [`Project::validate`] and
/// [`ResourceUnit::decoded_bytes`] report the exact canonical-base64 diagnostics.
#[derive(Clone, Debug)]
pub struct ResourcePayload(PayloadRepr);

#[derive(Clone, Debug)]
enum PayloadRepr {
    Bytes(Arc<[u8]>),
    InvalidBase64(Arc<str>),
}

impl ResourcePayload {
    #[must_use]
    pub fn empty() -> Self {
        Self(PayloadRepr::Bytes(shared_empty_bytes()))
    }

    #[must_use]
    pub fn from_bytes(bytes: impl Into<Arc<[u8]>>) -> Self {
        let arc: Arc<[u8]> = bytes.into();
        if arc.is_empty() {
            Self::empty()
        } else {
            Self(PayloadRepr::Bytes(arc))
        }
    }

    #[must_use]
    pub fn from_base64(encoded: &str) -> Self {
        if encoded.is_empty() {
            return Self::empty();
        }
        if encoded.len() <= MAX_ENCODED_BUNDLE_RESOURCE_BYTES
            && let Ok(decoded) = STANDARD.decode(encoded.as_bytes())
        {
            return Self::from_bytes(decoded);
        }
        Self(PayloadRepr::InvalidBase64(Arc::from(encoded)))
    }

    #[must_use]
    pub fn is_empty(&self) -> bool {
        match &self.0 {
            PayloadRepr::Bytes(bytes) => bytes.is_empty(),
            PayloadRepr::InvalidBase64(raw) => raw.is_empty(),
        }
    }

    /// Canonical base64 byte length (`ceil(raw_len / 3) * 4`) in `O(1)`.
    #[must_use]
    pub fn len(&self) -> usize {
        match &self.0 {
            PayloadRepr::Bytes(bytes) => bytes.len().div_ceil(3) * 4,
            PayloadRepr::InvalidBase64(raw) => raw.len(),
        }
    }

    /// Exact decoded byte length when valid canonical bytes are held in memory.
    #[must_use]
    pub fn decoded_len(&self) -> Option<usize> {
        match &self.0 {
            PayloadRepr::Bytes(bytes) => Some(bytes.len()),
            PayloadRepr::InvalidBase64(_) => None,
        }
    }

    /// Shared `Arc<[u8]>` backing buffer when canonical bytes are held in memory.
    #[must_use]
    pub fn shared_bytes(&self) -> Option<&Arc<[u8]>> {
        match &self.0 {
            PayloadRepr::Bytes(bytes) => Some(bytes),
            PayloadRepr::InvalidBase64(_) => None,
        }
    }

    /// Zero-copy slice of the decoded resource bytes when valid.
    pub fn as_decoded_slice(&self) -> Result<&[u8], ResourceError> {
        match &self.0 {
            PayloadRepr::Bytes(bytes) => Ok(bytes.as_ref()),
            PayloadRepr::InvalidBase64(raw) => {
                let Err(error) = STANDARD.decode(raw.as_bytes()) else {
                    return Err(ResourceError(
                        "encoded resource exceeds the 128 MiB decoded limit".into(),
                    ));
                };
                Err(ResourceError(format!(
                    "data_base64 must be canonical standard base64: {error}"
                )))
            }
        }
    }

    /// Pointer-identity comparison on the underlying `Arc` allocation (`O(1)`).
    #[must_use]
    pub fn ptr_eq(a: &Self, b: &Self) -> bool {
        match (&a.0, &b.0) {
            (PayloadRepr::Bytes(x), PayloadRepr::Bytes(y)) => Arc::ptr_eq(x, y),
            (PayloadRepr::InvalidBase64(x), PayloadRepr::InvalidBase64(y)) => Arc::ptr_eq(x, y),
            _ => false,
        }
    }

    /// Stable data pointer of the underlying `Arc` allocation for fast cache keys.
    #[must_use]
    pub fn as_ptr(&self) -> *const u8 {
        match &self.0 {
            PayloadRepr::Bytes(bytes) => Arc::as_ptr(bytes).cast::<u8>(),
            PayloadRepr::InvalidBase64(raw) => Arc::as_ptr(raw).cast::<u8>(),
        }
    }

    /// Materialize the canonical standard base64 string on demand.
    #[must_use]
    pub fn to_base64_string(&self) -> String {
        match &self.0 {
            PayloadRepr::Bytes(bytes) if bytes.is_empty() => String::new(),
            PayloadRepr::Bytes(bytes) => STANDARD.encode(bytes.as_ref()),
            PayloadRepr::InvalidBase64(raw) => raw.to_string(),
        }
    }
}

impl Default for ResourcePayload {
    fn default() -> Self {
        Self::empty()
    }
}

impl PartialEq for ResourcePayload {
    fn eq(&self, other: &Self) -> bool {
        match (&self.0, &other.0) {
            (PayloadRepr::Bytes(a), PayloadRepr::Bytes(b)) => Arc::ptr_eq(a, b) || **a == **b,
            (PayloadRepr::InvalidBase64(a), PayloadRepr::InvalidBase64(b)) => {
                Arc::ptr_eq(a, b) || **a == **b
            }
            _ => false,
        }
    }
}

impl Eq for ResourcePayload {}

impl std::hash::Hash for ResourcePayload {
    fn hash<H: std::hash::Hasher>(&self, state: &mut H) {
        match &self.0 {
            PayloadRepr::Bytes(bytes) => {
                0u8.hash(state);
                bytes.as_ref().hash(state);
            }
            PayloadRepr::InvalidBase64(raw) => {
                1u8.hash(state);
                raw.as_ref().hash(state);
            }
        }
    }
}

impl PartialOrd for ResourcePayload {
    fn partial_cmp(&self, other: &Self) -> Option<std::cmp::Ordering> {
        Some(self.cmp(other))
    }
}

impl Ord for ResourcePayload {
    fn cmp(&self, other: &Self) -> std::cmp::Ordering {
        match (&self.0, &other.0) {
            (PayloadRepr::Bytes(a), PayloadRepr::Bytes(b)) => a.as_ref().cmp(b.as_ref()),
            (PayloadRepr::InvalidBase64(a), PayloadRepr::InvalidBase64(b)) => {
                a.as_ref().cmp(b.as_ref())
            }
            (PayloadRepr::Bytes(_), PayloadRepr::InvalidBase64(_)) => std::cmp::Ordering::Less,
            (PayloadRepr::InvalidBase64(_), PayloadRepr::Bytes(_)) => std::cmp::Ordering::Greater,
        }
    }
}

impl std::fmt::Display for ResourcePayload {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match &self.0 {
            PayloadRepr::Bytes(bytes) => std::fmt::Display::fmt(
                &base64::display::Base64Display::new(bytes.as_ref(), &STANDARD),
                f,
            ),
            PayloadRepr::InvalidBase64(raw) => f.write_str(raw),
        }
    }
}

impl Serialize for ResourcePayload {
    fn serialize<S: serde::Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        match &self.0 {
            PayloadRepr::Bytes(bytes) if bytes.is_empty() => serializer.serialize_str(""),
            PayloadRepr::Bytes(_) => serializer.collect_str(self),
            PayloadRepr::InvalidBase64(raw) => serializer.serialize_str(raw),
        }
    }
}

impl<'de> Deserialize<'de> for ResourcePayload {
    fn deserialize<D: serde::Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        struct PayloadVisitor;

        impl serde::de::Visitor<'_> for PayloadVisitor {
            type Value = ResourcePayload;

            fn expecting(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
                formatter.write_str("a standard base64 string")
            }

            fn visit_str<E: serde::de::Error>(self, v: &str) -> Result<Self::Value, E> {
                Ok(ResourcePayload::from_base64(v))
            }
        }

        deserializer.deserialize_str(PayloadVisitor)
    }
}

impl From<&[u8]> for ResourcePayload {
    fn from(bytes: &[u8]) -> Self {
        Self::from_bytes(bytes)
    }
}

impl From<Vec<u8>> for ResourcePayload {
    fn from(bytes: Vec<u8>) -> Self {
        Self::from_bytes(bytes)
    }
}

impl From<Arc<[u8]>> for ResourcePayload {
    fn from(bytes: Arc<[u8]>) -> Self {
        Self::from_bytes(bytes)
    }
}

impl From<&str> for ResourcePayload {
    fn from(encoded: &str) -> Self {
        Self::from_base64(encoded)
    }
}

impl From<String> for ResourcePayload {
    fn from(encoded: String) -> Self {
        Self::from_base64(&encoded)
    }
}

impl From<&String> for ResourcePayload {
    fn from(encoded: &String) -> Self {
        Self::from_base64(encoded)
    }
}

impl From<Arc<str>> for ResourcePayload {
    fn from(encoded: Arc<str>) -> Self {
        if encoded.is_empty() {
            return Self::empty();
        }
        if encoded.len() <= MAX_ENCODED_BUNDLE_RESOURCE_BYTES
            && let Ok(decoded) = STANDARD.decode(encoded.as_bytes())
        {
            return Self::from_bytes(decoded);
        }
        Self(PayloadRepr::InvalidBase64(encoded))
    }
}

#[derive(Clone, Debug, Eq, Serialize, Deserialize)]
pub struct ResourceUnit {
    pub id: Id,
    pub path: String,
    pub media_type: String,
    /// Shared zero-copy raw bytes (`Arc<[u8]>`) in memory; serialized as canonical JSON base64.
    pub data_base64: ResourcePayload,
    /// Optional per-resource publish audio compression settings (document version 9).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub audio_export: Option<SoundExportSettings>,
    /// Optional per-resource publish bitmap compression settings (document version 9).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub bitmap_export: Option<BitmapExportSettings>,
    /// Optional per-resource video deployment source metadata (`ED-02`).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub video_source: Option<ResourceVideoSource>,
}

impl PartialEq for ResourceUnit {
    fn eq(&self, other: &Self) -> bool {
        self.id == other.id
            && self.path == other.path
            && self.media_type == other.media_type
            && self.audio_export == other.audio_export
            && self.bitmap_export == other.bitmap_export
            && self.video_source == other.video_source
            && self.data_base64 == other.data_base64
    }
}

#[derive(Clone, Debug, PartialEq, Eq, thiserror::Error)]
#[error("Invalid project resource: {0}")]
pub struct ResourceError(pub String);

impl ResourceUnit {
    pub fn from_bytes(
        id: impl Into<Id>,
        path: impl Into<String>,
        media_type: impl Into<String>,
        bytes: &[u8],
    ) -> Result<Self, ResourceError> {
        if bytes.len() > MAX_RESOURCE_BYTES {
            return Err(ResourceError("decoded resource exceeds 16 MiB".into()));
        }
        let mut result = Self {
            id: id.into(),
            path: path.into(),
            media_type: media_type.into(),
            data_base64: ResourcePayload::empty(),
            audio_export: None,
            bitmap_export: None,
            video_source: None,
        };
        result.validate_metadata()?;
        result.data_base64 = ResourcePayload::from_bytes(bytes);
        Ok(result)
    }

    /// Construct a `ResourceUnit` up to `MAX_BUNDLE_RESOURCE_BYTES` (`128 MiB`) for large
    /// `.nflash` bundle persistence (`NFLASHB1`).
    pub fn new_large(
        id: impl Into<Id>,
        path: impl Into<String>,
        media_type: impl Into<String>,
        bytes: &[u8],
    ) -> Result<Self, ResourceError> {
        if bytes.len() > MAX_BUNDLE_RESOURCE_BYTES {
            return Err(ResourceError(
                "decoded bundle resource exceeds 128 MiB".into(),
            ));
        }
        let mut result = Self {
            id: id.into(),
            path: path.into(),
            media_type: media_type.into(),
            data_base64: ResourcePayload::empty(),
            audio_export: None,
            bitmap_export: None,
            video_source: None,
        };
        result.validate_metadata()?;
        result.data_base64 = ResourcePayload::from_bytes(bytes);
        Ok(result)
    }

    /// Construct a video `ResourceUnit` with explicit `ResourceVideoSource` deployment metadata
    /// and empty inline payload (`External` or `Progressive` Library video items).
    pub fn new_video_source(
        id: impl Into<Id>,
        path: impl Into<String>,
        media_type: impl Into<String>,
        deployment: VideoDeploymentMode,
        source_url_or_path: impl Into<String>,
    ) -> Result<Self, ResourceError> {
        let result = Self {
            id: id.into(),
            path: path.into(),
            media_type: media_type.into(),
            data_base64: ResourcePayload::empty(),
            audio_export: None,
            bitmap_export: None,
            video_source: Some(ResourceVideoSource {
                deployment,
                source_url_or_path: source_url_or_path.into(),
            }),
        };
        result.validate_metadata()?;
        Ok(result)
    }

    // Older projects store the external path or stream URL directly in the
    // resource path. That path is part of the asset, even with no inline bytes.
    fn video_reference(&self) -> Option<(VideoDeploymentMode, &str)> {
        if let Some(source) = &self.video_source {
            return Some((source.deployment, &source.source_url_or_path));
        }
        if !self.is_video() || !self.data_base64.is_empty() {
            return None;
        }
        let mode = if self.path.contains("://") {
            VideoDeploymentMode::Progressive
        } else {
            VideoDeploymentMode::External
        };
        Some((mode, &self.path))
    }

    /// Whether a cross-document import can reuse this asset without changing
    /// the media it plays or the export settings of either document.
    #[must_use]
    pub fn same_asset(&self, other: &Self) -> bool {
        self.media_type == other.media_type
            && self.audio_export == other.audio_export
            && self.bitmap_export == other.bitmap_export
            && self.video_reference() == other.video_reference()
            && (!self.data_base64.is_empty() || self.is_video() || self.path == other.path)
            && self.data_base64 == other.data_base64
    }

    /// Copy an asset under a fresh identity, reserving its lowercase logical
    /// path in the destination. A renamed video must still play its original source.
    #[must_use]
    pub fn copy_for_import(
        &self,
        id: Id,
        occupied_paths: &mut std::collections::HashSet<String>,
    ) -> Self {
        let mut copy = self.clone();
        copy.id = id;
        if occupied_paths.insert(self.path.to_lowercase()) {
            return copy;
        }
        if copy.video_source.is_none()
            && let Some((deployment, source)) = self.video_reference()
        {
            copy.video_source = Some(ResourceVideoSource {
                deployment,
                source_url_or_path: source.to_owned(),
            });
        }
        let (stem, extension) = self
            .path
            .rfind('.')
            .filter(|&dot| !self.path[dot..].contains('/'))
            .map_or((self.path.as_str(), ""), |dot| self.path.split_at(dot));
        let mut n = 2;
        loop {
            let mut path = format!("{stem}-{n}{extension}");
            // A URL is a source, never a filename to edit. Keep the new
            // library path portable even for a maximum-length original.
            if self.path.contains("://") || path.len() > 1024 {
                path = format!("asset-{n}");
            }
            if occupied_paths.insert(path.to_lowercase()) {
                copy.path = path;
                return copy;
            }
            n += 1;
        }
    }

    /// Audio resources (`audio/*`) can be attached to keyframes as timeline sounds.
    pub fn is_audio(&self) -> bool {
        self.media_type
            .get(..6)
            .is_some_and(|prefix| prefix.eq_ignore_ascii_case("audio/"))
    }

    /// Image resources (`image/*`) can be placed as bitmaps or used in bitmap fills.
    pub fn is_image(&self) -> bool {
        self.media_type
            .get(..6)
            .is_some_and(|prefix| prefix.eq_ignore_ascii_case("image/"))
    }

    /// Video resources (`video/*`) can be attached to authored timeline video spans.
    pub fn is_video(&self) -> bool {
        self.media_type
            .get(..6)
            .is_some_and(|prefix| prefix.eq_ignore_ascii_case("video/"))
    }

    /// O(1) decoded length for canonical data in a validated document. This is
    /// not a validator; use decoded_slice() / decoded_bytes() when handling untrusted data.
    pub fn byte_len(&self) -> usize {
        match &self.data_base64.0 {
            PayloadRepr::Bytes(bytes) => bytes.len(),
            PayloadRepr::InvalidBase64(raw) => {
                let padding = usize::from(raw.ends_with('=')) + usize::from(raw.ends_with("=="));
                (raw.len() / 4 * 3).saturating_sub(padding)
            }
        }
    }

    /// Zero-copy slice of canonical resource bytes bounded by `MAX_RESOURCE_BYTES` (`16 MiB`).
    pub fn decoded_slice(&self) -> Result<&[u8], ResourceError> {
        if self.data_base64.len() > MAX_ENCODED_RESOURCE_BYTES {
            return Err(ResourceError(
                "encoded resource exceeds the 16 MiB decoded limit".into(),
            ));
        }
        let bytes = self.data_base64.as_decoded_slice()?;
        if bytes.len() > MAX_RESOURCE_BYTES {
            return Err(ResourceError("decoded resource exceeds 16 MiB".into()));
        }
        Ok(bytes)
    }

    /// Zero-copy slice of canonical bundle resource bytes bounded by `MAX_BUNDLE_RESOURCE_BYTES` (`128 MiB`).
    pub fn decoded_bundle_slice(&self) -> Result<&[u8], ResourceError> {
        if self.data_base64.len() > MAX_ENCODED_BUNDLE_RESOURCE_BYTES {
            return Err(ResourceError(
                "encoded resource exceeds the 128 MiB decoded limit".into(),
            ));
        }
        let bytes = self.data_base64.as_decoded_slice()?;
        if bytes.len() > MAX_BUNDLE_RESOURCE_BYTES {
            return Err(ResourceError("decoded resource exceeds 128 MiB".into()));
        }
        Ok(bytes)
    }

    /// Strict standard alphabet, required canonical padding and zero trailing bits.
    /// Preflight encoded size bounds the allocation even for untrusted JSON data.
    pub fn decoded_bytes(&self) -> Result<Vec<u8>, ResourceError> {
        self.decoded_slice().map(<[u8]>::to_vec)
    }

    /// Decode a bundle-backed resource up to `MAX_BUNDLE_RESOURCE_BYTES` (`128 MiB`).
    pub fn decoded_bundle_bytes(&self) -> Result<Vec<u8>, ResourceError> {
        self.decoded_bundle_slice().map(<[u8]>::to_vec)
    }

    /// Validate canonical standard base64 and return the exact decoded byte count in `O(1)`
    /// for in-memory `Bytes` payloads (falling back to bounded chunk verification for raw input).
    pub(crate) fn decoded_len_checked(
        &self,
        max_decoded_bytes: usize,
    ) -> Result<usize, ResourceError> {
        let max_encoded = max_decoded_bytes.div_ceil(3) * 4;
        let limit_mib = max_decoded_bytes / (1024 * 1024);
        if self.data_base64.len() > max_encoded {
            return Err(ResourceError(format!(
                "encoded resource exceeds the {limit_mib} MiB decoded limit"
            )));
        }
        match &self.data_base64.0 {
            PayloadRepr::Bytes(bytes) => {
                if bytes.len() > max_decoded_bytes {
                    return Err(ResourceError(format!(
                        "decoded resource exceeds {limit_mib} MiB"
                    )));
                }
                Ok(bytes.len())
            }
            PayloadRepr::InvalidBase64(raw_str) => {
                let raw = raw_str.as_bytes();
                if raw.is_empty() {
                    return Ok(0);
                }
                const CHUNK_ENC: usize = 65_536;
                let mut scratch = [0u8; CHUNK_ENC / 4 * 3];
                let mut total = 0usize;
                let mut offset = 0usize;
                while offset + CHUNK_ENC < raw.len() {
                    let chunk = &raw[offset..offset + CHUNK_ENC];
                    if chunk.contains(&b'=') {
                        return Err(ResourceError(
                            "data_base64 must be canonical standard base64: padding before final quantum"
                                .into(),
                        ));
                    }
                    let n = STANDARD
                        .decode_slice(chunk, &mut scratch)
                        .map_err(|error| {
                            ResourceError(format!(
                                "data_base64 must be canonical standard base64: {error}"
                            ))
                        })?;
                    total = total.saturating_add(n);
                    offset += CHUNK_ENC;
                }
                let tail = &raw[offset..];
                let n = STANDARD.decode_slice(tail, &mut scratch).map_err(|error| {
                    ResourceError(format!(
                        "data_base64 must be canonical standard base64: {error}"
                    ))
                })?;
                total = total.saturating_add(n);
                if total > max_decoded_bytes {
                    return Err(ResourceError(format!(
                        "decoded resource exceeds {limit_mib} MiB"
                    )));
                }
                Ok(total)
            }
        }
    }

    pub(crate) fn validate_metadata(&self) -> Result<(), ResourceError> {
        if self.id.is_empty() || self.id.len() > 256 || self.id.contains('\0') {
            return Err(ResourceError(
                "identity must be nonempty, <=256 bytes, without NUL".into(),
            ));
        }
        if self.path.len() > 1024
            || self.path.contains(['\\', ':', '?', '#'])
            || self.path.chars().any(char::is_control)
            || self
                .path
                .split('/')
                .any(|part| part.is_empty() || matches!(part, "." | ".."))
        {
            return Err(ResourceError("path must be a normalized relative path of at most 1024 UTF-8 bytes without query, fragment, control characters or traversal".into()));
        }
        self.validate_media_type()
    }

    pub(crate) fn validate_media_type(&self) -> Result<(), ResourceError> {
        let token = |part: &str| {
            !part.is_empty()
                && part
                    .bytes()
                    .all(|byte| byte.is_ascii_alphanumeric() || b"!#$%&'+-.^_`|~".contains(&byte))
        };
        let valid_type = self
            .media_type
            .split_once('/')
            .is_some_and(|(a, b)| token(a) && token(b));
        if self.media_type.len() > 255 || !valid_type {
            return Err(ResourceError("media_type must be an ASCII type/subtype token without parameters, at most 255 bytes".into()));
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn resource_unit_eq_uses_arc_ptr_short_circuit_and_content_fallback() {
        let payload = vec![0xAB; 64 * 1024];
        let unit_a =
            ResourceUnit::from_bytes("res-hero", "images/hero.png", "image/png", &payload).unwrap();
        let unit_clone = unit_a.clone();
        assert!(ResourcePayload::ptr_eq(
            &unit_a.data_base64,
            &unit_clone.data_base64
        ));
        assert_eq!(unit_a, unit_clone);

        // Distinct Arc<[u8]> allocation with identical raw bytes must still compare equal.
        let mut distinct_arc = unit_a.clone();
        distinct_arc.data_base64 = ResourcePayload::from_bytes(payload.clone());
        assert!(!ResourcePayload::ptr_eq(
            &unit_a.data_base64,
            &distinct_arc.data_base64
        ));
        assert_eq!(unit_a, distinct_arc);

        // Mutations to metadata, export settings, or payload bytes must compare unequal.
        let mut diff_id = unit_a.clone();
        diff_id.id = "res-other".into();
        assert_ne!(unit_a, diff_id);

        let mut diff_path = unit_a.clone();
        diff_path.path = "images/alt.png".into();
        assert_ne!(unit_a, diff_path);

        let mut diff_media = unit_a.clone();
        diff_media.media_type = "image/webp".into();
        assert_ne!(unit_a, diff_media);

        let mut diff_audio = unit_a.clone();
        diff_audio.audio_export = Some(SoundExportSettings::mp3_default());
        assert_ne!(unit_a, diff_audio);

        let mut diff_bitmap = unit_a.clone();
        diff_bitmap.bitmap_export = Some(BitmapExportSettings::lossless_default());
        assert_ne!(unit_a, diff_bitmap);

        let unit_diff_bytes =
            ResourceUnit::from_bytes("res-hero", "images/hero.png", "image/png", &[0xCD; 64])
                .unwrap();
        assert_ne!(unit_a, unit_diff_bytes);
    }

    #[test]
    fn resource_payload_stores_canonical_raw_bytes_and_streams_json_base64() {
        for raw_len in [0usize, 1, 2, 3, 4, 5, 4097] {
            let raw: Vec<u8> = (0..raw_len).map(|i| (i * 37 + 11) as u8).collect();
            let unit = ResourceUnit::from_bytes(
                "res-bin",
                "data/blob.bin",
                "application/octet-stream",
                &raw,
            )
            .unwrap();
            assert_eq!(unit.byte_len(), raw_len);
            assert_eq!(unit.data_base64.decoded_len(), Some(raw_len));
            assert_eq!(unit.data_base64.len(), raw_len.div_ceil(3) * 4);
            assert_eq!(unit.decoded_slice().unwrap(), raw.as_slice());

            let expected_b64 = STANDARD.encode(&raw);
            assert_eq!(unit.data_base64.to_string(), expected_b64);
            assert_eq!(unit.data_base64.to_base64_string(), expected_b64);

            let json = serde_json::to_string(&unit).unwrap();
            let restored: ResourceUnit = serde_json::from_str(&json).unwrap();
            assert_eq!(restored, unit);
            assert_eq!(restored.decoded_slice().unwrap(), raw.as_slice());
            assert_eq!(restored.data_base64.decoded_len(), Some(raw_len));
        }

        // Empty payloads share a single static Arc<[u8]> allocation.
        let empty_a = ResourcePayload::empty();
        let empty_b: ResourcePayload = "".into();
        let empty_c = ResourcePayload::from_bytes(&[][..]);
        assert!(ResourcePayload::ptr_eq(&empty_a, &empty_b));
        assert!(ResourcePayload::ptr_eq(&empty_a, &empty_c));
    }
}
