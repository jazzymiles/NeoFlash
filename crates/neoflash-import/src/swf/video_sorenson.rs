//! Pure-Rust Sorenson Spark (`H.263`, SWF/FLV `codec_id == 2`) video decoder.
//!
//! Adapted from `ruffle-rs/h263-rs` (commit `8215bc7a716f0aa7e0a9bbe97af76c97ac0bfb82`),
//! dual-licensed MIT OR Apache-2.0, Copyright (c) 2018-2021 Michael R. Welsh and contributors.
//! Replaces external `bitflags`, `num-traits`, `wide`, and `itertools` dependencies with
//! zero-dependency `#![forbid(unsafe_code)]` Rust bounded to `4096x4096`.

#![forbid(unsafe_code)]

mod bitstream;
mod decode;
mod tables;

use std::cmp::Ordering;
use std::ops::{Add, BitAnd, BitOr, BitOrAssign, Not};

use neoflash_core::DecodedImage;
use thiserror::Error;

use self::bitstream::SorensonBitReader;
use self::decode::H263State;
use super::video_yuv::{QUANT_TO_STRENGTH, deblock_plane_in_place, yuv420_to_rgba_cropped};

pub(crate) const MAX_SORENSON_DIM: u16 = 4096;

#[derive(Debug, Error)]
pub(crate) enum SorensonError {
    #[error("internal H.263 decoder error")]
    InternalDecoderError,
    #[error("H.263 bitstream does not start with a picture start code")]
    MiddleOfBitstream,
    #[error("invalid H.263 macroblock header")]
    InvalidMacroblockHeader,
    #[error("invalid H.263 macroblock coded block pattern")]
    InvalidMacroblockCodedBits,
    #[error("invalid H.263 intra-DC coefficient")]
    InvalidIntraDc,
    #[error("invalid H.263 short AC coefficient")]
    InvalidShortCoefficient,
    #[error("invalid H.263 escape AC coefficient")]
    InvalidLongCoefficient,
    #[error("invalid H.263 motion vector differential")]
    InvalidMvd,
    #[error("invalid H.263 PTYPE")]
    InvalidPType,
    #[error("invalid H.263 PLUSPTYPE")]
    InvalidPlusPType,
    #[error("invalid H.263 GOB header")]
    InvalidGobHeader,
    #[error("invalid H.263 bitstream")]
    InvalidBitstream,
    #[error("missing H.263 picture format")]
    PictureFormatMissing,
    #[error("invalid or unsupported H.263 picture dimensions")]
    PictureFormatInvalid,
    #[error("inter-coded macroblocks without a reference frame")]
    UncodedIFrameBlocks,
    #[error("unexpected end of H.263 bitstream")]
    UnexpectedEof,
    #[error("unsupported optional H.263 annex feature")]
    UnimplementedDecoding,
}

impl SorensonError {
    pub(super) fn is_eof_error(&self) -> bool {
        matches!(self, Self::UnexpectedEof)
    }

    pub(super) fn is_macroblock_error(&self) -> bool {
        matches!(
            self,
            Self::InvalidMacroblockHeader | Self::InvalidMacroblockCodedBits
        )
    }

    pub(super) fn is_gob_error(&self) -> bool {
        matches!(self, Self::InvalidGobHeader)
    }
}

pub(super) type Result<T> = std::result::Result<T, SorensonError>;

#[derive(Copy, Clone, Debug, Default, PartialEq, Eq)]
pub(super) struct DecoderOption(u8);

impl DecoderOption {
    pub(super) const SORENSON_SPARK_BITSTREAM: Self = Self(0b01);
    pub(super) const USE_SCALABILITY_MODE: Self = Self(0b10);

    pub(super) const fn contains(self, other: Self) -> bool {
        (self.0 & other.0) == other.0
    }
}

#[derive(Copy, Clone, Debug, Default, PartialEq, Eq)]
pub(super) struct PictureOption(u32);

impl PictureOption {
    pub(super) const USE_SPLIT_SCREEN: Self = Self(1 << 0);
    pub(super) const USE_DOCUMENT_CAMERA: Self = Self(1 << 1);
    pub(super) const RELEASE_FULL_PICTURE_FREEZE: Self = Self(1 << 2);
    pub(super) const UNRESTRICTED_MOTION_VECTORS: Self = Self(1 << 3);
    pub(super) const SYNTAX_BASED_ARITHMETIC_CODING: Self = Self(1 << 4);
    pub(super) const ADVANCED_PREDICTION: Self = Self(1 << 5);
    pub(super) const ADVANCED_INTRA_CODING: Self = Self(1 << 6);
    pub(super) const DEBLOCKING_FILTER: Self = Self(1 << 7);
    pub(super) const SLICE_STRUCTURED: Self = Self(1 << 8);
    pub(super) const REFERENCE_PICTURE_SELECTION: Self = Self(1 << 9);
    pub(super) const INDEPENDENT_SEGMENT_DECODING: Self = Self(1 << 10);
    pub(super) const ALTERNATIVE_INTER_VLC: Self = Self(1 << 11);
    pub(super) const MODIFIED_QUANTIZATION: Self = Self(1 << 12);
    pub(super) const REFERENCE_PICTURE_RESAMPLING: Self = Self(1 << 13);
    pub(super) const REDUCED_RESOLUTION_UPDATE: Self = Self(1 << 14);
    pub(super) const ROUNDING_TYPE_ONE: Self = Self(1 << 15);
    pub(super) const USE_DEBLOCKER: Self = Self(1 << 16);

    pub(super) const fn empty() -> Self {
        Self(0)
    }

    pub(super) const fn union(self, other: Self) -> Self {
        Self(self.0 | other.0)
    }

    pub(super) const fn contains(self, other: Self) -> bool {
        (self.0 & other.0) == other.0
    }
}

impl BitOr for PictureOption {
    type Output = Self;
    fn bitor(self, rhs: Self) -> Self {
        Self(self.0 | rhs.0)
    }
}

impl BitOrAssign for PictureOption {
    fn bitor_assign(&mut self, rhs: Self) {
        self.0 |= rhs.0;
    }
}

impl BitAnd for PictureOption {
    type Output = Self;
    fn bitand(self, rhs: Self) -> Self {
        Self(self.0 & rhs.0)
    }
}

impl Not for PictureOption {
    type Output = Self;
    fn not(self) -> Self {
        Self(!self.0)
    }
}

pub(super) const OPPTYPE_OPTIONS: PictureOption = PictureOption::UNRESTRICTED_MOTION_VECTORS
    .union(PictureOption::SYNTAX_BASED_ARITHMETIC_CODING)
    .union(PictureOption::ADVANCED_PREDICTION)
    .union(PictureOption::ADVANCED_INTRA_CODING)
    .union(PictureOption::DEBLOCKING_FILTER)
    .union(PictureOption::SLICE_STRUCTURED)
    .union(PictureOption::REFERENCE_PICTURE_SELECTION)
    .union(PictureOption::INDEPENDENT_SEGMENT_DECODING)
    .union(PictureOption::ALTERNATIVE_INTER_VLC)
    .union(PictureOption::MODIFIED_QUANTIZATION);

pub(super) const MPPTYPE_OPTIONS: PictureOption = PictureOption::REFERENCE_PICTURE_RESAMPLING
    .union(PictureOption::REDUCED_RESOLUTION_UPDATE)
    .union(PictureOption::ROUNDING_TYPE_ONE);

#[derive(Debug)]
pub(super) struct Picture {
    pub version: Option<u8>,
    pub temporal_reference: u16,
    pub format: Option<SourceFormat>,
    pub options: PictureOption,
    pub has_plusptype: bool,
    pub has_opptype: bool,
    pub picture_type: PictureTypeCode,
    pub motion_vector_range: Option<MotionVectorRange>,
    pub quantizer: u8,
}

#[derive(Copy, Clone, PartialEq, Debug)]
pub(super) enum SourceFormat {
    SubQcif,
    QuarterCif,
    FullCif,
    FourCif,
    SixteenCif,
    Reserved,
    Extended(CustomPictureFormat),
}

impl SourceFormat {
    pub(super) fn into_width_and_height(self) -> Option<(u16, u16)> {
        match self {
            Self::SubQcif => Some((128, 96)),
            Self::QuarterCif => Some((176, 144)),
            Self::FullCif => Some((352, 288)),
            Self::FourCif => Some((704, 576)),
            Self::SixteenCif => Some((1408, 1152)),
            Self::Reserved => None,
            Self::Extended(cpf) => {
                Some((cpf.picture_width_indication, cpf.picture_height_indication))
            }
        }
    }
}

#[derive(Copy, Clone, Debug, PartialEq, Eq)]
pub(super) enum PictureTypeCode {
    IFrame,
    PFrame,
    PbFrame,
    ImprovedPbFrame,
    BFrame,
    EiFrame,
    EpFrame,
    Reserved(u8),
    DisposablePFrame,
}

impl PictureTypeCode {
    pub(super) fn is_any_pbframe(self) -> bool {
        matches!(self, Self::PbFrame | Self::ImprovedPbFrame)
    }

    pub(super) fn is_disposable(self) -> bool {
        matches!(self, Self::DisposablePFrame)
    }
}

#[derive(Copy, Clone, PartialEq, Debug)]
pub(super) struct CustomPictureFormat {
    pub pixel_aspect_ratio: PixelAspectRatio,
    pub picture_width_indication: u16,
    pub picture_height_indication: u16,
}

#[derive(Copy, Clone, PartialEq, Debug)]
pub(super) enum PixelAspectRatio {
    Square,
    Par12_11,
    Par10_11,
    Par16_11,
    Par40_33,
    Reserved(u8),
    Extended { par_width: u8, par_height: u8 },
}

#[derive(Copy, Clone, Debug)]
pub(super) enum MotionVectorRange {
    Extended,
    Unlimited,
}

#[derive(Copy, Clone, Debug)]
pub(super) enum BPictureQuantizer {
    Five,
    Six,
    Seven,
    Eight,
}

pub(super) struct GroupOfBlocks {
    pub quantizer: u8,
}

#[derive(Debug)]
#[allow(dead_code)]
pub(super) enum Macroblock {
    Uncoded,
    Stuffing,
    Coded {
        mb_type: MacroblockType,
        coded_block_pattern: CodedBlockPattern,
        coded_block_pattern_b: Option<CodedBlockPattern>,
        d_quantizer: Option<i8>,
        motion_vector: Option<MotionVector>,
        addl_motion_vectors: Option<[MotionVector; 3]>,
        motion_vectors_b: Option<[MotionVector; 4]>,
    },
}

#[derive(Copy, Clone, Debug, PartialEq, Eq)]
pub(super) enum MacroblockType {
    Inter,
    InterQ,
    Inter4V,
    Intra,
    IntraQ,
    Inter4Vq,
}

impl MacroblockType {
    pub(super) fn is_inter(self) -> bool {
        matches!(
            self,
            Self::Inter | Self::InterQ | Self::Inter4V | Self::Inter4Vq
        )
    }

    pub(super) fn is_intra(self) -> bool {
        matches!(self, Self::Intra | Self::IntraQ)
    }

    pub(super) fn has_fourvec(self) -> bool {
        matches!(self, Self::Inter4V | Self::Inter4Vq)
    }

    pub(super) fn has_quantizer(self) -> bool {
        matches!(self, Self::InterQ | Self::IntraQ | Self::Inter4Vq)
    }
}

#[derive(Clone, Debug)]
pub(super) struct CodedBlockPattern {
    pub codes_luma: [bool; 4],
    pub codes_chroma_b: bool,
    pub codes_chroma_r: bool,
}

#[derive(Copy, Clone, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub(super) struct HalfPel(i16);

impl HalfPel {
    pub(super) const STANDARD_RANGE: Self = Self(32);
    pub(super) const EXTENDED_RANGE: Self = Self(64);
    pub(super) const EXTENDED_RANGE_QUADCIF: Self = Self(128);
    pub(super) const EXTENDED_RANGE_SIXTEENCIF: Self = Self(256);
    pub(super) const EXTENDED_RANGE_BEYONDCIF: Self = Self(512);

    pub(super) const fn from_unit(unit: i16) -> Self {
        Self(unit)
    }

    pub(super) const fn zero() -> Self {
        Self(0)
    }

    pub(super) fn into_lerp_parameters(self) -> (i16, bool) {
        if self.0 % 2 == 0 {
            (self.0 / 2, false)
        } else if self < Self::zero() {
            (self.0 / 2 - 1, true)
        } else {
            (self.0 / 2, true)
        }
    }

    pub(super) fn invert(self) -> Self {
        match self.0.cmp(&0) {
            Ordering::Greater => Self(self.0 - 64),
            Ordering::Less => Self(self.0 + 64),
            Ordering::Equal => self,
        }
    }

    pub(super) fn is_mv_within_range(self, range: Self) -> bool {
        -range.0 <= self.0 && self.0 < range.0
    }

    pub(super) fn average_sum_of_mvs(self) -> Self {
        let whole = (self.0 >> 4) << 1;
        let frac = self.0 & 0x0F;
        match frac {
            0..=2 => Self(whole),
            14..=15 => Self(whole + 2),
            _ => Self(whole + 1),
        }
    }

    pub(super) fn median_of(self, mhs: Self, rhs: Self) -> Self {
        if self > mhs {
            if rhs > mhs {
                if rhs > self { self } else { rhs }
            } else {
                mhs
            }
        } else if mhs > rhs {
            if rhs > self { rhs } else { self }
        } else {
            mhs
        }
    }
}

impl Add for HalfPel {
    type Output = Self;
    fn add(self, rhs: Self) -> Self {
        Self(self.0.saturating_add(rhs.0))
    }
}

#[derive(Copy, Clone, Debug)]
pub(super) struct MotionVector(HalfPel, HalfPel);

impl MotionVector {
    pub(super) const fn zero() -> Self {
        Self(HalfPel::zero(), HalfPel::zero())
    }

    pub(super) fn into_lerp_parameters(self) -> ((i16, bool), (i16, bool)) {
        (self.0.into_lerp_parameters(), self.1.into_lerp_parameters())
    }

    pub(super) fn average_sum_of_mvs(self) -> Self {
        Self(self.0.average_sum_of_mvs(), self.1.average_sum_of_mvs())
    }

    pub(super) fn median_of(self, mhs: Self, rhs: Self) -> Self {
        Self(
            self.0.median_of(mhs.0, rhs.0),
            self.1.median_of(mhs.1, rhs.1),
        )
    }
}

impl From<(HalfPel, HalfPel)> for MotionVector {
    fn from(v: (HalfPel, HalfPel)) -> Self {
        Self(v.0, v.1)
    }
}

impl From<MotionVector> for (HalfPel, HalfPel) {
    fn from(mv: MotionVector) -> Self {
        (mv.0, mv.1)
    }
}

impl Add for MotionVector {
    type Output = Self;
    fn add(self, rhs: Self) -> Self {
        Self(self.0 + rhs.0, self.1 + rhs.1)
    }
}

#[derive(PartialEq, Eq, Debug)]
pub(super) struct Block {
    pub intradc: Option<IntraDc>,
    pub tcoef: Vec<TCoefficient>,
}

#[allow(clippy::large_enum_variant)]
#[derive(Clone, Copy, Debug)]
pub(super) enum DecodedDctBlock {
    Zero,
    Dc(f32),
    Horiz([f32; 8]),
    Vert([f32; 8]),
    Full([[f32; 8]; 8]),
}

#[derive(Copy, Clone, PartialEq, Eq, Debug)]
pub(super) struct IntraDc(u8);

impl IntraDc {
    pub(super) fn from_u8(value: u8) -> Option<Self> {
        if value == 0 || value == 128 {
            None
        } else {
            Some(Self(value))
        }
    }

    pub(super) fn into_level(self) -> i16 {
        if self.0 == 0xFF {
            1024
        } else {
            (u16::from(self.0) as i16) << 3
        }
    }
}

#[derive(PartialEq, Eq, Debug)]
pub(super) struct TCoefficient {
    pub run: u8,
    pub level: i16,
}

fn strip_optional_flv_sorenson_prefix(raw: &[u8]) -> &[u8] {
    if raw.len() >= 5
        && (raw[0] & 0x0F) == 2
        && matches!(raw[0] >> 4, 1..=3)
        && raw[1] == 0
        && raw[2] == 0
        && (raw[3] & 0x80) != 0
    {
        &raw[1..]
    } else {
        raw
    }
}

/// Stateful Sorenson Spark (`codec_id == 2`) decoder for SWF `VideoFrame` and FLV `VideoTag` streams.
pub(crate) struct SorensonSparkDecoder {
    state: H263State,
}

impl std::fmt::Debug for SorensonSparkDecoder {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("SorensonSparkDecoder")
            .finish_non_exhaustive()
    }
}

impl Default for SorensonSparkDecoder {
    fn default() -> Self {
        Self::new()
    }
}

impl SorensonSparkDecoder {
    pub(crate) fn new() -> Self {
        Self {
            state: H263State::new(DecoderOption::SORENSON_SPARK_BITSTREAM),
        }
    }

    pub(crate) fn reset(&mut self) {
        self.state.reset();
    }

    /// Inspect a Sorenson Spark packet header and return `Some(true)` for an `IFrame`,
    /// `Some(false)` for `PFrame` / `DisposablePFrame`, or `None` if malformed.
    pub(crate) fn inspect_is_keyframe(raw: &[u8]) -> Option<bool> {
        let pkt = strip_optional_flv_sorenson_prefix(raw);
        let mut reader = SorensonBitReader::new(pkt);
        let pic =
            bitstream::decode_picture(&mut reader, DecoderOption::SORENSON_SPARK_BITSTREAM, None)
                .ok()??;
        let (w, h) = pic.format?.into_width_and_height()?;
        if w == 0 || h == 0 || w > MAX_SORENSON_DIM || h > MAX_SORENSON_DIM {
            return None;
        }
        Some(matches!(pic.picture_type, PictureTypeCode::IFrame))
    }

    /// Decode one Sorenson Spark packet into straight `RGBA8` (`DecodedImage`).
    pub(crate) fn decode_frame(
        &mut self,
        raw: &[u8],
        force_deblock: Option<bool>,
    ) -> std::result::Result<DecodedImage, String> {
        let pkt = strip_optional_flv_sorenson_prefix(raw);
        let mut reader = SorensonBitReader::new(pkt);
        self.state
            .decode_next_picture(&mut reader)
            .map_err(|e| format!("Sorenson Spark decode error: {e}"))?;

        let pic = self
            .state
            .get_last_picture()
            .ok_or_else(|| "Sorenson Spark decoder produced no frame.".to_owned())?;
        let w = pic.width();
        let h = pic.height();
        let chroma_w = w.div_ceil(2);
        let (luma, cb, cr) = pic.as_yuv();

        let use_deblock = force_deblock.unwrap_or_else(|| {
            pic.as_header()
                .options
                .contains(PictureOption::USE_DEBLOCKER)
                || pic
                    .as_header()
                    .options
                    .contains(PictureOption::DEBLOCKING_FILTER)
        });
        let strength = QUANT_TO_STRENGTH
            .get(usize::from(pic.as_header().quantizer.clamp(1, 31)))
            .copied()
            .unwrap_or(0);

        let rgba = if use_deblock && strength > 0 {
            let mut y_copy = luma.to_vec();
            let mut cb_copy = cb.to_vec();
            let mut cr_copy = cr.to_vec();
            deblock_plane_in_place(&mut y_copy, w, strength);
            deblock_plane_in_place(&mut cb_copy, chroma_w, strength);
            deblock_plane_in_place(&mut cr_copy, chroma_w, strength);
            yuv420_to_rgba_cropped(
                &y_copy, w, &cb_copy, chroma_w, &cr_copy, chroma_w, None, w, h,
            )
        } else {
            yuv420_to_rgba_cropped(luma, w, cb, chroma_w, cr, chroma_w, None, w, h)
        };

        Ok(DecodedImage {
            width: w as u32,
            height: h as u32,
            rgba: rgba.into(),
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// 16x16 Sorenson Spark I-frame (`Y=112, Cb=168, Cr=88`).
    const FLAT_IFRAME_16X16: [u8; 14] = [
        0x00, 0x00, 0x84, 0x00, 0x08, 0x08, 0x15, 0x26, 0xe0, 0xe0, 0xe0, 0xe1, 0x50, 0xb0,
    ];

    /// Two-frame 32x32 Sorenson Spark sequence (`I-frame` + motion-compensated `P-frame`)
    /// where an orange-red 12x12 box moves horizontally from `x = 2..14` to `x = 16..28`
    /// over a dark navy `[16, 40, 96]` background.
    const MOVING_BOX_IFRAME_32X32: [u8; 260] = [
        0, 0, 132, 0, 16, 16, 18, 30, 120, 94, 12, 3, 152, 64, 31, 43, 165, 197, 229, 249, 249,
        155, 7, 138, 235, 115, 88, 245, 141, 60, 240, 184, 24, 7, 48, 128, 63, 87, 11, 139, 139,
        247, 247, 114, 15, 21, 198, 166, 179, 233, 26, 114, 216, 48, 13, 224, 192, 250, 9, 96, 194,
        2, 3, 11, 10, 1, 75, 96, 192, 8, 131, 3, 232, 37, 3, 8, 248, 12, 44, 40, 5, 191, 3, 1, 40,
        36, 3, 1, 24, 12, 7, 194, 145, 248, 244, 24, 8, 144, 80, 230, 249, 66, 144, 66, 30, 129,
        141, 205, 37, 160, 6, 3, 132, 3, 65, 128, 236, 6, 2, 52, 15, 4, 32, 66, 6, 3, 196, 24, 8,
        173, 80, 172, 122, 60, 6, 3, 224, 16, 183, 64, 254, 41, 80, 155, 52, 196, 204, 140, 140,
        140, 167, 28, 90, 30, 23, 131, 0, 26, 16, 7, 234, 233, 121, 121, 118, 254, 230, 209, 234,
        184, 212, 198, 63, 35, 78, 60, 46, 6, 0, 52, 32, 15, 149, 194, 242, 226, 236, 252, 220,
        163, 213, 117, 185, 140, 254, 198, 158, 100, 101, 44, 12, 7, 192, 146, 160, 120, 10, 17,
        248, 243, 20, 40, 30, 253, 66, 140, 197, 25, 185, 153, 195, 207, 64, 192, 70, 0, 96, 31, 4,
        48, 96, 34, 130, 16, 33, 143, 64, 248, 31, 4, 37, 67, 209, 238, 169, 30, 169, 205, 82, 167,
        170, 91, 211, 179, 50, 50, 50, 50, 156, 113,
    ];

    const MOVING_BOX_PFRAME_32X32: [u8; 212] = [
        0, 0, 132, 12, 16, 16, 50, 3, 51, 35, 35, 35, 41, 199, 16, 167, 131, 0, 26, 12, 7, 120, 32,
        3, 5, 246, 12, 40, 24, 252, 26, 104, 49, 40, 124, 16, 196, 161, 39, 65, 11, 234, 84, 102,
        243, 241, 182, 132, 121, 9, 129, 160, 54, 6, 0, 108, 24, 1, 128, 96, 158, 1, 132, 5, 6,
        153, 240, 24, 6, 48, 65, 6, 0, 76, 72, 8, 65, 8, 188, 127, 239, 143, 212, 249, 67, 119,
        217, 213, 126, 240, 24, 37, 6, 0, 188, 24, 1, 48, 96, 24, 64, 52, 24, 7, 48, 96, 28, 132,
        160, 128, 94, 168, 33, 69, 69, 224, 127, 106, 175, 43, 82, 58, 31, 43, 87, 205, 47, 172,
        248, 152, 51, 50, 50, 50, 50, 156, 113, 11, 56, 48, 1, 160, 192, 72, 130, 0, 48, 80, 160,
        194, 190, 143, 193, 166, 253, 18, 135, 193, 8, 74, 18, 52, 16, 188, 161, 78, 111, 127, 90,
        104, 71, 180, 156, 127, 241, 36, 73, 87, 20, 124, 75, 31, 255, 203, 85, 127, 174, 8, 10,
        129, 0, 3, 7, 223, 138, 203, 128, 56, 33, 23, 43, 141, 125, 80, 249, 87, 191, 55, 141, 200,
        177, 192,
    ];

    fn pixel_at(img: &DecodedImage, x: u32, y: u32) -> [u8; 4] {
        let off = ((y * img.width + x) * 4) as usize;
        [
            img.rgba[off],
            img.rgba[off + 1],
            img.rgba[off + 2],
            img.rgba[off + 3],
        ]
    }

    #[test]
    fn sorenson_flat_iframe_handles_padding_and_flv_prefix() {
        let mut dec = SorensonSparkDecoder::new();
        assert_eq!(
            SorensonSparkDecoder::inspect_is_keyframe(&FLAT_IFRAME_16X16),
            Some(true)
        );
        let mut flv_wrapped = vec![0x12u8];
        flv_wrapped.extend_from_slice(&FLAT_IFRAME_16X16);
        flv_wrapped.extend_from_slice(&[0x00, 0x00]);
        let img = dec
            .decode_frame(&flv_wrapped, Some(false))
            .expect("decode flat Sorenson I-frame");
        assert_eq!((img.width, img.height), (16, 16));
        assert_eq!(pixel_at(&img, 0, 0), [48, 129, 192, 255]);
        assert_eq!(pixel_at(&img, 15, 15), [48, 129, 192, 255]);
    }

    #[test]
    fn sorenson_decodes_iframe_and_motion_compensated_pframe() {
        assert_eq!(
            SorensonSparkDecoder::inspect_is_keyframe(&MOVING_BOX_IFRAME_32X32),
            Some(true)
        );
        assert_eq!(
            SorensonSparkDecoder::inspect_is_keyframe(&MOVING_BOX_PFRAME_32X32),
            Some(false)
        );

        let mut dec = SorensonSparkDecoder::new();
        // P-frame without reference must fail cleanly without panicking.
        assert!(dec.decode_frame(&MOVING_BOX_PFRAME_32X32, None).is_err());

        let f0 = dec
            .decode_frame(&MOVING_BOX_IFRAME_32X32, None)
            .expect("decode Sorenson I-frame");
        assert_eq!((f0.width, f0.height), (32, 32));
        let f0_left = pixel_at(&f0, 6, 10);
        let f0_right = pixel_at(&f0, 20, 10);
        assert!(f0_left[0] > 200 && f0_left[2] < 60, "f0_left={f0_left:?}");
        assert!(
            f0_right[0] < 40 && f0_right[2] > 70,
            "f0_right={f0_right:?}"
        );

        let f1 = dec
            .decode_frame(&MOVING_BOX_PFRAME_32X32, None)
            .expect("decode Sorenson P-frame");
        let f1_left = pixel_at(&f1, 6, 10);
        let f1_right = pixel_at(&f1, 20, 10);
        assert!(f1_left[0] < 40 && f1_left[2] > 70, "f1_left={f1_left:?}");
        assert!(
            f1_right[0] > 200 && f1_right[2] < 60,
            "f1_right={f1_right:?}"
        );
    }
}
