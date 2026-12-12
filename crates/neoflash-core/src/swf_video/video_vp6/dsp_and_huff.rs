//! On2 VP6 boolean arithmetic coder, MSB Huffman bitstream reader, 8x8 IDCT, loop filter,
//! bilinear/bicubic motion interpolation, and safe planar frame buffer.
//!
//! Adapted from `ruffle-rs/nihav-vp6` (`nihav-core/src/io/bitreader.rs`,
//! `nihav-codec-support/src/codecs/blockdsp.rs`, `nihav-duck/src/codecs/{vpcommon,vp56,vp6}.rs`,
//! commit `b412f20bb62d3e84a022e34a2cdb08f84584a58f`), MIT License, Copyright (c) 2021 Kostya Shishkov.

use std::ops::Add;
use std::sync::Arc;

use super::{Vp6Error, Vp6Result};

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub(super) struct MV {
    pub x: i16,
    pub y: i16,
}

pub(super) const ZERO_MV: MV = MV { x: 0, y: 0 };

impl Add for MV {
    type Output = Self;
    fn add(self, other: Self) -> Self {
        Self {
            x: self.x.saturating_add(other.x),
            y: self.y.saturating_add(other.y),
        }
    }
}

/// Safe planar 8-bit `YUV420` / `YUVA420` frame buffer with 16-pixel macroblock alignment.
#[derive(Clone, Debug)]
pub(super) struct VPFrameBuf {
    pub width: usize,
    pub height: usize,
    pub has_alpha: bool,
    pub data: Vec<u8>,
    pub offset: [usize; 4],
    pub stride: [usize; 4],
    pub plane_w: [usize; 4],
    pub plane_h: [usize; 4],
}

impl VPFrameBuf {
    pub(super) fn allocate(width: usize, height: usize, has_alpha: bool) -> Vp6Result<Self> {
        if width == 0 || height == 0 || width > 4096 || height > 4096 {
            return Err(Vp6Error::InvalidDimensions);
        }
        let aligned_w = (width + 15) & !15;
        let aligned_h = (height + 15) & !15;
        let y_stride = aligned_w;
        let y_size = y_stride
            .checked_mul(aligned_h)
            .ok_or(Vp6Error::InvalidDimensions)?;
        let c_stride = aligned_w >> 1;
        let c_size = c_stride
            .checked_mul(aligned_h >> 1)
            .ok_or(Vp6Error::InvalidDimensions)?;

        let mut offset = [0usize; 4];
        let mut stride = [0usize; 4];
        let mut plane_w = [0usize; 4];
        let mut plane_h = [0usize; 4];

        offset[0] = 0;
        stride[0] = y_stride;
        plane_w[0] = width;
        plane_h[0] = height;

        offset[1] = y_size;
        stride[1] = c_stride;
        plane_w[1] = width.div_ceil(2);
        plane_h[1] = height.div_ceil(2);

        offset[2] = y_size + c_size;
        stride[2] = c_stride;
        plane_w[2] = width.div_ceil(2);
        plane_h[2] = height.div_ceil(2);

        let total_size = if has_alpha {
            offset[3] = y_size + c_size * 2;
            stride[3] = y_stride;
            plane_w[3] = width;
            plane_h[3] = height;
            offset[3]
                .checked_add(y_size)
                .ok_or(Vp6Error::InvalidDimensions)?
        } else {
            y_size + c_size * 2
        };

        Ok(Self {
            width,
            height,
            has_alpha,
            data: vec![0u8; total_size],
            offset,
            stride,
            plane_w,
            plane_h,
        })
    }

    pub(super) fn plane_slice(&self, comp: usize) -> &[u8] {
        let start = self.offset[comp];
        let aligned_h = (self.height + 15) & !15;
        let rows = if comp == 1 || comp == 2 {
            aligned_h >> 1
        } else {
            aligned_h
        };
        let len = self.stride[comp] * rows;
        &self.data[start..start + len]
    }
}

#[derive(Default)]
pub(super) struct VPShuffler {
    lastframe: Option<Arc<VPFrameBuf>>,
    goldframe: Option<Arc<VPFrameBuf>>,
}

impl VPShuffler {
    pub(super) fn clear(&mut self) {
        self.lastframe = None;
        self.goldframe = None;
    }

    pub(super) fn add_frame(&mut self, buf: Arc<VPFrameBuf>) {
        self.lastframe = Some(buf);
    }

    pub(super) fn add_golden_frame(&mut self, buf: Arc<VPFrameBuf>) {
        self.goldframe = Some(buf);
    }

    pub(super) fn get_last(&self) -> Option<Arc<VPFrameBuf>> {
        self.lastframe.clone()
    }

    pub(super) fn get_golden(&self) -> Option<Arc<VPFrameBuf>> {
        self.goldframe.clone()
    }

    pub(super) fn has_refs(&self) -> bool {
        self.lastframe.is_some()
    }
}

/// Big-endian MSB bitstream reader used for raw VP6 frame headers and Huffman coefficient streams.
#[derive(Clone, Debug)]
pub(super) struct Vp6BitReader<'a> {
    cache: u64,
    bits: u8,
    pos: usize,
    src: &'a [u8],
}

impl<'a> Vp6BitReader<'a> {
    pub(super) fn new(src: &'a [u8]) -> Self {
        Self {
            cache: 0,
            bits: 0,
            pos: 0,
            src,
        }
    }

    pub(super) fn tell(&self) -> usize {
        self.pos * 8 - usize::from(self.bits)
    }

    #[inline]
    fn fill32be(&mut self, buf: &[u8]) {
        let nw = (u32::from(buf[0]) << 24)
            | (u32::from(buf[1]) << 16)
            | (u32::from(buf[2]) << 8)
            | u32::from(buf[3]);
        self.cache |= u64::from(nw) << (32 - self.bits);
    }

    fn refill(&mut self) -> Vp6Result<()> {
        if self.pos >= self.src.len() {
            return Err(Vp6Error::ShortData);
        }
        while self.bits <= 32 {
            if self.pos + 4 <= self.src.len() {
                let buf = &self.src[self.pos..self.pos + 4];
                self.fill32be(buf);
                self.pos += 4;
                self.bits += 32;
            } else {
                let mut buf = [0u8; 4];
                let mut newbits = 0u8;
                for out in buf.iter_mut().take(3) {
                    if self.pos < self.src.len() {
                        *out = self.src[self.pos];
                        self.pos += 1;
                        newbits += 8;
                    }
                }
                if newbits == 0 {
                    break;
                }
                self.fill32be(&buf);
                self.bits += newbits;
            }
        }
        Ok(())
    }

    #[inline]
    fn read_cache(&self, nbits: u8) -> u32 {
        (self.cache >> (64 - nbits)) as u32
    }

    #[inline]
    fn skip_cache(&mut self, nbits: u8) {
        self.cache <<= nbits;
        self.bits -= nbits;
    }

    pub(super) fn read(&mut self, nbits: u8) -> Vp6Result<u32> {
        if nbits == 0 {
            return Ok(0);
        }
        if nbits > 32 {
            return Err(Vp6Error::InvalidData);
        }
        if self.bits < nbits {
            self.refill()?;
            if self.bits < nbits {
                return Err(Vp6Error::ShortData);
            }
        }
        let res = self.read_cache(nbits);
        self.skip_cache(nbits);
        Ok(res)
    }

    pub(super) fn read_bool(&mut self) -> Vp6Result<bool> {
        Ok(self.read(1)? == 1)
    }

    pub(super) fn peek(&mut self, nbits: u8) -> u32 {
        if nbits == 0 || nbits > 32 {
            return 0;
        }
        if self.bits < nbits {
            let _ = self.refill();
        }
        self.read_cache(nbits)
    }

    pub(super) fn skip(&mut self, nbits: u32) -> Vp6Result<()> {
        if u32::from(self.bits) >= nbits {
            self.skip_cache(nbits as u8);
            return Ok(());
        }
        let mut skip_bits = nbits - u32::from(self.bits);
        self.bits = 0;
        self.cache = 0;
        self.pos = self
            .pos
            .checked_add(((skip_bits / 32) * 4) as usize)
            .ok_or(Vp6Error::ShortData)?;
        if self.pos > self.src.len() {
            return Err(Vp6Error::ShortData);
        }
        skip_bits &= 0x1F;
        if skip_bits > 0 {
            self.refill()?;
            if u32::from(self.bits) < skip_bits {
                return Err(Vp6Error::ShortData);
            }
            self.skip_cache(skip_bits as u8);
        }
        Ok(())
    }

    pub(super) fn read_huff(&mut self, huff: &VP6Huff) -> Vp6Result<u8> {
        let peekval = self.peek(16);
        for i in 0..huff.num_syms {
            let bit = huff.bits[i];
            if bit > 0 && bit <= 16 && (peekval >> (16 - bit)) == u32::from(huff.codes[i]) {
                self.skip(u32::from(bit))?;
                return Ok(i as u8);
            }
        }
        Err(Vp6Error::InvalidData)
    }
}

/// On2 VP5/VP6 boolean range coder.
pub(super) struct BoolCoder<'a> {
    pub src: &'a [u8],
    pos: usize,
    value: u32,
    range: u32,
    bits: i32,
}

impl<'a> BoolCoder<'a> {
    pub(super) fn new(src: &'a [u8]) -> Vp6Result<Self> {
        if src.len() < 4 {
            return Err(Vp6Error::ShortData);
        }
        let value = (u32::from(src[0]) << 24)
            | (u32::from(src[1]) << 16)
            | (u32::from(src[2]) << 8)
            | u32::from(src[3]);
        Ok(Self {
            src,
            pos: 4,
            value,
            range: 255,
            bits: 8,
        })
    }

    #[inline]
    pub(super) fn read_bool(&mut self) -> bool {
        self.read_prob(128)
    }

    #[inline]
    pub(super) fn read_prob(&mut self, prob: u8) -> bool {
        self.renorm();
        let split = 1 + (((self.range - 1) * u32::from(prob)) >> 8);
        if self.value < (split << 24) {
            self.range = split;
            false
        } else {
            self.range -= split;
            self.value -= split << 24;
            true
        }
    }

    pub(super) fn read_bits(&mut self, bits: u8) -> u32 {
        let mut val = 0u32;
        for _ in 0..bits {
            val = (val << 1) | u32::from(self.read_prob(128));
        }
        val
    }

    pub(super) fn read_probability(&mut self) -> u8 {
        let val = self.read_bits(7) as u8;
        if val == 0 { 1 } else { val << 1 }
    }

    #[inline]
    fn renorm(&mut self) {
        let shift = self.range.leading_zeros() & 7;
        self.range <<= shift;
        self.value <<= shift;
        self.bits -= shift as i32;
        if self.bits <= 0 && self.pos < self.src.len() {
            self.value |= u32::from(self.src[self.pos]) << ((-self.bits) as u8);
            self.pos += 1;
            self.bits += 8;
        }
    }

    pub(super) fn skip_bytes(&mut self, nbytes: usize) {
        for _ in 0..nbytes {
            self.value <<= 8;
            if self.pos < self.src.len() {
                self.value |= u32::from(self.src[self.pos]);
                self.pos += 1;
            }
        }
    }
}

pub(super) const MAX_HUFF_ELEMS: usize = 12;

#[derive(Clone, Copy, Default)]
pub(super) struct VP6Huff {
    pub codes: [u16; MAX_HUFF_ELEMS],
    pub bits: [u8; MAX_HUFF_ELEMS],
    pub num_syms: usize,
}

#[derive(Clone, Copy, Default)]
struct HuffNode {
    weight: u16,
    sym: i8,
    ch0: usize,
    ch1: usize,
}

#[inline]
fn prob2weight(a: u8, b: u8) -> u8 {
    let w = ((u16::from(a) * u16::from(b)) >> 8) as u8;
    w.max(1)
}

impl VP6Huff {
    pub(super) fn build_codes(&mut self, probs: &[u8; 11]) {
        let mut weights = [0u8; 12];
        weights[11] = prob2weight(probs[0], probs[1]);
        weights[0] = prob2weight(probs[0], !probs[1]);
        weights[1] = prob2weight(!probs[0], probs[2]);
        let lvroot = prob2weight(!probs[0], !probs[2]);
        let tworoot = prob2weight(lvroot, probs[3]);
        let hlroot = prob2weight(lvroot, !probs[3]);
        weights[2] = prob2weight(tworoot, probs[4]);
        let root34 = prob2weight(tworoot, !probs[4]);
        weights[3] = prob2weight(root34, probs[5]);
        weights[4] = prob2weight(root34, !probs[5]);
        let c1root = prob2weight(hlroot, probs[6]);
        let c34root = prob2weight(hlroot, !probs[6]);
        weights[5] = prob2weight(c1root, probs[7]);
        weights[6] = prob2weight(c1root, !probs[7]);
        let c3root = prob2weight(c34root, probs[8]);
        let c4root = prob2weight(c34root, !probs[8]);
        weights[7] = prob2weight(c3root, probs[9]);
        weights[8] = prob2weight(c3root, !probs[9]);
        weights[9] = prob2weight(c4root, probs[10]);
        weights[10] = prob2weight(c4root, !probs[10]);
        self.build(&weights);
    }

    pub(super) fn build_codes_zero_run(&mut self, probs: &[u8; 14]) {
        let mut weights = [0u8; 9];
        let root = prob2weight(probs[0], probs[1]);
        weights[0] = prob2weight(root, probs[2]);
        weights[1] = prob2weight(root, !probs[2]);

        let root = prob2weight(probs[0], !probs[1]);
        weights[2] = prob2weight(root, probs[3]);
        weights[3] = prob2weight(root, !probs[3]);

        let root = prob2weight(!probs[0], probs[4]);
        weights[8] = prob2weight(!probs[0], !probs[4]);
        let root1 = prob2weight(root, probs[5]);
        let root2 = prob2weight(root, !probs[5]);
        weights[4] = prob2weight(root1, probs[6]);
        weights[5] = prob2weight(root1, !probs[6]);
        weights[6] = prob2weight(root2, probs[7]);
        weights[7] = prob2weight(root2, !probs[7]);
        self.build(&weights);
    }

    fn build(&mut self, weights: &[u8]) {
        self.codes = [0; MAX_HUFF_ELEMS];
        self.bits = [0; MAX_HUFF_ELEMS];
        self.num_syms = weights.len().min(MAX_HUFF_ELEMS);
        let mut nodes = [HuffNode::default(); MAX_HUFF_ELEMS * 2];
        let mut nlen = 0usize;

        for w in weights.iter().rev() {
            let weight = u16::from(*w);
            let mut pos = nlen;
            for (i, item) in nodes.iter().enumerate().take(nlen) {
                if item.weight > weight {
                    pos = i;
                    break;
                }
            }
            for j in (pos..nlen).rev() {
                nodes[j + 1] = nodes[j];
            }
            nodes[pos].weight = weight;
            nodes[pos].sym = (weights.len() - nlen - 1) as i8;
            nlen += 1;
        }

        let mut low = 0usize;
        for _ in 0..nlen.saturating_sub(1) {
            let nnode = HuffNode {
                weight: nodes[low].weight + nodes[low + 1].weight,
                sym: -1,
                ch0: low,
                ch1: low + 1,
            };
            low += 2;
            let mut pos = low;
            while pos < nlen && nodes[pos].weight < nnode.weight {
                pos += 1;
            }
            for j in (pos..nlen).rev() {
                nodes[j + 1] = nodes[j];
            }
            nodes[pos] = nnode;
            nlen += 1;
        }
        if nlen > 0 {
            self.assign_codes(&nodes, nlen - 1, 0, 0);
        }
    }

    fn assign_codes(&mut self, nodes: &[HuffNode], pos: usize, code: u16, len: u8) {
        if nodes[pos].sym >= 0 {
            let idx = nodes[pos].sym as usize;
            if idx < MAX_HUFF_ELEMS {
                self.codes[idx] = code;
                self.bits[idx] = len;
            }
        } else {
            self.assign_codes(nodes, nodes[pos].ch0, code << 1, len + 1);
            self.assign_codes(nodes, nodes[pos].ch1, (code << 1) | 1, len + 1);
        }
    }
}

pub(super) fn rescale_prob(prob: u8, weights: &[i16; 2], maxval: i32) -> u8 {
    (((i32::from(prob) * i32::from(weights[0]) + 128) >> 8) + i32::from(weights[1]))
        .clamp(1, maxval) as u8
}

const C1S7: i32 = 64_277;
const C2S6: i32 = 60_547;
const C3S5: i32 = 54_491;
const C4S4: i32 = 46_341;
const C5S3: i32 = 36_410;
const C6S2: i32 = 25_080;
const C7S1: i32 = 12_785;

#[inline]
fn mul16(a: i32, b: i32) -> i32 {
    (a * b) >> 16
}

macro_rules! idct_step {
    ($s0:expr, $s1:expr, $s2:expr, $s3:expr, $s4:expr, $s5:expr, $s6:expr, $s7:expr,
     $d0:expr, $d1:expr, $d2:expr, $d3:expr, $d4:expr, $d5:expr, $d6:expr, $d7:expr,
     $bias:expr, $shift:expr, $otype:ty) => {
        let t_a = mul16(C1S7, i32::from($s1)) + mul16(C7S1, i32::from($s7));
        let t_b = mul16(C7S1, i32::from($s1)) - mul16(C1S7, i32::from($s7));
        let t_c = mul16(C3S5, i32::from($s3)) + mul16(C5S3, i32::from($s5));
        let t_d = mul16(C3S5, i32::from($s5)) - mul16(C5S3, i32::from($s3));
        let t_a1 = mul16(C4S4, t_a - t_c);
        let t_b1 = mul16(C4S4, t_b - t_d);
        let t_c = t_a + t_c;
        let t_d = t_b + t_d;
        let t_e = mul16(C4S4, i32::from($s0) + i32::from($s4)) + $bias;
        let t_f = mul16(C4S4, i32::from($s0) - i32::from($s4)) + $bias;
        let t_g = mul16(C2S6, i32::from($s2)) + mul16(C6S2, i32::from($s6));
        let t_h = mul16(C6S2, i32::from($s2)) - mul16(C2S6, i32::from($s6));
        let t_e1 = t_e - t_g;
        let t_g = t_e + t_g;
        let t_a = t_f + t_a1;
        let t_f = t_f - t_a1;
        let t_b = t_b1 - t_h;
        let t_h = t_b1 + t_h;

        $d0 = ((t_g + t_c) >> $shift) as $otype;
        $d7 = ((t_g - t_c) >> $shift) as $otype;
        $d1 = ((t_a + t_h) >> $shift) as $otype;
        $d2 = ((t_a - t_h) >> $shift) as $otype;
        $d3 = ((t_e1 + t_d) >> $shift) as $otype;
        $d4 = ((t_e1 - t_d) >> $shift) as $otype;
        $d5 = ((t_f + t_b) >> $shift) as $otype;
        $d6 = ((t_f - t_b) >> $shift) as $otype;
    };
}

pub(super) fn vp_idct(coeffs: &mut [i16; 64]) {
    let mut tmp = [0i32; 64];
    for (src, dst) in coeffs
        .as_chunks::<8>()
        .0
        .iter()
        .zip(tmp.as_chunks_mut::<8>().0.iter_mut())
    {
        idct_step!(
            src[0], src[1], src[2], src[3], src[4], src[5], src[6], src[7], dst[0], dst[1], dst[2],
            dst[3], dst[4], dst[5], dst[6], dst[7], 0, 0, i32
        );
    }
    for i in 0..8 {
        idct_step!(
            tmp[i],
            tmp[8 + i],
            tmp[16 + i],
            tmp[24 + i],
            tmp[32 + i],
            tmp[40 + i],
            tmp[48 + i],
            tmp[56 + i],
            coeffs[i],
            coeffs[8 + i],
            coeffs[16 + i],
            coeffs[24 + i],
            coeffs[32 + i],
            coeffs[40 + i],
            coeffs[48 + i],
            coeffs[56 + i],
            8,
            4,
            i16
        );
    }
}

pub(super) fn vp_idct_dc(dc0: i16) -> i16 {
    ((mul16(C4S4, mul16(C4S4, i32::from(dc0))) + 8) >> 4) as i16
}

pub(super) fn vp_put_block(
    coeffs: &mut [i16; 64],
    bx: usize,
    by: usize,
    plane: usize,
    frm: &mut VPFrameBuf,
) {
    vp_idct(coeffs);
    let stride = frm.stride[plane];
    let mut off = frm.offset[plane] + bx * 8 + by * 8 * stride;
    for y in 0..8 {
        for x in 0..8 {
            frm.data[off + x] = (i32::from(coeffs[x + y * 8]) + 128).clamp(0, 255) as u8;
        }
        off += stride;
    }
}

pub(super) fn vp_put_block_ilace(
    coeffs: &mut [i16; 64],
    bx: usize,
    by: usize,
    plane: usize,
    frm: &mut VPFrameBuf,
) {
    vp_idct(coeffs);
    let stride = frm.stride[plane];
    let mut off = frm.offset[plane] + bx * 8 + ((by & !1) * 8 + (by & 1)) * stride;
    for y in 0..8 {
        for x in 0..8 {
            frm.data[off + x] = (i32::from(coeffs[x + y * 8]) + 128).clamp(0, 255) as u8;
        }
        off += stride * 2;
    }
}

pub(super) fn vp_put_block_dc(
    coeffs: &mut [i16; 64],
    bx: usize,
    by: usize,
    plane: usize,
    frm: &mut VPFrameBuf,
) {
    let dc = (i32::from(vp_idct_dc(coeffs[0])) + 128).clamp(0, 255) as u8;
    let stride = frm.stride[plane];
    let mut off = frm.offset[plane] + bx * 8 + by * 8 * stride;
    for _ in 0..8 {
        frm.data[off..off + 8].fill(dc);
        off += stride;
    }
}

pub(super) fn vp_add_block(
    coeffs: &mut [i16; 64],
    bx: usize,
    by: usize,
    plane: usize,
    frm: &mut VPFrameBuf,
) {
    vp_idct(coeffs);
    let stride = frm.stride[plane];
    let mut off = frm.offset[plane] + bx * 8 + by * 8 * stride;
    for y in 0..8 {
        for x in 0..8 {
            frm.data[off + x] =
                (i32::from(coeffs[x + y * 8]) + i32::from(frm.data[off + x])).clamp(0, 255) as u8;
        }
        off += stride;
    }
}

pub(super) fn vp_add_block_ilace(
    coeffs: &mut [i16; 64],
    bx: usize,
    by: usize,
    plane: usize,
    frm: &mut VPFrameBuf,
) {
    vp_idct(coeffs);
    let stride = frm.stride[plane];
    let mut off = frm.offset[plane] + bx * 8 + ((by & !1) * 8 + (by & 1)) * stride;
    for y in 0..8 {
        for x in 0..8 {
            frm.data[off + x] =
                (i32::from(coeffs[x + y * 8]) + i32::from(frm.data[off + x])).clamp(0, 255) as u8;
        }
        off += stride * 2;
    }
}

pub(super) fn vp_add_block_dc(
    coeffs: &mut [i16; 64],
    bx: usize,
    by: usize,
    plane: usize,
    frm: &mut VPFrameBuf,
) {
    let dc = i32::from(vp_idct_dc(coeffs[0]));
    let stride = frm.stride[plane];
    let mut off = frm.offset[plane] + bx * 8 + by * 8 * stride;
    for _ in 0..8 {
        for x in 0..8 {
            frm.data[off + x] = (dc + i32::from(frm.data[off + x])).clamp(0, 255) as u8;
        }
        off += stride;
    }
}

pub(super) fn vp31_loop_filter(
    data: &mut [u8],
    mut off: usize,
    step: usize,
    stride: usize,
    len: usize,
    loop_str: i16,
) {
    for _ in 0..len {
        let a = i16::from(data[off - step * 2]);
        let b = i16::from(data[off - step]);
        let c = i16::from(data[off]);
        let d = i16::from(data[off + step]);
        let mut diff = ((a - d) + 3 * (c - b) + 4) >> 3;
        if diff.abs() >= 2 * loop_str {
            diff = 0;
        } else if diff.abs() >= loop_str {
            diff = if diff < 0 {
                -diff - 2 * loop_str
            } else {
                -diff + 2 * loop_str
            };
        }
        if diff != 0 {
            data[off - step] = (b + diff).clamp(0, 255) as u8;
            data[off] = (c - diff).clamp(0, 255) as u8;
        }
        off += stride;
    }
}

#[allow(clippy::too_many_arguments)]
pub(super) fn get_block(
    dst: &mut [u8],
    dstride: usize,
    src: &VPFrameBuf,
    comp: usize,
    dx: usize,
    dy: usize,
    mv_x: i16,
    mv_y: i16,
) {
    let w = src.plane_w[comp];
    let h = src.plane_h[comp];
    if w == 0 || h == 0 {
        return;
    }
    let sx = (dx as isize) + isize::from(mv_x);
    let sy = (dy as isize) + isize::from(mv_y);
    let sstride = src.stride[comp];
    let soff = src.offset[comp];

    if sx - 2 < 0 || sx + 10 > w as isize || sy - 2 < 0 || sy + 10 > h as isize {
        for y in 0..12 {
            let cy = (sy - 2 + y as isize).clamp(0, h as isize - 1) as usize;
            for x in 0..12 {
                let cx = (sx - 2 + x as isize).clamp(0, w as isize - 1) as usize;
                dst[x + y * dstride] = src.data[soff + cx + cy * sstride];
            }
        }
    } else {
        let saddr = soff + ((sx - 2) as usize) + ((sy - 2) as usize) * sstride;
        let sslice = &src.data[saddr..];
        for (dline, sline) in dst.chunks_mut(dstride).zip(sslice.chunks(sstride)).take(12) {
            dline[..12].copy_from_slice(&sline[..12]);
        }
    }
}

pub(super) fn calc_variance(src: &[u8], stride: usize) -> u16 {
    let mut sum = 0u32;
    let mut ssum = 0u32;
    for line in src.chunks(stride * 2).take(4) {
        for el in line.iter().take(8).step_by(2) {
            let pix = u32::from(*el);
            sum += pix;
            ssum += pix * pix;
        }
    }
    ((ssum * 16 - sum * sum) >> 8) as u16
}

#[inline]
fn bilinear_tap(a: u8, b: u8, c: u16) -> u8 {
    ((u16::from(a) * (8 - c) + u16::from(b) * c + 4) >> 3) as u8
}

#[inline]
fn bicubic_tap(src: &[u8], off: usize, step: usize, coeffs: &[i16; 4]) -> u8 {
    ((i32::from(src[off - step]) * i32::from(coeffs[0])
        + i32::from(src[off]) * i32::from(coeffs[1])
        + i32::from(src[off + step]) * i32::from(coeffs[2])
        + i32::from(src[off + step * 2]) * i32::from(coeffs[3])
        + 64)
        >> 7)
        .clamp(0, 255) as u8
}

pub(super) fn mc_bilinear(
    dst: &mut [u8],
    dstride: usize,
    src: &[u8],
    mut soff: usize,
    sstride: usize,
    mx: u16,
    my: u16,
) {
    if my == 0 {
        for dline in dst.chunks_mut(dstride).take(8) {
            for (i, out) in dline.iter_mut().enumerate().take(8) {
                *out = bilinear_tap(src[soff + i], src[soff + i + 1], mx);
            }
            soff += sstride;
        }
    } else if mx == 0 {
        for dline in dst.chunks_mut(dstride).take(8) {
            for (i, out) in dline.iter_mut().enumerate().take(8) {
                *out = bilinear_tap(src[soff + i], src[soff + i + sstride], my);
            }
            soff += sstride;
        }
    } else {
        let mut tmp = [0u8; 8];
        for (i, slot) in tmp.iter_mut().enumerate() {
            *slot = bilinear_tap(src[soff + i], src[soff + i + 1], mx);
        }
        soff += sstride;
        for dline in dst.chunks_mut(dstride).take(8) {
            for (i, out) in dline.iter_mut().enumerate().take(8) {
                let cur = bilinear_tap(src[soff + i], src[soff + i + 1], mx);
                *out = bilinear_tap(tmp[i], cur, my);
                tmp[i] = cur;
            }
            soff += sstride;
        }
    }
}

pub(super) fn mc_bicubic(
    dst: &mut [u8],
    dstride: usize,
    src: &[u8],
    mut soff: usize,
    sstride: usize,
    coeffs_w: &[i16; 4],
    coeffs_h: &[i16; 4],
) {
    if coeffs_h[1] == 128 {
        for dline in dst.chunks_mut(dstride).take(8) {
            for (i, out) in dline.iter_mut().enumerate().take(8) {
                *out = bicubic_tap(src, soff + i, 1, coeffs_w);
            }
            soff += sstride;
        }
    } else if coeffs_w[1] == 128 {
        for dline in dst.chunks_mut(dstride).take(8) {
            for (i, out) in dline.iter_mut().enumerate().take(8) {
                *out = bicubic_tap(src, soff + i, sstride, coeffs_h);
            }
            soff += sstride;
        }
    } else {
        let mut buf = [0u8; 16 * 11];
        soff -= sstride;
        for dline in buf.chunks_mut(16) {
            for (i, out) in dline.iter_mut().enumerate().take(8) {
                *out = bicubic_tap(src, soff + i, 1, coeffs_w);
            }
            soff += sstride;
        }
        let mut boff = 16usize;
        for dline in dst.chunks_mut(dstride).take(8) {
            for (i, out) in dline.iter_mut().enumerate().take(8) {
                *out = bicubic_tap(&buf, boff + i, 16, coeffs_h);
            }
            boff += 16;
        }
    }
}
