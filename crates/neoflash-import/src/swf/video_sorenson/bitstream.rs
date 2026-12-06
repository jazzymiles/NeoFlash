//! Zero-allocation MSB bitstream reader and H.263 / Sorenson Spark picture, GOB, macroblock,
//! and block parsers.
//!
//! Adapted from `ruffle-rs/h263-rs` (`h263/src/parser/{reader,picture,gob,macroblock,block}.rs`,
//! commit `8215bc7a716f0aa7e0a9bbe97af76c97ac0bfb82`), dual-licensed MIT OR Apache-2.0,
//! Copyright (c) 2018-2021 Michael R. Welsh and contributors.

use super::tables::{
    BlockPatternEntry, CBPY_TABLE_INTRA, Entry, MCBPC_I_TABLE, MCBPC_P_TABLE, MODB_TABLE,
    MVD_TABLE, ShortTCoefficient, TCOEF_TABLE, Table,
};
use super::{
    BPictureQuantizer, Block, CodedBlockPattern, CustomPictureFormat, DecoderOption, GroupOfBlocks,
    HalfPel, IntraDc, Macroblock, MacroblockType, MotionVector, MotionVectorRange, OPPTYPE_OPTIONS,
    Picture, PictureOption, PictureTypeCode, PixelAspectRatio, Result, SorensonError, SourceFormat,
    TCoefficient,
};

const MAX_PEI_BYTES: usize = 1024;
const MAX_BLOCK_TCOEFS: usize = 64;

/// Zero-allocation slice-backed MSB-first bitstream reader with transactional rollback.
pub(super) struct SorensonBitReader<'a> {
    data: &'a [u8],
    bits_read: usize,
}

impl<'a> SorensonBitReader<'a> {
    pub(super) fn new(data: &'a [u8]) -> Self {
        Self { data, bits_read: 0 }
    }

    pub(super) fn peek_u32(&self, mut bits_needed: u32) -> Result<u32> {
        if bits_needed > 32 {
            return Err(SorensonError::InternalDecoderError);
        }
        if bits_needed == 0 {
            return Ok(0);
        }
        let total_bits = self.data.len().saturating_mul(8);
        if self.bits_read.saturating_add(bits_needed as usize) > total_bits {
            return Err(SorensonError::UnexpectedEof);
        }
        let mut accum = 0u32;
        let mut byte_idx = self.bits_read / 8;
        let mut bit_off = (self.bits_read % 8) as u32;
        while bits_needed > 0 {
            let byte = self.data[byte_idx] << bit_off;
            let bits_in_byte = 8 - bit_off;
            let take = bits_in_byte.min(bits_needed);
            accum = if take == 32 {
                0
            } else {
                accum.checked_shl(take).unwrap_or(0)
            } | u32::from(byte.checked_shr(8 - take).unwrap_or(0));
            bit_off = 0;
            byte_idx += 1;
            bits_needed -= take;
        }
        Ok(accum)
    }

    pub(super) fn skip_bits(&mut self, bits_to_skip: u32) -> Result<()> {
        let next = self
            .bits_read
            .checked_add(bits_to_skip as usize)
            .ok_or(SorensonError::UnexpectedEof)?;
        if next > self.data.len().saturating_mul(8) {
            return Err(SorensonError::UnexpectedEof);
        }
        self.bits_read = next;
        Ok(())
    }

    pub(super) fn read_u32(&mut self, bits: u32) -> Result<u32> {
        let val = self.peek_u32(bits)?;
        self.bits_read += bits as usize;
        Ok(val)
    }

    pub(super) fn read_u16(&mut self, bits: u32) -> Result<u16> {
        if bits > 16 {
            return Err(SorensonError::InternalDecoderError);
        }
        self.read_u32(bits).map(|v| v as u16)
    }

    pub(super) fn read_u8_bits(&mut self, bits: u32) -> Result<u8> {
        if bits > 8 {
            return Err(SorensonError::InternalDecoderError);
        }
        self.read_u32(bits).map(|v| v as u8)
    }

    pub(super) fn read_u8(&mut self) -> Result<u8> {
        self.read_u8_bits(8)
    }

    pub(super) fn read_signed_i16(&mut self, bits: u32) -> Result<i16> {
        if bits == 0 || bits > 16 {
            return Err(SorensonError::InternalDecoderError);
        }
        let raw = self.read_u32(bits)?;
        let shift = 32 - bits;
        Ok((((raw as i32) << shift) >> shift) as i16)
    }

    fn realignment_bits(&self) -> u32 {
        (8 - (self.bits_read % 8) as u32) % 8
    }

    pub(super) fn recognize_start_code(&mut self, in_error: bool) -> Result<Option<u32>> {
        self.with_lookahead(|reader| {
            let max_skip_bits = reader.realignment_bits();
            let mut skip_bits = 0u32;
            let mut maybe_code = reader.peek_u32(17)?;
            while maybe_code != 1 {
                if !in_error && skip_bits > max_skip_bits {
                    return Ok(None);
                }
                reader.skip_bits(1)?;
                skip_bits += 1;
                maybe_code = reader.peek_u32(17)?;
            }
            Ok(Some(skip_bits))
        })
    }

    pub(super) fn read_vlc<T: Copy>(&mut self, table: &Table<T>) -> Result<T> {
        let mut index = 0usize;
        loop {
            match table.get(index) {
                Some(Entry::End(val)) => return Ok(*val),
                Some(Entry::Fork(zero, one)) => {
                    let bit = self.read_u8_bits(1)?;
                    index = if bit == 0 { *zero } else { *one };
                }
                None => return Err(SorensonError::InternalDecoderError),
            }
        }
    }

    pub(super) fn read_umv(&mut self) -> Result<HalfPel> {
        if self.read_u8_bits(1)? == 1 {
            return Ok(HalfPel::from_unit(0));
        }
        let mut mantissa = 0i16;
        let mut bulk = 1i16;
        while bulk < 4096 {
            match self.read_u8_bits(2)? {
                0b00 => return Ok(HalfPel::from_unit(mantissa + bulk)),
                0b10 => return Ok(HalfPel::from_unit(-(mantissa + bulk))),
                0b01 => mantissa <<= 1,
                0b11 => mantissa = (mantissa << 1) | 1,
                _ => return Err(SorensonError::InternalDecoderError),
            }
            bulk <<= 1;
        }
        Err(SorensonError::InvalidMvd)
    }

    pub(super) fn with_transaction<F, T>(&mut self, f: F) -> Result<T>
    where
        F: FnOnce(&mut Self) -> Result<T>,
    {
        let cp = self.bits_read;
        let res = f(self);
        if res.is_err() {
            self.bits_read = cp;
        }
        res
    }

    pub(super) fn with_transaction_union<F, T>(&mut self, f: F) -> Result<Option<T>>
    where
        F: FnOnce(&mut Self) -> Result<Option<T>>,
    {
        let cp = self.bits_read;
        let res = f(self);
        if matches!(res, Ok(None) | Err(_)) {
            self.bits_read = cp;
        }
        res
    }

    pub(super) fn with_lookahead<F, T>(&mut self, f: F) -> Result<T>
    where
        F: FnOnce(&mut Self) -> Result<T>,
    {
        let cp = self.bits_read;
        let res = f(self);
        self.bits_read = cp;
        res
    }
}

#[derive(Copy, Clone, Default)]
struct PlusPTypeFollower(u8);

impl PlusPTypeFollower {
    const HAS_CUSTOM_FORMAT: Self = Self(1 << 0);
    const HAS_CUSTOM_CLOCK: Self = Self(1 << 1);
    const HAS_MOTION_VECTOR_RANGE: Self = Self(1 << 2);
    const HAS_SLICE_STRUCTURED_SUBMODE: Self = Self(1 << 3);
    const HAS_REFERENCE_LAYER_NUMBER: Self = Self(1 << 4);
    const HAS_REFERENCE_PICTURE_SELECTION_MODE: Self = Self(1 << 5);

    fn contains(self, other: Self) -> bool {
        (self.0 & other.0) == other.0
    }

    fn insert(&mut self, other: Self) {
        self.0 |= other.0;
    }
}

type PType = (PictureOption, Option<(SourceFormat, PictureTypeCode)>);

fn decode_ptype(reader: &mut SorensonBitReader<'_>) -> Result<PType> {
    reader.with_transaction(|reader| {
        let mut options = PictureOption::empty();
        let high = reader.read_u8()?;
        if high & 0xC0 != 0x80 {
            return Err(SorensonError::InvalidPType);
        }
        if high & 0x20 != 0 {
            options |= PictureOption::USE_SPLIT_SCREEN;
        }
        if high & 0x10 != 0 {
            options |= PictureOption::USE_DOCUMENT_CAMERA;
        }
        if high & 0x08 != 0 {
            options |= PictureOption::RELEASE_FULL_PICTURE_FREEZE;
        }
        let source_format = match high & 0x07 {
            0 => return Err(SorensonError::InvalidPType),
            1 => SourceFormat::SubQcif,
            2 => SourceFormat::QuarterCif,
            3 => SourceFormat::FullCif,
            4 => SourceFormat::FourCif,
            5 => SourceFormat::SixteenCif,
            6 => SourceFormat::Reserved,
            _ => return Ok((options, None)),
        };
        let low = reader.read_u8_bits(5)?;
        let mut ptype = if low & 0x10 != 0 {
            PictureTypeCode::IFrame
        } else {
            PictureTypeCode::PFrame
        };
        if low & 0x08 != 0 {
            options |= PictureOption::UNRESTRICTED_MOTION_VECTORS;
        }
        if low & 0x04 != 0 {
            options |= PictureOption::SYNTAX_BASED_ARITHMETIC_CODING;
        }
        if low & 0x02 != 0 {
            options |= PictureOption::ADVANCED_PREDICTION;
        }
        if low & 0x01 != 0 {
            ptype = PictureTypeCode::PbFrame;
        }
        Ok((options, Some((source_format, ptype))))
    })
}

type PlusPType = (
    PictureOption,
    Option<SourceFormat>,
    PictureTypeCode,
    PlusPTypeFollower,
    bool,
);

fn decode_plusptype(
    reader: &mut SorensonBitReader<'_>,
    decoder_options: DecoderOption,
    previous_picture_options: PictureOption,
) -> Result<PlusPType> {
    reader.with_transaction(|reader| {
        let ufep = reader.read_u8_bits(3)?;
        let has_opptype = match ufep {
            0 => false,
            1 => true,
            _ => return Err(SorensonError::InvalidPlusPType),
        };
        let mut options = PictureOption::empty();
        let mut followers = PlusPTypeFollower::default();
        let mut source_format = None;

        if has_opptype {
            let opptype = reader.read_u32(18)?;
            if (opptype & 0xF) != 0x8 {
                return Err(SorensonError::InvalidPlusPType);
            }
            source_format = match (opptype & 0x38000) >> 15 {
                0 => Some(SourceFormat::Reserved),
                1 => Some(SourceFormat::SubQcif),
                2 => Some(SourceFormat::QuarterCif),
                3 => Some(SourceFormat::FullCif),
                4 => Some(SourceFormat::FourCif),
                5 => Some(SourceFormat::SixteenCif),
                6 => {
                    followers.insert(PlusPTypeFollower::HAS_CUSTOM_FORMAT);
                    None
                }
                _ => Some(SourceFormat::Reserved),
            };
            if opptype & 0x04000 != 0 {
                followers.insert(PlusPTypeFollower::HAS_CUSTOM_CLOCK);
            }
            if opptype & 0x02000 != 0 {
                options |= PictureOption::UNRESTRICTED_MOTION_VECTORS;
                followers.insert(PlusPTypeFollower::HAS_MOTION_VECTOR_RANGE);
            }
            if opptype & 0x01000 != 0 {
                options |= PictureOption::SYNTAX_BASED_ARITHMETIC_CODING;
            }
            if opptype & 0x00800 != 0 {
                options |= PictureOption::ADVANCED_PREDICTION;
            }
            if opptype & 0x00400 != 0 {
                options |= PictureOption::ADVANCED_INTRA_CODING;
            }
            if opptype & 0x00200 != 0 {
                options |= PictureOption::DEBLOCKING_FILTER;
            }
            if opptype & 0x00100 != 0 {
                options |= PictureOption::SLICE_STRUCTURED;
                followers.insert(PlusPTypeFollower::HAS_SLICE_STRUCTURED_SUBMODE);
            }
            if opptype & 0x00080 != 0 {
                options |= PictureOption::REFERENCE_PICTURE_SELECTION;
                followers.insert(PlusPTypeFollower::HAS_REFERENCE_PICTURE_SELECTION_MODE);
            }
            if opptype & 0x00040 != 0 {
                options |= PictureOption::INDEPENDENT_SEGMENT_DECODING;
            }
            if opptype & 0x00020 != 0 {
                options |= PictureOption::ALTERNATIVE_INTER_VLC;
            }
            if opptype & 0x00010 != 0 {
                options |= PictureOption::MODIFIED_QUANTIZATION;
            }
            if decoder_options.contains(DecoderOption::USE_SCALABILITY_MODE) {
                followers.insert(PlusPTypeFollower::HAS_REFERENCE_LAYER_NUMBER);
            }
        } else {
            options |= previous_picture_options & OPPTYPE_OPTIONS;
        }

        let mpptype = reader.read_u16(9)?;
        if mpptype & 0x007 != 0x1 {
            return Err(SorensonError::InvalidPlusPType);
        }
        let picture_type = match (mpptype & 0x1C0) >> 6 {
            0 => PictureTypeCode::IFrame,
            1 => PictureTypeCode::PFrame,
            2 => PictureTypeCode::ImprovedPbFrame,
            3 => PictureTypeCode::BFrame,
            4 => PictureTypeCode::EiFrame,
            5 => PictureTypeCode::EpFrame,
            r => PictureTypeCode::Reserved(r as u8),
        };
        if mpptype & 0x020 != 0 {
            options |= PictureOption::REFERENCE_PICTURE_RESAMPLING;
        }
        if mpptype & 0x010 != 0 {
            options |= PictureOption::REDUCED_RESOLUTION_UPDATE;
        }
        if mpptype & 0x008 != 0 {
            options |= PictureOption::ROUNDING_TYPE_ONE;
        }
        Ok((options, source_format, picture_type, followers, has_opptype))
    })
}

fn decode_sorenson_ptype(
    reader: &mut SorensonBitReader<'_>,
) -> Result<(SourceFormat, PictureTypeCode, PictureOption)> {
    reader.with_transaction(|reader| {
        let (mut source_format, bit_count) = match reader.read_u8_bits(3)? {
            0 => (None, 8),
            1 => (None, 16),
            2 => (Some(SourceFormat::FullCif), 0),
            3 => (Some(SourceFormat::QuarterCif), 0),
            4 => (Some(SourceFormat::SubQcif), 0),
            5 => (
                Some(SourceFormat::Extended(CustomPictureFormat {
                    pixel_aspect_ratio: PixelAspectRatio::Square,
                    picture_width_indication: 320,
                    picture_height_indication: 240,
                })),
                0,
            ),
            6 => (
                Some(SourceFormat::Extended(CustomPictureFormat {
                    pixel_aspect_ratio: PixelAspectRatio::Square,
                    picture_width_indication: 160,
                    picture_height_indication: 120,
                })),
                0,
            ),
            _ => (Some(SourceFormat::Reserved), 0),
        };
        if source_format.is_none() {
            let custom_width = reader.read_u16(bit_count)?;
            let custom_height = reader.read_u16(bit_count)?;
            source_format = Some(SourceFormat::Extended(CustomPictureFormat {
                pixel_aspect_ratio: PixelAspectRatio::Square,
                picture_width_indication: custom_width,
                picture_height_indication: custom_height,
            }));
        }
        let picture_type = match reader.read_u8_bits(2)? {
            0 => PictureTypeCode::IFrame,
            1 => PictureTypeCode::PFrame,
            2 => PictureTypeCode::DisposablePFrame,
            r => PictureTypeCode::Reserved(r),
        };
        let mut options = PictureOption::empty();
        if reader.read_u8_bits(1)? == 1 {
            options |= PictureOption::USE_DEBLOCKER;
        }
        Ok((source_format.unwrap(), picture_type, options))
    })
}

fn decode_cpm_and_psbi(reader: &mut SorensonBitReader<'_>) -> Result<Option<u8>> {
    reader.with_transaction(|reader| {
        if reader.read_u8_bits(1)? != 0 {
            Ok(Some(reader.read_u8_bits(2)?))
        } else {
            Ok(None)
        }
    })
}

fn decode_cpfmt(reader: &mut SorensonBitReader<'_>) -> Result<CustomPictureFormat> {
    reader.with_transaction(|reader| {
        let cpfmt = reader.read_u32(23)?;
        if cpfmt & 0x000200 == 0 {
            return Err(SorensonError::PictureFormatInvalid);
        }
        let pixel_aspect_ratio = match (cpfmt & 0x780000) >> 19 {
            0 => return Err(SorensonError::PictureFormatInvalid),
            1 => PixelAspectRatio::Square,
            2 => PixelAspectRatio::Par12_11,
            3 => PixelAspectRatio::Par10_11,
            4 => PixelAspectRatio::Par16_11,
            5 => PixelAspectRatio::Par40_33,
            15 => {
                let par_width = reader.read_u8()?;
                let par_height = reader.read_u8()?;
                if par_width == 0 || par_height == 0 {
                    return Err(SorensonError::PictureFormatInvalid);
                }
                PixelAspectRatio::Extended {
                    par_width,
                    par_height,
                }
            }
            r => PixelAspectRatio::Reserved(r as u8),
        };
        let picture_width_indication = (((cpfmt & 0x07FC00) >> 10) as u16 + 1) * 4;
        let picture_height_indication = ((cpfmt & 0x0000FF) as u16) * 4;
        Ok(CustomPictureFormat {
            pixel_aspect_ratio,
            picture_width_indication,
            picture_height_indication,
        })
    })
}

fn decode_uui(reader: &mut SorensonBitReader<'_>) -> Result<MotionVectorRange> {
    reader.with_transaction(|reader| {
        if reader.read_u8_bits(1)? == 1 {
            return Ok(MotionVectorRange::Extended);
        }
        if reader.read_u8_bits(1)? == 1 {
            return Ok(MotionVectorRange::Unlimited);
        }
        Err(SorensonError::InvalidBitstream)
    })
}

fn decode_pei(reader: &mut SorensonBitReader<'_>) -> Result<()> {
    reader.with_transaction(|reader| {
        let mut count = 0usize;
        while reader.read_u8_bits(1)? == 1 {
            reader.read_u8()?;
            count += 1;
            if count > MAX_PEI_BYTES {
                return Err(SorensonError::InvalidBitstream);
            }
        }
        Ok(())
    })
}

pub(super) fn decode_picture(
    reader: &mut SorensonBitReader<'_>,
    decoder_options: DecoderOption,
    previous_picture: Option<&Picture>,
) -> Result<Option<Picture>> {
    reader.with_transaction_union(|reader| {
        let skipped_bits = reader
            .recognize_start_code(false)?
            .ok_or(SorensonError::MiddleOfBitstream)?;
        reader.skip_bits(17 + skipped_bits)?;
        let gob_id = reader.read_u8_bits(5)?;

        if decoder_options.contains(DecoderOption::SORENSON_SPARK_BITSTREAM) {
            let temporal_reference = u16::from(reader.read_u8()?);
            let (source_format, picture_type, options) = decode_sorenson_ptype(reader)?;
            let quantizer = reader.read_u8_bits(5)?;
            decode_pei(reader)?;
            return Ok(Some(Picture {
                version: Some(gob_id),
                temporal_reference,
                format: Some(source_format),
                options,
                has_plusptype: false,
                has_opptype: false,
                picture_type,
                motion_vector_range: Some(MotionVectorRange::Unlimited),
                quantizer,
            }));
        } else if gob_id != 0 {
            return Ok(None);
        }

        let low_tr = reader.read_u8()?;
        let (mut options, maybe_format_and_type) = decode_ptype(reader)?;
        let mut multiplex_bitstream = None;
        let (mut format, picture_type, followers, has_plusptype, has_opptype) =
            match maybe_format_and_type {
                Some((fmt, pt)) => (Some(fmt), pt, PlusPTypeFollower::default(), false, false),
                None => {
                    let (extra_opts, maybe_fmt, pt, foll, has_opp) = decode_plusptype(
                        reader,
                        decoder_options,
                        previous_picture
                            .map(|p| p.options)
                            .unwrap_or_else(PictureOption::empty),
                    )?;
                    options |= extra_opts;
                    multiplex_bitstream = Some(decode_cpm_and_psbi(reader)?);
                    (maybe_fmt, pt, foll, true, has_opp)
                }
            };

        if followers.contains(PlusPTypeFollower::HAS_CUSTOM_FORMAT) {
            format = Some(SourceFormat::Extended(decode_cpfmt(reader)?));
        }
        let has_custom_clock = if followers.contains(PlusPTypeFollower::HAS_CUSTOM_CLOCK) {
            let _cpcfc = reader.read_u8()?;
            true
        } else {
            false
        };
        let temporal_reference = if has_custom_clock {
            let high_tr = reader.read_u16(2)? << 8;
            high_tr | u16::from(low_tr)
        } else {
            u16::from(low_tr)
        };
        let motion_vector_range = if followers.contains(PlusPTypeFollower::HAS_MOTION_VECTOR_RANGE)
        {
            Some(decode_uui(reader)?)
        } else {
            None
        };
        if followers.contains(PlusPTypeFollower::HAS_SLICE_STRUCTURED_SUBMODE) {
            let _sss = reader.read_u8_bits(2)?;
        }
        if decoder_options.contains(DecoderOption::USE_SCALABILITY_MODE) {
            let _enh = reader.read_u8_bits(4)?;
            if followers.contains(PlusPTypeFollower::HAS_REFERENCE_LAYER_NUMBER) {
                let _ref_layer = reader.read_u8_bits(4)?;
            }
        }
        if followers.contains(PlusPTypeFollower::HAS_REFERENCE_PICTURE_SELECTION_MODE) {
            let _rpsmf = reader.read_u8_bits(3)?;
        }
        if options.contains(PictureOption::REFERENCE_PICTURE_SELECTION) {
            if reader.read_u8_bits(1)? == 1 {
                let _trp = reader.read_u16(10)?;
            }
            if reader.read_u8_bits(1)? == 1 {
                return Err(SorensonError::UnimplementedDecoding);
            } else if reader.read_u8_bits(1)? != 1 {
                return Err(SorensonError::InvalidBitstream);
            }
        }
        if options.contains(PictureOption::REFERENCE_PICTURE_RESAMPLING)
            || previous_picture.is_some_and(|p| p.format != format)
        {
            return Err(SorensonError::UnimplementedDecoding);
        }
        let quantizer = reader.read_u8_bits(5)?;
        if multiplex_bitstream.is_none() {
            let _ = decode_cpm_and_psbi(reader)?;
        }
        if matches!(
            picture_type,
            PictureTypeCode::PbFrame | PictureTypeCode::ImprovedPbFrame
        ) {
            let _trb = reader.read_u8_bits(if has_custom_clock { 5 } else { 3 })?;
            let _dbq = match reader.read_u8_bits(2)? {
                0 => BPictureQuantizer::Five,
                1 => BPictureQuantizer::Six,
                2 => BPictureQuantizer::Seven,
                _ => BPictureQuantizer::Eight,
            };
        }
        decode_pei(reader)?;

        Ok(Some(Picture {
            version: None,
            temporal_reference,
            format,
            options,
            has_plusptype,
            has_opptype,
            picture_type,
            motion_vector_range,
            quantizer,
        }))
    })
}

pub(super) fn decode_gob(
    reader: &mut SorensonBitReader<'_>,
    _decoder_options: DecoderOption,
) -> Result<Option<GroupOfBlocks>> {
    reader.with_transaction_union(|reader| {
        let skipped_bits = reader
            .recognize_start_code(false)?
            .ok_or(SorensonError::InvalidGobHeader)?;
        reader.skip_bits(17 + skipped_bits)?;
        let gob_id = reader.read_u8_bits(5)?;
        if gob_id == 0 || gob_id == 15 {
            return Ok(None);
        }
        Err(SorensonError::UnimplementedDecoding)
    })
}

fn decode_cbpb(reader: &mut SorensonBitReader<'_>) -> Result<CodedBlockPattern> {
    reader.with_transaction(|reader| {
        Ok(CodedBlockPattern {
            codes_luma: [
                reader.read_u8_bits(1)? == 1,
                reader.read_u8_bits(1)? == 1,
                reader.read_u8_bits(1)? == 1,
                reader.read_u8_bits(1)? == 1,
            ],
            codes_chroma_b: reader.read_u8_bits(1)? == 1,
            codes_chroma_r: reader.read_u8_bits(1)? == 1,
        })
    })
}

fn decode_dquant(reader: &mut SorensonBitReader<'_>) -> Result<i8> {
    reader.with_transaction(|reader| {
        Ok(match reader.read_u8_bits(2)? {
            0 => -1,
            1 => -2,
            2 => 1,
            3 => 2,
            _ => return Err(SorensonError::InternalDecoderError),
        })
    })
}

fn decode_motion_vector(
    reader: &mut SorensonBitReader<'_>,
    picture: &Picture,
    running_options: PictureOption,
) -> Result<MotionVector> {
    reader.with_transaction(|reader| {
        if running_options.contains(PictureOption::UNRESTRICTED_MOTION_VECTORS)
            && picture.has_plusptype
        {
            let x = reader.read_umv()?;
            let y = reader.read_umv()?;
            Ok((x, y).into())
        } else {
            let x = HalfPel::from_unit(
                reader
                    .read_vlc(&MVD_TABLE)?
                    .ok_or(SorensonError::InvalidMvd)?,
            );
            let y = HalfPel::from_unit(
                reader
                    .read_vlc(&MVD_TABLE)?
                    .ok_or(SorensonError::InvalidMvd)?,
            );
            Ok((x, y).into())
        }
    })
}

pub(super) fn decode_macroblock(
    reader: &mut SorensonBitReader<'_>,
    picture: &Picture,
    running_options: PictureOption,
) -> Result<Macroblock> {
    reader.with_transaction(|reader| {
        let is_coded = if matches!(picture.picture_type, PictureTypeCode::IFrame) {
            0
        } else {
            reader.read_u8_bits(1)?
        };
        if is_coded != 0 {
            return Ok(Macroblock::Uncoded);
        }
        let mcbpc = match picture.picture_type {
            PictureTypeCode::IFrame => reader.read_vlc(&MCBPC_I_TABLE)?,
            PictureTypeCode::PFrame | PictureTypeCode::DisposablePFrame => {
                reader.read_vlc(&MCBPC_P_TABLE)?
            }
            _ => return Err(SorensonError::UnimplementedDecoding),
        };
        let (mb_type, codes_chroma_b, codes_chroma_r) = match mcbpc {
            BlockPatternEntry::Stuffing => return Ok(Macroblock::Stuffing),
            BlockPatternEntry::Invalid => return Err(SorensonError::InvalidMacroblockHeader),
            BlockPatternEntry::Valid(mbt, cb, cr) => (mbt, cb, cr),
        };
        let (has_cbpb, has_mvdb) = if matches!(picture.picture_type, PictureTypeCode::PbFrame) {
            reader.read_vlc(&MODB_TABLE)?
        } else {
            (false, false)
        };
        let codes_luma = match reader.read_vlc(&CBPY_TABLE_INTRA)? {
            Some(v) if mb_type.is_intra() => v,
            Some([v1, v2, v3, v4]) => [!v1, !v2, !v3, !v4],
            None => return Err(SorensonError::InvalidMacroblockCodedBits),
        };
        let coded_block_pattern_b = if has_cbpb {
            Some(decode_cbpb(reader)?)
        } else {
            None
        };
        let d_quantizer = if running_options.contains(PictureOption::MODIFIED_QUANTIZATION) {
            return Err(SorensonError::UnimplementedDecoding);
        } else if mb_type.has_quantizer() {
            Some(decode_dquant(reader)?)
        } else {
            None
        };
        let motion_vector = if mb_type.is_inter() || picture.picture_type.is_any_pbframe() {
            Some(decode_motion_vector(reader, picture, running_options)?)
        } else {
            None
        };
        let addl_motion_vectors = if mb_type.has_fourvec() {
            Some([
                decode_motion_vector(reader, picture, running_options)?,
                decode_motion_vector(reader, picture, running_options)?,
                decode_motion_vector(reader, picture, running_options)?,
            ])
        } else {
            None
        };
        let motion_vectors_b = if has_mvdb {
            Some([
                decode_motion_vector(reader, picture, running_options)?,
                decode_motion_vector(reader, picture, running_options)?,
                decode_motion_vector(reader, picture, running_options)?,
                decode_motion_vector(reader, picture, running_options)?,
            ])
        } else {
            None
        };
        Ok(Macroblock::Coded {
            mb_type,
            coded_block_pattern: CodedBlockPattern {
                codes_luma,
                codes_chroma_b,
                codes_chroma_r,
            },
            coded_block_pattern_b,
            d_quantizer,
            motion_vector,
            addl_motion_vectors,
            motion_vectors_b,
        })
    })
}

pub(super) fn decode_block(
    reader: &mut SorensonBitReader<'_>,
    decoder_options: DecoderOption,
    picture: &Picture,
    running_options: PictureOption,
    macroblock_type: MacroblockType,
    mut tcoef_present: bool,
) -> Result<Block> {
    reader.with_transaction(|reader| {
        let intradc = if macroblock_type.is_intra() {
            Some(IntraDc::from_u8(reader.read_u8()?).ok_or(SorensonError::InvalidIntraDc)?)
        } else {
            None
        };
        let mut tcoef = Vec::new();
        while tcoef_present {
            if tcoef.len() >= MAX_BLOCK_TCOEFS {
                return Err(SorensonError::InvalidBitstream);
            }
            let short_tcoef = reader
                .read_vlc(&TCOEF_TABLE)?
                .ok_or(SorensonError::InvalidShortCoefficient)?;
            match short_tcoef {
                ShortTCoefficient::EscapeToLong => {
                    let level_width = if decoder_options
                        .contains(DecoderOption::SORENSON_SPARK_BITSTREAM)
                        && picture.version == Some(1)
                    {
                        if reader.read_u8_bits(1)? == 1 { 11 } else { 7 }
                    } else {
                        8
                    };
                    let last = reader.read_u8_bits(1)? == 1;
                    let run = reader.read_u8_bits(6)?;
                    let level = reader.read_signed_i16(level_width)?;
                    if level == 0 {
                        return Err(SorensonError::InvalidLongCoefficient);
                    }
                    if level_width == 8 && level == -128 {
                        if running_options.contains(PictureOption::MODIFIED_QUANTIZATION) {
                            return Err(SorensonError::UnimplementedDecoding);
                        }
                        return Err(SorensonError::InvalidLongCoefficient);
                    }
                    tcoef.push(TCoefficient { run, level });
                    tcoef_present = !last;
                }
                ShortTCoefficient::Run { last, run, level } => {
                    let sign = reader.read_u8_bits(1)?;
                    let signed_level = if sign == 0 {
                        i16::from(level)
                    } else {
                        -i16::from(level)
                    };
                    tcoef.push(TCoefficient {
                        run,
                        level: signed_level,
                    });
                    tcoef_present = !last;
                }
            }
        }
        Ok(Block { intradc, tcoef })
    })
}
