//! H.263 / Sorenson Spark CPU frame reconstruction: motion-vector prediction, half-pel gather,
//! inverse RLE + dequantization, separable 2D IDCT, and reference-picture state management.
//!
//! Adapted from `ruffle-rs/h263-rs` (`h263/src/decoder/{state,picture,cpu/{gather,idct,mvd_pred,rle}}.rs`,
//! commit `8215bc7a716f0aa7e0a9bbe97af76c97ac0bfb82`), dual-licensed MIT OR Apache-2.0,
//! Copyright (c) 2018-2021 Michael R. Welsh and contributors.

use std::collections::HashMap;

use super::bitstream::{
    SorensonBitReader, decode_block, decode_gob, decode_macroblock, decode_picture,
};
use super::tables::{BASIS_TABLE, DEZIGZAG_MAPPING};
use super::{
    Block, DecodedDctBlock, DecoderOption, GroupOfBlocks, HalfPel, MAX_SORENSON_DIM,
    MPPTYPE_OPTIONS, Macroblock, MacroblockType, MotionVector, MotionVectorRange, OPPTYPE_OPTIONS,
    Picture, PictureOption, PictureTypeCode, Result, SorensonError, SourceFormat,
};

pub(super) struct DecodedPicture {
    picture_header: Picture,
    format: SourceFormat,
    width: usize,
    height: usize,
    luma: Vec<u8>,
    chroma_b: Vec<u8>,
    chroma_r: Vec<u8>,
    chroma_samples_per_row: usize,
}

impl DecodedPicture {
    pub(super) fn new(picture_header: Picture, format: SourceFormat) -> Option<Self> {
        let (w_u16, h_u16) = format.into_width_and_height()?;
        if w_u16 == 0 || h_u16 == 0 || w_u16 > MAX_SORENSON_DIM || h_u16 > MAX_SORENSON_DIM {
            return None;
        }
        let w = usize::from(w_u16);
        let h = usize::from(h_u16);
        let luma_samples = w.checked_mul(h)?;
        let chroma_w = w.div_ceil(2);
        let chroma_h = h.div_ceil(2);
        let chroma_samples = chroma_w.checked_mul(chroma_h)?;
        Some(Self {
            picture_header,
            format,
            width: w,
            height: h,
            luma: vec![0u8; luma_samples],
            chroma_b: vec![0u8; chroma_samples],
            chroma_r: vec![0u8; chroma_samples],
            chroma_samples_per_row: chroma_w,
        })
    }

    pub(super) fn as_header(&self) -> &Picture {
        &self.picture_header
    }

    pub(super) fn format(&self) -> SourceFormat {
        self.format
    }

    pub(super) fn width(&self) -> usize {
        self.width
    }

    pub(super) fn height(&self) -> usize {
        self.height
    }

    pub(super) fn luma_samples_per_row(&self) -> usize {
        self.width
    }

    pub(super) fn chroma_samples_per_row(&self) -> usize {
        self.chroma_samples_per_row
    }

    pub(super) fn as_luma(&self) -> &[u8] {
        &self.luma
    }

    pub(super) fn as_luma_mut(&mut self) -> &mut [u8] {
        &mut self.luma
    }

    pub(super) fn as_chroma_b(&self) -> &[u8] {
        &self.chroma_b
    }

    pub(super) fn as_chroma_b_mut(&mut self) -> &mut [u8] {
        &mut self.chroma_b
    }

    pub(super) fn as_chroma_r(&self) -> &[u8] {
        &self.chroma_r
    }

    pub(super) fn as_chroma_r_mut(&mut self) -> &mut [u8] {
        &mut self.chroma_r
    }

    pub(super) fn as_yuv(&self) -> (&[u8], &[u8], &[u8]) {
        (&self.luma, &self.chroma_b, &self.chroma_r)
    }
}

fn predict_candidate(
    predictor_vectors: &[[MotionVector; 4]],
    current_predictors: &[MotionVector; 4],
    mb_per_line: usize,
    index: usize,
) -> MotionVector {
    let current_mb = predictor_vectors.len();
    let col_index = current_mb % mb_per_line;
    let mv1_pred = match index {
        0 | 2 if col_index == 0 => MotionVector::zero(),
        0 | 2 => predictor_vectors[current_mb - 1][index + 1],
        1 | 3 => current_predictors[index - 1],
        _ => MotionVector::zero(),
    };

    let line_index = current_mb / mb_per_line;
    let last_line_mb = (line_index.saturating_sub(1) * mb_per_line) + col_index;
    let mv2_pred = match index {
        0 | 1 if line_index == 0 => mv1_pred,
        0 | 1 => predictor_vectors
            .get(last_line_mb)
            .map(|mb| mb[index + 2])
            .unwrap_or(mv1_pred),
        2 | 3 => current_predictors[0],
        _ => mv1_pred,
    };

    let is_end_of_line = col_index == mb_per_line.saturating_sub(1);
    let mv3_pred = match index {
        0 | 1 if is_end_of_line => MotionVector::zero(),
        0 | 1 if line_index == 0 => mv1_pred,
        0 | 1 => predictor_vectors
            .get(last_line_mb + 1)
            .map(|mb| mb[2])
            .unwrap_or(mv1_pred),
        2 | 3 => current_predictors[1],
        _ => mv1_pred,
    };

    mv1_pred.median_of(mv2_pred, mv3_pred)
}

fn halfpel_decode(
    current_picture: &DecodedPicture,
    running_options: PictureOption,
    predictor: HalfPel,
    mvd: HalfPel,
    is_x: bool,
) -> HalfPel {
    let mut range = HalfPel::STANDARD_RANGE;
    let mut out = mvd + predictor;

    if running_options.contains(PictureOption::UNRESTRICTED_MOTION_VECTORS)
        && !current_picture.as_header().has_plusptype
    {
        if predictor.is_mv_within_range(HalfPel::STANDARD_RANGE) {
            return out;
        }
        range = HalfPel::EXTENDED_RANGE;
    } else if running_options.contains(PictureOption::UNRESTRICTED_MOTION_VECTORS)
        && matches!(
            current_picture.as_header().motion_vector_range,
            Some(MotionVectorRange::Extended)
        )
    {
        range = if is_x {
            match current_picture.format().into_width_and_height() {
                Some((0..=352, _)) => HalfPel::EXTENDED_RANGE,
                Some((353..=704, _)) => HalfPel::EXTENDED_RANGE_QUADCIF,
                Some((705..=1408, _)) => HalfPel::EXTENDED_RANGE_SIXTEENCIF,
                Some((1409..=u16::MAX, _)) => HalfPel::EXTENDED_RANGE_BEYONDCIF,
                _ => HalfPel::EXTENDED_RANGE,
            }
        } else {
            match current_picture.format().into_width_and_height() {
                Some((_, 0..=288)) => HalfPel::EXTENDED_RANGE,
                Some((_, 289..=576)) => HalfPel::EXTENDED_RANGE_QUADCIF,
                Some((_, 577..=u16::MAX)) => HalfPel::EXTENDED_RANGE_SIXTEENCIF,
                _ => HalfPel::EXTENDED_RANGE,
            }
        };
    }

    if !out.is_mv_within_range(range) {
        out = mvd.invert() + predictor;
    }
    out
}

fn mv_decode(
    current_picture: &DecodedPicture,
    running_options: PictureOption,
    predictor: MotionVector,
    mvd: MotionVector,
) -> MotionVector {
    let (mvx, mvy) = mvd.into();
    let (cpx, cpy) = predictor.into();
    let out_x = halfpel_decode(current_picture, running_options, cpx, mvx, true);
    let out_y = halfpel_decode(current_picture, running_options, cpy, mvy, false);
    (out_x, out_y).into()
}

#[inline]
fn read_sample(
    pixel_array: &[u8],
    samples_per_row: usize,
    num_rows: usize,
    pos: (isize, isize),
) -> u8 {
    let x = pos.0.clamp(0, samples_per_row.saturating_sub(1) as isize) as usize;
    let y = pos.1.clamp(0, num_rows.saturating_sub(1) as isize) as usize;
    pixel_array[x + y * samples_per_row]
}

#[inline]
fn lerp(sample_a: u8, sample_b: u8, middle: bool) -> u8 {
    if middle {
        (u16::from(sample_a) + u16::from(sample_b)).div_ceil(2) as u8
    } else {
        sample_a
    }
}

fn gather_block(
    src_plane: &[u8],
    src_stride: usize,
    pos: (usize, usize),
    mv: MotionVector,
    dst_plane: &mut [u8],
    dst_stride: usize,
) {
    if src_stride == 0 || dst_stride == 0 || src_plane.is_empty() || dst_plane.is_empty() {
        return;
    }
    let ((x_delta, x_interp), (y_delta, y_interp)) = mv.into_lerp_parameters();
    let src_x = pos.0 as isize + isize::from(x_delta);
    let src_y = pos.1 as isize + isize::from(y_delta);
    let src_h = src_plane.len() / src_stride;
    let dst_h = dst_plane.len() / dst_stride;

    let block_cols = (dst_stride as isize - pos.0 as isize).clamp(0, 8);
    let block_rows = (dst_h as isize - pos.1 as isize).clamp(0, 8);

    if !x_interp && !y_interp {
        if block_cols == 8
            && block_rows == 8
            && (0..=src_stride as isize - 8).contains(&src_x)
            && (0..=src_h as isize - 8).contains(&src_y)
        {
            for j in 0..8 {
                let src_off = src_x as usize + (src_y as usize + j) * src_stride;
                let dst_off = pos.0 + (pos.1 + j) * dst_stride;
                dst_plane[dst_off..dst_off + 8].copy_from_slice(&src_plane[src_off..src_off + 8]);
            }
        } else {
            for (j, v) in (src_y..src_y + block_rows).enumerate() {
                for (i, u) in (src_x..src_x + block_cols).enumerate() {
                    dst_plane[pos.0 + i + (pos.1 + j) * dst_stride] =
                        read_sample(src_plane, src_stride, src_h, (u, v));
                }
            }
        }
    } else {
        for (j, v) in (src_y..src_y + block_rows).enumerate() {
            for (i, u) in (src_x..src_x + block_cols).enumerate() {
                let s00 = read_sample(src_plane, src_stride, src_h, (u, v));
                let s10 = read_sample(src_plane, src_stride, src_h, (u + 1, v));
                let s01 = read_sample(src_plane, src_stride, src_h, (u, v + 1));
                let s11 = read_sample(src_plane, src_stride, src_h, (u + 1, v + 1));
                dst_plane[pos.0 + i + (pos.1 + j) * dst_stride] = if x_interp && y_interp {
                    ((u16::from(s00) + u16::from(s10) + u16::from(s01) + u16::from(s11) + 2) / 4)
                        as u8
                } else {
                    let mid0 = lerp(s00, s10, x_interp);
                    let mid1 = lerp(s01, s11, x_interp);
                    lerp(mid0, mid1, y_interp)
                };
            }
        }
    }
}

fn gather(
    mb_types: &[MacroblockType],
    reference_picture: Option<&DecodedPicture>,
    mvs: &[[MotionVector; 4]],
    mb_per_line: usize,
    new_picture: &mut DecodedPicture,
) -> Result<()> {
    let dst_luma_stride = new_picture.luma_samples_per_row();
    let dst_chroma_stride = new_picture.chroma_samples_per_row();
    for (i, (mb_type, mv)) in mb_types.iter().zip(mvs.iter()).enumerate() {
        if mb_type.is_inter() {
            let ref_pic = reference_picture.ok_or(SorensonError::UncodedIFrameBlocks)?;
            let src_luma_stride = ref_pic.luma_samples_per_row();
            let pos = ((i % mb_per_line) * 16, (i / mb_per_line) * 16);

            gather_block(
                ref_pic.as_luma(),
                src_luma_stride,
                pos,
                mv[0],
                new_picture.as_luma_mut(),
                dst_luma_stride,
            );
            gather_block(
                ref_pic.as_luma(),
                src_luma_stride,
                (pos.0 + 8, pos.1),
                mv[1],
                new_picture.as_luma_mut(),
                dst_luma_stride,
            );
            gather_block(
                ref_pic.as_luma(),
                src_luma_stride,
                (pos.0, pos.1 + 8),
                mv[2],
                new_picture.as_luma_mut(),
                dst_luma_stride,
            );
            gather_block(
                ref_pic.as_luma(),
                src_luma_stride,
                (pos.0 + 8, pos.1 + 8),
                mv[3],
                new_picture.as_luma_mut(),
                dst_luma_stride,
            );

            let mv_chr = (mv[0] + mv[1] + mv[2] + mv[3]).average_sum_of_mvs();
            let src_chroma_stride = ref_pic.chroma_samples_per_row();
            let chroma_pos = ((i % mb_per_line) * 8, (i / mb_per_line) * 8);
            gather_block(
                ref_pic.as_chroma_b(),
                src_chroma_stride,
                chroma_pos,
                mv_chr,
                new_picture.as_chroma_b_mut(),
                dst_chroma_stride,
            );
            gather_block(
                ref_pic.as_chroma_r(),
                src_chroma_stride,
                chroma_pos,
                mv_chr,
                new_picture.as_chroma_r_mut(),
                dst_chroma_stride,
            );
        }
    }
    Ok(())
}

fn inverse_rle(
    encoded_block: &Block,
    levels: &mut [DecodedDctBlock],
    pos: (usize, usize),
    blk_per_line: usize,
    quant: u8,
) {
    let block_id = pos.0 / 8 + (pos.1 / 8 * blk_per_line);
    let Some(block) = levels.get_mut(block_id) else {
        return;
    };

    *block = if encoded_block.tcoef.is_empty() {
        match encoded_block.intradc {
            Some(dc) => {
                let dc_level = dc.into_level();
                if dc_level == 0 {
                    DecodedDctBlock::Zero
                } else {
                    DecodedDctBlock::Dc(f32::from(dc_level))
                }
            }
            None => DecodedDctBlock::Zero,
        }
    } else {
        let mut block_data = [[0.0f32; 8]; 8];
        let mut is_horiz = true;
        let mut is_vert = true;
        let mut zigzag_index = 0usize;
        if let Some(dc) = encoded_block.intradc {
            block_data[0][0] = f32::from(dc.into_level());
            zigzag_index += 1;
        }
        let parity = if quant % 2 == 1 { 0 } else { -1 };
        let quant_i32 = i32::from(quant);
        for tcoef in &encoded_block.tcoef {
            zigzag_index += usize::from(tcoef.run);
            if zigzag_index >= DEZIGZAG_MAPPING.len() {
                break;
            }
            let (zig_x, zig_y) = DEZIGZAG_MAPPING[zigzag_index];
            let level_i32 = i32::from(tcoef.level);
            let dequantized = quant_i32 * (2 * level_i32.abs() + 1);
            let value = (level_i32.signum() * (dequantized + parity)).clamp(-2048, 2047) as i16;
            let val = f32::from(value);
            block_data[usize::from(zig_y)][usize::from(zig_x)] = val;
            zigzag_index += 1;
            if val != 0.0 {
                if zig_y > 0 {
                    is_horiz = false;
                }
                if zig_x > 0 {
                    is_vert = false;
                }
            }
        }
        match (is_horiz, is_vert) {
            (true, true) => {
                if block_data[0][0] == 0.0 {
                    DecodedDctBlock::Zero
                } else {
                    DecodedDctBlock::Dc(block_data[0][0])
                }
            }
            (true, false) => DecodedDctBlock::Horiz(block_data[0]),
            (false, true) => DecodedDctBlock::Vert([
                block_data[0][0],
                block_data[1][0],
                block_data[2][0],
                block_data[3][0],
                block_data[4][0],
                block_data[5][0],
                block_data[6][0],
                block_data[7][0],
            ]),
            (false, false) => DecodedDctBlock::Full(block_data),
        }
    };
}

fn idct_1d(input: &[f32; 8], output: &mut [f32; 8]) {
    *output = [0.0; 8];
    for (i, out) in output.iter_mut().enumerate() {
        for freq in 0..8 {
            *out += input[freq] * BASIS_TABLE[freq][i];
        }
    }
}

fn idct_channel(
    block_levels: &[DecodedDctBlock],
    output: &mut [u8],
    blk_per_line: usize,
    output_samples_per_line: usize,
) {
    if blk_per_line == 0 || output_samples_per_line == 0 || output.is_empty() {
        return;
    }
    let output_height = output.len() / output_samples_per_line;
    let blk_height = block_levels.len() / blk_per_line;
    let mut idct_intermediate = [[0.0f32; 8]; 8];
    let mut idct_output = [[0.0f32; 8]; 8];

    for y_base in 0..blk_height {
        for x_base in 0..blk_per_line {
            let block_id = x_base + y_base * blk_per_line;
            if block_id >= block_levels.len() {
                continue;
            }
            let xs = (output_samples_per_line as isize - x_base as isize * 8).clamp(0, 8) as usize;
            let ys = (output_height as isize - y_base as isize * 8).clamp(0, 8) as usize;

            match &block_levels[block_id] {
                DecodedDctBlock::Zero => {}
                DecodedDctBlock::Dc(dc) => {
                    let clipped_idct =
                        ((dc * 0.5 / 4.0 + dc.signum() * 0.5) as i16).clamp(-256, 255);
                    for y_off in 0..ys {
                        for x_off in 0..xs {
                            let idx = (x_base * 8 + x_off)
                                + (y_base * 8 + y_off) * output_samples_per_line;
                            let mocomp = i16::from(output[idx]);
                            output[idx] = (clipped_idct + mocomp).clamp(0, 255) as u8;
                        }
                    }
                }
                DecodedDctBlock::Horiz(first_row) => {
                    idct_1d(first_row, &mut idct_intermediate[0]);
                    for y_off in 0..ys {
                        for (x_off, idct) in idct_intermediate[0].iter().take(xs).enumerate() {
                            let idx = (x_base * 8 + x_off)
                                + (y_base * 8 + y_off) * output_samples_per_line;
                            let clipped = ((idct * BASIS_TABLE[0][0] / 4.0 + idct.signum() * 0.5)
                                as i16)
                                .clamp(-256, 255);
                            let mocomp = i16::from(output[idx]);
                            output[idx] = (clipped + mocomp).clamp(0, 255) as u8;
                        }
                    }
                }
                DecodedDctBlock::Vert(first_col) => {
                    idct_1d(first_col, &mut idct_intermediate[0]);
                    for (y_off, idct) in idct_intermediate[0].iter().take(ys).enumerate() {
                        let clipped = ((idct * BASIS_TABLE[0][0] / 4.0 + idct.signum() * 0.5)
                            as i16)
                            .clamp(-256, 255);
                        for x_off in 0..xs {
                            let idx = (x_base * 8 + x_off)
                                + (y_base * 8 + y_off) * output_samples_per_line;
                            let mocomp = i16::from(output[idx]);
                            output[idx] = (clipped + mocomp).clamp(0, 255) as u8;
                        }
                    }
                }
                DecodedDctBlock::Full(block_data) => {
                    for row in 0..8 {
                        idct_1d(&block_data[row], &mut idct_output[row]);
                        for (i, interim_row) in idct_intermediate.iter_mut().enumerate() {
                            interim_row[row] = idct_output[row][i];
                        }
                    }
                    for row in 0..8 {
                        idct_1d(&idct_intermediate[row], &mut idct_output[row]);
                    }
                    for (x_off, idct_row) in idct_output.iter().take(xs).enumerate() {
                        for (y_off, idct) in idct_row.iter().take(ys).enumerate() {
                            let idx = (x_base * 8 + x_off)
                                + (y_base * 8 + y_off) * output_samples_per_line;
                            let clipped =
                                ((idct / 4.0 + idct.signum() * 0.5) as i16).clamp(-256, 255);
                            let mocomp = i16::from(output[idx]);
                            output[idx] = (clipped + mocomp).clamp(0, 255) as u8;
                        }
                    }
                }
            }
        }
    }
}

pub(super) struct H263State {
    decoder_options: DecoderOption,
    last_picture: Option<u16>,
    reference_picture: Option<u16>,
    running_options: PictureOption,
    reference_states: HashMap<u16, DecodedPicture>,
    disposable_picture: Option<DecodedPicture>,
}

impl H263State {
    pub(super) fn new(decoder_options: DecoderOption) -> Self {
        Self {
            decoder_options,
            last_picture: None,
            reference_picture: None,
            running_options: PictureOption::empty(),
            reference_states: HashMap::new(),
            disposable_picture: None,
        }
    }

    pub(super) fn reset(&mut self) {
        self.last_picture = None;
        self.reference_picture = None;
        self.running_options = PictureOption::empty();
        self.reference_states.clear();
        self.disposable_picture = None;
    }

    fn is_sorenson(&self) -> bool {
        self.decoder_options
            .contains(DecoderOption::SORENSON_SPARK_BITSTREAM)
    }

    pub(super) fn get_last_picture(&self) -> Option<&DecodedPicture> {
        if self.disposable_picture.is_some() {
            return self.disposable_picture.as_ref();
        }
        self.last_picture
            .and_then(|lp| self.reference_states.get(&lp))
    }

    fn get_reference_picture(&self) -> Option<&DecodedPicture> {
        self.reference_picture
            .and_then(|rp| self.reference_states.get(&rp))
    }

    fn cleanup_buffers(&mut self) {
        let lp = self
            .last_picture
            .and_then(|k| self.reference_states.remove_entry(&k));
        let rp = self
            .reference_picture
            .and_then(|k| self.reference_states.remove_entry(&k));
        self.reference_states.clear();
        if let Some((k, pic)) = lp {
            self.reference_states.insert(k, pic);
        }
        if let Some((k, pic)) = rp {
            self.reference_states.insert(k, pic);
        }
    }

    pub(super) fn decode_next_picture(&mut self, reader: &mut SorensonBitReader<'_>) -> Result<()> {
        reader.with_transaction(|reader| {
            let next_picture = decode_picture(
                reader,
                self.decoder_options,
                self.get_last_picture().map(|p| p.as_header()),
            )?
            .ok_or(SorensonError::MiddleOfBitstream)?;

            let next_running_options = if next_picture.has_plusptype && next_picture.has_opptype {
                next_picture.options
            } else if next_picture.has_plusptype {
                (next_picture.options & !OPPTYPE_OPTIONS) | (self.running_options & OPPTYPE_OPTIONS)
            } else {
                (next_picture.options & !OPPTYPE_OPTIONS & !MPPTYPE_OPTIONS)
                    | (self.running_options & (OPPTYPE_OPTIONS | MPPTYPE_OPTIONS))
            };

            let format = if let Some(fmt) = next_picture.format {
                fmt
            } else if matches!(next_picture.picture_type, PictureTypeCode::IFrame) {
                return Err(SorensonError::PictureFormatMissing);
            } else if let Some(ref_fmt) = self.get_last_picture().map(|rp| rp.format()) {
                ref_fmt
            } else {
                return Err(SorensonError::PictureFormatMissing);
            };

            let (w_u16, h_u16) = format
                .into_width_and_height()
                .ok_or(SorensonError::PictureFormatInvalid)?;
            if w_u16 == 0 || h_u16 == 0 || w_u16 > MAX_SORENSON_DIM || h_u16 > MAX_SORENSON_DIM {
                return Err(SorensonError::PictureFormatInvalid);
            }

            let reference_picture = self.get_reference_picture();
            let mb_per_line = usize::from(w_u16).div_ceil(16);
            let mb_height = usize::from(h_u16).div_ceil(16);
            let total_mbs = mb_per_line * mb_height;

            let mut in_force_quantizer = next_picture.quantizer.clamp(1, 31);
            let mut predictor_vectors = Vec::with_capacity(total_mbs);
            let mut macroblock_types = Vec::with_capacity(total_mbs);
            let mut macroblocks_after_gob = 0usize;

            let mut next_decoded_picture = DecodedPicture::new(next_picture, format)
                .ok_or(SorensonError::PictureFormatInvalid)?;

            let mut luma_levels = vec![DecodedDctBlock::Zero; total_mbs * 4];
            let mut chroma_b_levels = vec![DecodedDctBlock::Zero; total_mbs];
            let mut chroma_r_levels = vec![DecodedDctBlock::Zero; total_mbs];

            let is_sorenson = self.is_sorenson();
            loop {
                if is_sorenson && macroblock_types.len() >= total_mbs {
                    break;
                }
                let mb = decode_macroblock(
                    reader,
                    next_decoded_picture.as_header(),
                    next_running_options,
                );
                let pos = (
                    (macroblock_types.len() % mb_per_line) * 16,
                    (macroblock_types.len() / mb_per_line) * 16,
                );
                let mut motion_vectors = [MotionVector::zero(); 4];

                let mb_type = match mb {
                    Ok(Macroblock::Stuffing) => continue,
                    Ok(Macroblock::Uncoded) => {
                        if matches!(
                            next_decoded_picture.as_header().picture_type,
                            PictureTypeCode::IFrame
                        ) {
                            return Err(SorensonError::UncodedIFrameBlocks);
                        }
                        if macroblock_types.len() >= total_mbs {
                            break;
                        }
                        MacroblockType::Inter
                    }
                    Ok(Macroblock::Coded {
                        mb_type,
                        coded_block_pattern,
                        coded_block_pattern_b: _,
                        d_quantizer,
                        motion_vector,
                        addl_motion_vectors,
                        motion_vectors_b: _,
                    }) => {
                        if macroblock_types.len() >= total_mbs {
                            break;
                        }
                        let q = i16::from(in_force_quantizer) + i16::from(d_quantizer.unwrap_or(0));
                        in_force_quantizer = q.clamp(1, 31) as u8;

                        if mb_type.is_inter() {
                            let mv1 = motion_vector.unwrap_or_else(MotionVector::zero);
                            let mpred1 = predict_candidate(
                                &predictor_vectors[macroblocks_after_gob..],
                                &motion_vectors,
                                mb_per_line,
                                0,
                            );
                            motion_vectors[0] =
                                mv_decode(&next_decoded_picture, next_running_options, mpred1, mv1);

                            if let Some([mv2, mv3, mv4]) = addl_motion_vectors {
                                for (idx, dm) in [(1usize, mv2), (2, mv3), (3, mv4)] {
                                    let mpred = predict_candidate(
                                        &predictor_vectors[macroblocks_after_gob..],
                                        &motion_vectors,
                                        mb_per_line,
                                        idx,
                                    );
                                    motion_vectors[idx] = mv_decode(
                                        &next_decoded_picture,
                                        next_running_options,
                                        mpred,
                                        dm,
                                    );
                                }
                            } else {
                                motion_vectors[1] = motion_vectors[0];
                                motion_vectors[2] = motion_vectors[0];
                                motion_vectors[3] = motion_vectors[0];
                            }
                        }

                        for (b_idx, b_pos) in [
                            (0usize, pos),
                            (1, (pos.0 + 8, pos.1)),
                            (2, (pos.0, pos.1 + 8)),
                            (3, (pos.0 + 8, pos.1 + 8)),
                        ] {
                            let blk = decode_block(
                                reader,
                                self.decoder_options,
                                next_decoded_picture.as_header(),
                                next_running_options,
                                mb_type,
                                coded_block_pattern.codes_luma[b_idx],
                            )?;
                            inverse_rle(
                                &blk,
                                &mut luma_levels,
                                b_pos,
                                mb_per_line * 2,
                                in_force_quantizer,
                            );
                        }

                        let chroma_b = decode_block(
                            reader,
                            self.decoder_options,
                            next_decoded_picture.as_header(),
                            next_running_options,
                            mb_type,
                            coded_block_pattern.codes_chroma_b,
                        )?;
                        inverse_rle(
                            &chroma_b,
                            &mut chroma_b_levels,
                            (pos.0 / 2, pos.1 / 2),
                            mb_per_line,
                            in_force_quantizer,
                        );

                        let chroma_r = decode_block(
                            reader,
                            self.decoder_options,
                            next_decoded_picture.as_header(),
                            next_running_options,
                            mb_type,
                            coded_block_pattern.codes_chroma_r,
                        )?;
                        inverse_rle(
                            &chroma_r,
                            &mut chroma_r_levels,
                            (pos.0 / 2, pos.1 / 2),
                            mb_per_line,
                            in_force_quantizer,
                        );

                        mb_type
                    }
                    Err(ref e) if e.is_macroblock_error() && !is_sorenson => {
                        match decode_gob(reader, self.decoder_options) {
                            Ok(None) => break,
                            Ok(Some(GroupOfBlocks { quantizer })) => {
                                in_force_quantizer = quantizer.clamp(1, 31);
                                macroblocks_after_gob = macroblock_types.len();
                                continue;
                            }
                            Err(ref e) if e.is_eof_error() || e.is_gob_error() => break,
                            Err(e) => return Err(e),
                        }
                    }
                    Err(ref e) if e.is_eof_error() => break,
                    Err(e) => return Err(e),
                };

                predictor_vectors.push(motion_vectors);
                macroblock_types.push(mb_type);
            }

            if predictor_vectors.len() < total_mbs {
                predictor_vectors.resize(total_mbs, [MotionVector::zero(); 4]);
            }
            if macroblock_types.len() < total_mbs {
                macroblock_types.resize(total_mbs, MacroblockType::Inter);
            }

            gather(
                &macroblock_types,
                reference_picture,
                &predictor_vectors,
                mb_per_line,
                &mut next_decoded_picture,
            )?;
            let luma_stride = next_decoded_picture.luma_samples_per_row();
            idct_channel(
                &luma_levels,
                next_decoded_picture.as_luma_mut(),
                mb_per_line * 2,
                luma_stride,
            );
            let chroma_stride = next_decoded_picture.chroma_samples_per_row();
            idct_channel(
                &chroma_b_levels,
                next_decoded_picture.as_chroma_b_mut(),
                mb_per_line,
                chroma_stride,
            );
            idct_channel(
                &chroma_r_levels,
                next_decoded_picture.as_chroma_r_mut(),
                mb_per_line,
                chroma_stride,
            );

            self.running_options = next_running_options;
            if matches!(
                next_decoded_picture.as_header().picture_type,
                PictureTypeCode::IFrame
            ) {
                self.reference_picture = None;
            }
            let this_tr = next_decoded_picture.as_header().temporal_reference;
            self.last_picture = Some(this_tr);
            if next_decoded_picture
                .as_header()
                .picture_type
                .is_disposable()
            {
                self.disposable_picture = Some(next_decoded_picture);
            } else {
                self.reference_picture = Some(this_tr);
                self.disposable_picture = None;
                self.reference_states.insert(this_tr, next_decoded_picture);
            }
            self.cleanup_buffers();
            Ok(())
        })
    }
}
