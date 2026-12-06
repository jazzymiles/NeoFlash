//! On2 VP6 / VP6-Alpha bitstream frame decoder (`VP6BR` + `VP56Decoder`).
//!
//! Adapted from `ruffle-rs/nihav-vp6` (`nihav-duck/src/codecs/{vpcommon,vp56,vp6}.rs`,
//! commit `b412f20bb62d3e84a022e34a2cdb08f84584a58f`), MIT License, Copyright (c) 2021 Kostya Shishkov.

use std::sync::Arc;

use super::dsp_and_huff::{
    BoolCoder, MV, VP6Huff, VPFrameBuf, VPShuffler, Vp6BitReader, ZERO_MV, calc_variance,
    get_block, mc_bicubic, mc_bilinear, rescale_prob, vp_add_block, vp_add_block_dc,
    vp_add_block_ilace, vp_put_block, vp_put_block_dc, vp_put_block_ilace, vp31_loop_filter,
};
use super::tables::{
    DEFAULT_XMITTED_PROBS, HAS_COEF_PROBS, HAS_NZ_PROB, HAS_RAW_PROB, HAS_SCAN_UPD_PROBS,
    HAS_SIGN_PROB, HAS_TREE_PROB, HAS_ZERO_RUN_PROBS, LONG_VECTOR_ORDER, NZ_PROBS, RAW_PROBS,
    TOKEN_EOB, TOKEN_LARGE, TREE_PROBS, VERSION_VP60, VERSION_VP62, VP6_AC_PROBS,
    VP6_ADVANCED_PROFILE, VP6_BICUBIC_COEFFS, VP6_COEF_ADD_BITS, VP6_DC_WEIGHTS,
    VP6_DEFAULT_SCAN_ORDER, VP6_IDX_TO_AC_BAND, VP6_INTERLACED_SCAN_ORDER, VP6_SIMPLE_PROFILE,
    VP56_AC_QUANTS, VP56_COEF_ADD_PROBS, VP56_COEF_BASE, VP56_DC_QUANTS, VP56_FILTER_LIMITS,
    VP56_MODE_VQ, ZERO_RUN_PROBS, ZIGZAG,
};
use super::{Vp6Error, Vp6Result};

macro_rules! validate {
    ($cond:expr) => {
        if !($cond) {
            return Err(Vp6Error::InvalidData);
        }
    };
}

macro_rules! vp_tree {
    ($bc:expr, $prob:expr, $node1:expr, $node2:expr) => {
        if !$bc.read_prob($prob) {
            $node1
        } else {
            $node2
        }
    };
    ($leaf:expr) => {
        $leaf
    };
}

const VP_REF_INTER: u8 = 1;
const VP_REF_GOLDEN: u8 = 2;
const INVALID_REF: u8 = 42;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Default)]
enum VPMBType {
    #[default]
    Intra,
    InterNoMV,
    InterMV,
    InterNearest,
    InterNear,
    InterFourMV,
    GoldenNoMV,
    GoldenMV,
    GoldenNearest,
    GoldenNear,
}

impl VPMBType {
    fn is_intra(self) -> bool {
        self == Self::Intra
    }

    fn get_ref_id(self) -> u8 {
        match self {
            Self::Intra => 0,
            Self::InterNoMV
            | Self::InterMV
            | Self::InterNearest
            | Self::InterNear
            | Self::InterFourMV => VP_REF_INTER,
            _ => VP_REF_GOLDEN,
        }
    }
}

#[derive(Clone, Copy, Debug, Default)]
pub(super) struct VP56Header {
    pub is_intra: bool,
    pub is_golden: bool,
    pub quant: u8,
    pub multistream: bool,
    pub use_huffman: bool,
    pub version: u8,
    pub profile: u8,
    pub interlaced: bool,
    pub offset: u16,
    pub mb_w: u8,
    pub mb_h: u8,
    pub disp_w: u8,
    pub disp_h: u8,
    pub scale: u8,
}

#[derive(Clone, Copy, Default)]
struct VP56MVModel {
    nz_prob: u8,
    sign_prob: u8,
    raw_probs: [u8; 8],
    tree_probs: [u8; 7],
}

#[derive(Clone, Copy, Default)]
struct VP56MBTypeModel {
    probs: [u8; 10],
}

#[derive(Clone, Copy, Default)]
struct VP56CoeffModel {
    dc_token_probs: [[[u8; 5]; 6]; 6],
    dc_value_probs: [u8; 11],
    ac_val_probs: [[[u8; 11]; 6]; 3],
}

struct VP6Models {
    scan_order: [usize; 64],
    scan: [usize; 64],
    zigzag: [usize; 64],
    zero_run_probs: [[u8; 14]; 2],
}

impl VP6Models {
    fn new() -> Self {
        Self {
            scan_order: [0; 64],
            scan: [0; 64],
            zigzag: [0; 64],
            zero_run_probs: [[0; 14]; 2],
        }
    }
}

#[derive(Clone, Copy, Default)]
struct VP6HuffModels {
    dc_token_tree: [VP6Huff; 2],
    ac_token_tree: [[[VP6Huff; 6]; 3]; 2],
    zero_run_tree: [VP6Huff; 2],
}

struct VP56Models {
    mv_models: [VP56MVModel; 2],
    mbtype_models: [[VP56MBTypeModel; 10]; 3],
    coeff_models: [VP56CoeffModel; 2],
    prob_xmitted: [[u8; 20]; 3],
    vp6models: VP6Models,
    vp6huff: VP6HuffModels,
}

impl VP56Models {
    fn new() -> Self {
        Self {
            mv_models: [VP56MVModel::default(); 2],
            mbtype_models: [[VP56MBTypeModel::default(); 10]; 3],
            coeff_models: [VP56CoeffModel::default(); 2],
            prob_xmitted: [[0; 20]; 3],
            vp6models: VP6Models::new(),
            vp6huff: VP6HuffModels::default(),
        }
    }
}

enum CoeffReader<'a> {
    None,
    Bool(BoolCoder<'a>),
    Huff(Vp6BitReader<'a>),
}

#[derive(Clone, Copy, Default)]
struct MBInfo {
    mb_type: VPMBType,
    mv: MV,
}

struct FrameState {
    mb_x: usize,
    mb_y: usize,
    plane: usize,
    coeff_cat: [[u8; 64]; 4],
    last_idx: [usize; 4],
    top_ctx: u8,
    ctx_idx: usize,
    dc_quant: i16,
    ac_quant: i16,
    dc_zero_run: [usize; 2],
    ac_zero_run: [usize; 2],
}

impl FrameState {
    fn new() -> Self {
        Self {
            mb_x: 0,
            mb_y: 0,
            plane: 0,
            coeff_cat: [[0; 64]; 4],
            last_idx: [0; 4],
            top_ctx: 0,
            ctx_idx: 0,
            dc_quant: 0,
            ac_quant: 0,
            dc_zero_run: [0; 2],
            ac_zero_run: [0; 2],
        }
    }
}

#[derive(Default)]
struct VP56DCPred {
    dc_y: Vec<i16>,
    dc_u: Vec<i16>,
    dc_v: Vec<i16>,
    ldc_y: [i16; 2],
    ldc_u: i16,
    ldc_v: i16,
    ref_y: Vec<u8>,
    ref_c: Vec<u8>,
    ref_left: u8,
    y_idx: usize,
    c_idx: usize,
}

impl VP56DCPred {
    fn resize(&mut self, mb_w: usize) {
        self.dc_y.resize(mb_w * 2 + 2, 0);
        self.dc_u.resize(mb_w + 2, 0);
        self.dc_v.resize(mb_w + 2, 0);
        self.ref_y.resize(mb_w * 2 + 2, INVALID_REF);
        self.ref_c.resize(mb_w + 2, INVALID_REF);
        self.ref_c[0] = 0;
    }

    fn reset(&mut self) {
        self.update_row();
        for el in self.ref_y.iter_mut().skip(1) {
            *el = INVALID_REF;
        }
        for el in self.ref_c.iter_mut().skip(1) {
            *el = INVALID_REF;
        }
    }

    fn update_row(&mut self) {
        self.y_idx = 1;
        self.c_idx = 1;
        self.ldc_y = [0; 2];
        self.ldc_u = 0;
        self.ldc_v = 0;
        self.ref_left = INVALID_REF;
    }

    fn next_mb(&mut self) {
        self.y_idx += 2;
        self.c_idx += 1;
    }
}

#[derive(Default)]
pub(super) struct VP6ParserState {
    vpversion: u8,
    profile: u8,
    interlaced: bool,
    do_pm: bool,
    loop_mode: u8,
    autosel_pm: bool,
    var_thresh: u16,
    mv_thresh: u8,
    bicubic: bool,
    filter_alpha: usize,
}

fn update_scan(model: &mut VP6Models) {
    let mut idx = 1usize;
    for band in 0..16 {
        for i in 1..64 {
            if model.scan_order[i] == band {
                model.scan[idx] = i;
                idx += 1;
            }
        }
    }
    for i in 1..64 {
        model.zigzag[i] = ZIGZAG[model.scan[i]];
    }
}

fn reset_scan(model: &mut VP6Models, interlaced: bool) {
    if !interlaced {
        model.scan_order.copy_from_slice(&VP6_DEFAULT_SCAN_ORDER);
    } else {
        model.scan_order.copy_from_slice(&VP6_INTERLACED_SCAN_ORDER);
    }
    for (i, slot) in model.scan.iter_mut().enumerate() {
        *slot = i;
    }
    model.zigzag.copy_from_slice(&ZIGZAG);
}

fn expand_token_bc(bc: &mut BoolCoder<'_>, val_probs: &[u8; 11], token: u8) -> i16 {
    let mut sign = false;
    let level = if token < TOKEN_LARGE {
        if token != 0 {
            sign = bc.read_bool();
        }
        i16::from(token)
    } else {
        let cat: usize = vp_tree!(
            bc,
            val_probs[6],
            vp_tree!(bc, val_probs[7], 0, 1),
            vp_tree!(
                bc,
                val_probs[8],
                vp_tree!(bc, val_probs[9], 2, 3),
                vp_tree!(bc, val_probs[10], 4, 5)
            )
        );
        let mut add = 0i16;
        for &prob in &VP56_COEF_ADD_PROBS[cat] {
            if prob == 128 {
                break;
            }
            add = (add << 1) | i16::from(bc.read_prob(prob));
        }
        sign = bc.read_bool();
        VP56_COEF_BASE[cat] + add
    };
    if !sign { level } else { -level }
}

fn decode_token_bc(
    bc: &mut BoolCoder<'_>,
    probs: &[u8],
    prob34: u8,
    is_dc: bool,
    has_nnz: bool,
) -> u8 {
    if has_nnz && !bc.read_prob(probs[0]) {
        if is_dc || bc.read_prob(probs[1]) {
            0
        } else {
            TOKEN_EOB
        }
    } else {
        vp_tree!(
            bc,
            probs[2],
            1,
            vp_tree!(
                bc,
                probs[3],
                vp_tree!(bc, probs[4], 2, vp_tree!(bc, prob34, 3, 4)),
                TOKEN_LARGE
            )
        )
    }
}

fn decode_zero_run_bc(bc: &mut BoolCoder<'_>, probs: &[u8; 14]) -> usize {
    let val = vp_tree!(
        bc,
        probs[0],
        vp_tree!(
            bc,
            probs[1],
            vp_tree!(bc, probs[2], 0, 1),
            vp_tree!(bc, probs[3], 2, 3)
        ),
        vp_tree!(
            bc,
            probs[4],
            vp_tree!(
                bc,
                probs[5],
                vp_tree!(bc, probs[6], 4, 5),
                vp_tree!(bc, probs[7], 6, 7)
            ),
            42
        )
    );
    if val != 42 {
        val
    } else {
        let mut nval = 8usize;
        for i in 0..6 {
            nval += usize::from(bc.read_prob(probs[i + 8])) << i;
        }
        nval
    }
}

fn decode_token_huff(br: &mut Vp6BitReader<'_>, huff: &VP6Huff) -> Vp6Result<(i16, bool)> {
    let tok = br.read_huff(huff)?;
    match tok {
        0 => Ok((0, false)),
        1..=4 => {
            let v = i16::from(tok);
            Ok((if !br.read_bool()? { v } else { -v }, false))
        }
        5..=10 => {
            let base = (tok - 5) as usize;
            let add_bits = br.read(VP6_COEF_ADD_BITS[base])? as i16;
            let val = VP56_COEF_BASE[base] + add_bits;
            Ok((if !br.read_bool()? { val } else { -val }, false))
        }
        _ => Ok((0, true)),
    }
}

fn decode_eob_run_huff(br: &mut Vp6BitReader<'_>) -> Vp6Result<usize> {
    match br.read(2)? {
        0 => Ok(0),
        1 => Ok(1),
        2 => Ok((br.read(2)? as usize) + 2),
        _ => {
            if br.read_bool()? {
                Ok((br.read(6)? as usize) + 10)
            } else {
                Ok((br.read(2)? as usize) + 6)
            }
        }
    }
}

fn decode_zero_run_huff(br: &mut Vp6BitReader<'_>, huff: &VP6Huff) -> Vp6Result<usize> {
    let val = br.read_huff(huff)?;
    if val < 8 {
        Ok(usize::from(val))
    } else {
        Ok((br.read(6)? as usize) + 8)
    }
}

impl VP6ParserState {
    pub(super) fn parse_header(&mut self, bc: &mut BoolCoder<'_>) -> Vp6Result<VP56Header> {
        let mut hdr = VP56Header::default();
        let mut br = Vp6BitReader::new(bc.src);

        hdr.is_intra = !br.read_bool()?;
        hdr.is_golden = hdr.is_intra;
        hdr.quant = br.read(6)? as u8;
        hdr.multistream = br.read_bool()?;
        if hdr.is_intra {
            hdr.version = br.read(5)? as u8;
            validate!((VERSION_VP60..=VERSION_VP62).contains(&hdr.version));
            hdr.profile = br.read(2)? as u8;
            validate!(hdr.profile == VP6_SIMPLE_PROFILE || hdr.profile == VP6_ADVANCED_PROFILE);
            hdr.interlaced = br.read_bool()?;
        } else {
            validate!(self.vpversion >= VERSION_VP60);
            hdr.version = self.vpversion;
            hdr.profile = self.profile;
            hdr.interlaced = self.interlaced;
        }
        if hdr.multistream || hdr.profile == VP6_SIMPLE_PROFILE {
            hdr.offset = br.read(16)? as u16;
            validate!(hdr.offset > if hdr.is_intra { 6 } else { 2 });
            hdr.multistream = true;
        }
        let bytes = br.tell() >> 3;
        bc.skip_bytes(bytes);
        self.loop_mode = 0;
        if hdr.is_intra {
            hdr.mb_h = bc.read_bits(8) as u8;
            hdr.mb_w = bc.read_bits(8) as u8;
            hdr.disp_h = bc.read_bits(8) as u8;
            hdr.disp_w = bc.read_bits(8) as u8;
            validate!(hdr.mb_h > 0 && hdr.mb_w > 0);
            hdr.scale = bc.read_bits(2) as u8;
        } else {
            hdr.is_golden = bc.read_bool();
            if hdr.profile == VP6_ADVANCED_PROFILE {
                self.loop_mode = u8::from(bc.read_bool());
                if self.loop_mode != 0 {
                    self.loop_mode += u8::from(bc.read_bool());
                    validate!(self.loop_mode <= 1);
                }
                if hdr.version == VERSION_VP62 {
                    self.do_pm = bc.read_bool();
                }
            }
        }

        if hdr.profile == VP6_ADVANCED_PROFILE && (hdr.is_intra || self.do_pm) {
            self.autosel_pm = bc.read_bool();
            if self.autosel_pm {
                self.var_thresh = bc.read_bits(5) as u16;
                if hdr.version != VERSION_VP62 {
                    self.var_thresh <<= 5;
                }
                self.mv_thresh = bc.read_bits(3) as u8;
            } else {
                self.bicubic = bc.read_bool();
            }
            self.filter_alpha = if hdr.version == VERSION_VP62 {
                bc.read_bits(4) as usize
            } else {
                16
            };
        }

        hdr.use_huffman = bc.read_bool();
        self.vpversion = hdr.version;
        self.profile = hdr.profile;
        self.interlaced = hdr.interlaced;
        Ok(hdr)
    }

    fn decode_mv_comp(&self, bc: &mut BoolCoder<'_>, model: &VP56MVModel) -> i16 {
        let val = if !bc.read_prob(model.nz_prob) {
            vp_tree!(
                bc,
                model.tree_probs[0],
                vp_tree!(
                    bc,
                    model.tree_probs[1],
                    vp_tree!(bc, model.tree_probs[2], 0, 1),
                    vp_tree!(bc, model.tree_probs[3], 2, 3)
                ),
                vp_tree!(
                    bc,
                    model.tree_probs[4],
                    vp_tree!(bc, model.tree_probs[5], 4, 5),
                    vp_tree!(bc, model.tree_probs[6], 6, 7)
                )
            )
        } else {
            let mut raw = 0i16;
            for &ord in &LONG_VECTOR_ORDER {
                raw |= i16::from(bc.read_prob(model.raw_probs[ord])) << ord;
            }
            if (raw & 0xF0) != 0 {
                raw |= i16::from(bc.read_prob(model.raw_probs[3])) << 3;
            } else {
                raw |= 1 << 3;
            }
            raw
        };
        if val != 0 && bc.read_prob(model.sign_prob) {
            -val
        } else {
            val
        }
    }

    fn reset_models(&self, models: &mut VP56Models) {
        for (i, mdl) in models.mv_models.iter_mut().enumerate() {
            mdl.nz_prob = NZ_PROBS[i];
            mdl.sign_prob = 128;
            mdl.raw_probs.copy_from_slice(&RAW_PROBS[i]);
            mdl.tree_probs.copy_from_slice(&TREE_PROBS[i]);
        }
        models
            .vp6models
            .zero_run_probs
            .copy_from_slice(&ZERO_RUN_PROBS);
        reset_scan(&mut models.vp6models, self.interlaced);
    }

    fn decode_mv_models(&self, bc: &mut BoolCoder<'_>, models: &mut [VP56MVModel; 2]) {
        for comp in 0..2 {
            if bc.read_prob(HAS_NZ_PROB[comp]) {
                models[comp].nz_prob = bc.read_probability();
            }
            if bc.read_prob(HAS_SIGN_PROB[comp]) {
                models[comp].sign_prob = bc.read_probability();
            }
        }
        for comp in 0..2 {
            for (i, &prob) in HAS_TREE_PROB[comp].iter().enumerate() {
                if bc.read_prob(prob) {
                    models[comp].tree_probs[i] = bc.read_probability();
                }
            }
        }
        for comp in 0..2 {
            for (i, &prob) in HAS_RAW_PROB[comp].iter().enumerate() {
                if bc.read_prob(prob) {
                    models[comp].raw_probs[i] = bc.read_probability();
                }
            }
        }
    }

    fn decode_coeff_models(&self, bc: &mut BoolCoder<'_>, models: &mut VP56Models, is_intra: bool) {
        let mut def_prob = [128u8; 11];
        for (plane, has_probs) in HAS_COEF_PROBS.iter().enumerate() {
            for (i, &has_p) in has_probs.iter().enumerate() {
                if bc.read_prob(has_p) {
                    def_prob[i] = bc.read_probability();
                    models.coeff_models[plane].dc_value_probs[i] = def_prob[i];
                } else if is_intra {
                    models.coeff_models[plane].dc_value_probs[i] = def_prob[i];
                }
            }
        }

        if bc.read_bool() {
            for (i, &upd_p) in HAS_SCAN_UPD_PROBS.iter().enumerate().skip(1) {
                if bc.read_prob(upd_p) {
                    models.vp6models.scan_order[i] = bc.read_bits(4) as usize;
                }
            }
            update_scan(&mut models.vp6models);
        } else {
            reset_scan(&mut models.vp6models, self.interlaced);
        }

        for (comp, has_zprobs) in HAS_ZERO_RUN_PROBS.iter().enumerate() {
            for (i, &has_zp) in has_zprobs.iter().enumerate() {
                if bc.read_prob(has_zp) {
                    models.vp6models.zero_run_probs[comp][i] = bc.read_probability();
                }
            }
        }

        for (ctype, plane_groups) in VP6_AC_PROBS.iter().enumerate() {
            for (plane, groups) in plane_groups.iter().enumerate() {
                for (group, probs) in groups.iter().enumerate() {
                    for (i, &ac_p) in probs.iter().enumerate() {
                        if bc.read_prob(ac_p) {
                            def_prob[i] = bc.read_probability();
                            models.coeff_models[plane].ac_val_probs[ctype][group][i] = def_prob[i];
                        } else if is_intra {
                            models.coeff_models[plane].ac_val_probs[ctype][group][i] = def_prob[i];
                        }
                    }
                }
            }
        }
        for mdl in &mut models.coeff_models {
            for i in 0..3 {
                for (k, weights) in VP6_DC_WEIGHTS.iter().enumerate() {
                    mdl.dc_token_probs[0][i][k] =
                        rescale_prob(mdl.dc_value_probs[k], &weights[i], 255);
                }
            }
        }
    }

    fn decode_block(
        &self,
        bc: &mut BoolCoder<'_>,
        coeffs: &mut [i16; 64],
        model: &VP56CoeffModel,
        vp6model: &VP6Models,
        fstate: &mut FrameState,
    ) -> Vp6Result<()> {
        let left_ctx = usize::from(fstate.coeff_cat[fstate.ctx_idx][0]);
        let top_ctx = usize::from(fstate.top_ctx);
        let dc_mode = (top_ctx + left_ctx).min(2);
        let token = decode_token_bc(
            bc,
            &model.dc_token_probs[0][dc_mode],
            model.dc_value_probs[5],
            true,
            true,
        );
        let val = expand_token_bc(bc, &model.dc_value_probs, token);
        coeffs[0] = val;
        fstate.last_idx[fstate.ctx_idx] = 0;

        let mut idx = 1usize;
        let mut last_val = val;
        while idx < 64 {
            let ac_band = VP6_IDX_TO_AC_BAND[idx];
            let ac_mode = last_val.unsigned_abs().min(2) as usize;
            let has_nnz = idx == 1 || last_val != 0;
            let token = decode_token_bc(
                bc,
                &model.ac_val_probs[ac_mode][ac_band],
                model.ac_val_probs[ac_mode][ac_band][5],
                false,
                has_nnz,
            );
            if token == TOKEN_EOB {
                break;
            }
            let ac_val = expand_token_bc(bc, &model.ac_val_probs[ac_mode][ac_band], token);
            coeffs[vp6model.zigzag[idx]] = ac_val.wrapping_mul(fstate.ac_quant);
            idx += 1;
            last_val = ac_val;
            if ac_val == 0 {
                idx += decode_zero_run_bc(bc, &vp6model.zero_run_probs[usize::from(idx >= 7)]);
                validate!(idx <= 64);
            }
        }
        fstate.coeff_cat[fstate.ctx_idx][0] = u8::from(coeffs[0] != 0);
        fstate.top_ctx = fstate.coeff_cat[fstate.ctx_idx][0];
        fstate.last_idx[fstate.ctx_idx] = idx;
        Ok(())
    }

    fn decode_block_huff(
        &self,
        br: &mut Vp6BitReader<'_>,
        coeffs: &mut [i16; 64],
        vp6model: &VP6Models,
        model: &VP6HuffModels,
        fstate: &mut FrameState,
    ) -> Vp6Result<()> {
        let plane = usize::from(fstate.plane != 0 && fstate.plane != 3);
        let mut last_val;

        if fstate.dc_zero_run[plane] == 0 {
            let (val, eob) = decode_token_huff(br, &model.dc_token_tree[plane])?;
            if eob {
                return Ok(());
            }
            last_val = val;
            coeffs[0] = val;
            if val == 0 {
                fstate.dc_zero_run[plane] = decode_eob_run_huff(br)?;
            }
        } else {
            last_val = 0;
            fstate.dc_zero_run[plane] -= 1;
        }

        if fstate.ac_zero_run[plane] > 0 {
            fstate.ac_zero_run[plane] -= 1;
            fstate.last_idx[fstate.ctx_idx] = 0;
            return Ok(());
        }

        let mut idx = 1usize;
        while idx < 64 {
            let ac_band = VP6_IDX_TO_AC_BAND[idx].min(3);
            let ac_mode = last_val.unsigned_abs().min(2) as usize;
            let (val, eob) = decode_token_huff(br, &model.ac_token_tree[plane][ac_mode][ac_band])?;
            if eob {
                if idx == 1 {
                    fstate.ac_zero_run[plane] = decode_eob_run_huff(br)?;
                }
                break;
            }
            coeffs[vp6model.zigzag[idx]] = val.wrapping_mul(fstate.ac_quant);
            idx += 1;
            last_val = val;
            if val == 0 {
                idx += decode_zero_run_huff(br, &model.zero_run_tree[usize::from(idx >= 7)])?;
                validate!(idx <= 64);
            }
        }
        fstate.last_idx[fstate.ctx_idx] = idx;
        Ok(())
    }

    #[allow(clippy::too_many_arguments)]
    fn mc_block(
        &self,
        dst: &mut VPFrameBuf,
        src: &VPFrameBuf,
        plane: usize,
        x: usize,
        y: usize,
        mv: MV,
        loop_str: i16,
    ) {
        let is_luma = plane != 1 && plane != 2;
        let (sx, sy, mx, my, msx, msy) = if is_luma {
            (
                mv.x >> 2,
                mv.y >> 2,
                (mv.x & 3) << 1,
                (mv.y & 3) << 1,
                mv.x / 4,
                mv.y / 4,
            )
        } else {
            (mv.x >> 3, mv.y >> 3, mv.x & 7, mv.y & 7, mv.x / 8, mv.y / 8)
        };
        let mut tmp_blk = [0u8; 16 * 16];
        get_block(&mut tmp_blk, 16, src, plane, x, y, sx, sy);
        if self.loop_mode != 0 {
            if (msx & 7) != 0 {
                let foff = (8 - (sx & 7)) as usize;
                vp31_loop_filter(&mut tmp_blk, 2 + foff, 1, 16, 12, loop_str);
            }
            if (msy & 7) != 0 {
                let foff = (8 - (sy & 7)) as usize;
                vp31_loop_filter(&mut tmp_blk, (2 + foff) * 16, 16, 1, 12, loop_str);
            }
        }
        let copy_mode = mx == 0 && my == 0;
        let mut bicubic = !copy_mode && is_luma && self.bicubic;
        if is_luma && !copy_mode && self.profile == VP6_ADVANCED_PROFILE {
            if !self.autosel_pm {
                bicubic = true;
            } else {
                let mv_limit = 1i16 << (self.mv_thresh + 1);
                if i32::from(mv.x).abs() <= i32::from(mv_limit)
                    && i32::from(mv.y).abs() <= i32::from(mv_limit)
                {
                    let mut var_off = 16 * 2 + 2;
                    if mv.x < 0 {
                        var_off += 1;
                    }
                    if mv.y < 0 {
                        var_off += 16;
                    }
                    if calc_variance(&tmp_blk[var_off..], 16) >= self.var_thresh {
                        bicubic = true;
                    }
                }
            }
        }
        let dstride = dst.stride[plane];
        let dbuf = &mut dst.data[dst.offset[plane] + x + y * dstride..];
        if copy_mode {
            let sref = &tmp_blk[2 * 16 + 2..];
            for (dline, sline) in dbuf.chunks_mut(dstride).zip(sref.chunks(16)).take(8) {
                dline[..8].copy_from_slice(&sline[..8]);
            }
        } else if bicubic {
            let fa = self.filter_alpha.min(16);
            let coeff_h = &VP6_BICUBIC_COEFFS[fa][mx as usize];
            let coeff_v = &VP6_BICUBIC_COEFFS[fa][my as usize];
            mc_bicubic(dbuf, dstride, &tmp_blk, 16 * 2 + 2, 16, coeff_h, coeff_v);
        } else {
            mc_bilinear(
                dbuf,
                dstride,
                &tmp_blk,
                16 * 2 + 2,
                16,
                mx as u16,
                my as u16,
            );
        }
    }
}

#[inline]
fn rescale_mb_mode_prob(prob: u32, total: u32) -> u8 {
    (255 * prob / (1 + total)) as u8
}

#[inline]
fn map_mb_type(mbtype: VPMBType) -> usize {
    match mbtype {
        VPMBType::InterNoMV => 0,
        VPMBType::Intra => 1,
        VPMBType::InterMV => 2,
        VPMBType::InterNearest => 3,
        VPMBType::InterNear => 4,
        VPMBType::GoldenNoMV => 5,
        VPMBType::GoldenMV => 6,
        VPMBType::InterFourMV => 7,
        VPMBType::GoldenNearest => 8,
        VPMBType::GoldenNear => 9,
    }
}

pub(super) struct VP56CoreDecoder {
    has_alpha: bool,
    parser: VP6ParserState,
    shuf: VPShuffler,
    width: usize,
    height: usize,
    mb_w: usize,
    mb_h: usize,
    models: VP56Models,
    amodels: VP56Models,
    coeffs: [[i16; 64]; 6],
    last_mbt: VPMBType,
    loop_thr: i16,
    ilace_prob: u8,
    ilace_mb: bool,
    mb_info: Vec<MBInfo>,
    fstate: FrameState,
    dc_pred: VP56DCPred,
    last_dc: [[i16; 4]; 3],
    top_ctx: [Vec<u8>; 4],
}

impl VP56CoreDecoder {
    pub(super) fn new(has_alpha: bool) -> Self {
        Self {
            has_alpha,
            parser: VP6ParserState::default(),
            shuf: VPShuffler::default(),
            width: 0,
            height: 0,
            mb_w: 0,
            mb_h: 0,
            models: VP56Models::new(),
            amodels: VP56Models::new(),
            coeffs: [[0; 64]; 6],
            last_mbt: VPMBType::InterNoMV,
            loop_thr: 0,
            ilace_prob: 0,
            ilace_mb: false,
            mb_info: Vec::new(),
            fstate: FrameState::new(),
            dc_pred: VP56DCPred::default(),
            last_dc: [[0; 4]; 3],
            top_ctx: [Vec::new(), Vec::new(), Vec::new(), Vec::new()],
        }
    }

    pub(super) fn has_alpha(&self) -> bool {
        self.has_alpha
    }

    pub(super) fn reset(&mut self) {
        self.shuf.clear();
        self.parser = VP6ParserState::default();
        self.width = 0;
        self.height = 0;
        self.mb_w = 0;
        self.mb_h = 0;
    }

    fn set_dimensions(&mut self, width: usize, height: usize) {
        self.width = width;
        self.height = height;
        self.mb_w = (self.width + 15) >> 4;
        self.mb_h = (self.height + 15) >> 4;
        self.mb_info
            .resize(self.mb_w * self.mb_h, MBInfo::default());
        self.top_ctx = [
            vec![0; self.mb_w * 2],
            vec![0; self.mb_w],
            vec![0; self.mb_w],
            vec![0; self.mb_w * 2],
        ];
        self.dc_pred.resize(self.mb_w);
    }

    pub(super) fn decode_packet(&mut self, src: &[u8]) -> Vp6Result<(Arc<VPFrameBuf>, VP56Header)> {
        let (aoffset, mut bc) = if self.has_alpha {
            validate!(src.len() >= 7);
            let off =
                (usize::from(src[0]) << 16) | (usize::from(src[1]) << 8) | usize::from(src[2]);
            validate!(off > 0 && off < src.len() - 3);
            (off, BoolCoder::new(&src[3..])?)
        } else {
            validate!(src.len() >= 4);
            (src.len(), BoolCoder::new(src)?)
        };

        let hdr = self.parser.parse_header(&mut bc)?;
        validate!(usize::from(hdr.offset) < aoffset);

        if hdr.is_intra {
            let new_w = usize::from(hdr.mb_w) * 16;
            let new_h = usize::from(hdr.mb_h) * 16;
            validate!(new_w > 0 && new_h > 0 && new_w <= 4096 && new_h <= 4096);
            if usize::from(hdr.mb_w) != self.mb_w || usize::from(hdr.mb_h) != self.mb_h {
                self.set_dimensions(new_w, new_h);
            }
            self.shuf.clear();
        } else if !self.shuf.has_refs() || self.mb_w == 0 || self.mb_h == 0 {
            return Err(Vp6Error::MissingReference);
        }

        let mut buf = VPFrameBuf::allocate(self.width, self.height, self.has_alpha)?;
        let psrc = &src[if self.has_alpha { 3 } else { 0 }..][..aoffset];
        self.decode_planes(&mut buf, &mut bc, &hdr, psrc, false)?;

        let mut ahdr_golden = hdr.is_golden;
        if self.has_alpha {
            let asrc = &src[aoffset + 3..];
            let mut abc = BoolCoder::new(asrc)?;
            let ahdr = self.parser.parse_header(&mut abc)?;
            validate!(usize::from(ahdr.offset) < asrc.len());
            if ahdr.is_intra {
                validate!(
                    usize::from(ahdr.mb_w) == self.mb_w && usize::from(ahdr.mb_h) == self.mb_h
                );
            }
            ahdr_golden = ahdr.is_golden;
            std::mem::swap(&mut self.models, &mut self.amodels);
            let alpha_res = self.decode_planes(&mut buf, &mut abc, &ahdr, asrc, true);
            std::mem::swap(&mut self.models, &mut self.amodels);
            alpha_res?;
        }

        let shared = Arc::new(buf);
        if self.has_alpha {
            match (hdr.is_golden, ahdr_golden) {
                (true, true) => self.shuf.add_golden_frame(shared.clone()),
                (true, false) => {
                    if let Some(cur_golden) = self.shuf.get_golden()
                        && cur_golden.width == shared.width
                        && cur_golden.height == shared.height
                    {
                        let mut merged = (*shared).clone();
                        let off = merged.offset[3];
                        let len = merged.stride[3] * self.mb_h * 16;
                        merged.data[off..off + len]
                            .copy_from_slice(&cur_golden.data[off..off + len]);
                        self.shuf.add_golden_frame(Arc::new(merged));
                    } else {
                        self.shuf.add_golden_frame(shared.clone());
                    }
                }
                (false, true) => {
                    if let Some(cur_golden) = self.shuf.get_golden()
                        && cur_golden.width == shared.width
                        && cur_golden.height == shared.height
                    {
                        let mut merged = (*cur_golden).clone();
                        let off = merged.offset[3];
                        let len = merged.stride[3] * self.mb_h * 16;
                        merged.data[off..off + len].copy_from_slice(&shared.data[off..off + len]);
                        self.shuf.add_golden_frame(Arc::new(merged));
                    } else {
                        self.shuf.add_golden_frame(shared.clone());
                    }
                }
                (false, false) => {}
            }
        } else if hdr.is_golden {
            self.shuf.add_golden_frame(shared.clone());
        }
        self.shuf.add_frame(shared.clone());

        Ok((shared, hdr))
    }

    fn decode_planes(
        &mut self,
        dframe: &mut VPFrameBuf,
        bc: &mut BoolCoder<'_>,
        hdr: &VP56Header,
        src: &[u8],
        alpha: bool,
    ) -> Vp6Result<()> {
        let mut cr = if hdr.multistream {
            let off = usize::from(hdr.offset);
            validate!(off < src.len());
            if !hdr.use_huffman {
                CoeffReader::Bool(BoolCoder::new(&src[off..])?)
            } else {
                CoeffReader::Huff(Vp6BitReader::new(&src[off..]))
            }
        } else {
            CoeffReader::None
        };

        if hdr.is_intra {
            self.parser.reset_models(&mut self.models);
            self.models
                .prob_xmitted
                .copy_from_slice(&DEFAULT_XMITTED_PROBS);
        } else {
            self.decode_mode_prob_models(bc)?;
            self.parser.decode_mv_models(bc, &mut self.models.mv_models);
        }
        self.parser
            .decode_coeff_models(bc, &mut self.models, hdr.is_intra);

        if hdr.use_huffman {
            for i in 0..2 {
                self.models.vp6huff.dc_token_tree[i]
                    .build_codes(&self.models.coeff_models[i].dc_value_probs);
            }
            for i in 0..2 {
                for mode in 0..3 {
                    for band in 0..6 {
                        self.models.vp6huff.ac_token_tree[i][mode][band]
                            .build_codes(&self.models.coeff_models[i].ac_val_probs[mode][band]);
                    }
                }
            }
            for i in 0..2 {
                self.models.vp6huff.zero_run_tree[i]
                    .build_codes_zero_run(&self.models.vp6models.zero_run_probs[i]);
            }
        }

        if hdr.interlaced {
            self.ilace_prob = bc.read_bits(8) as u8;
        }

        let q_idx = usize::from(hdr.quant).min(63);
        self.fstate = FrameState::new();
        self.fstate.dc_quant = VP56_DC_QUANTS[q_idx] * 4;
        self.fstate.ac_quant = VP56_AC_QUANTS[q_idx] * 4;
        self.loop_thr = i16::from(VP56_FILTER_LIMITS[q_idx]);

        self.last_mbt = VPMBType::InterNoMV;
        for vec in &mut self.top_ctx {
            vec.fill(0);
        }
        self.last_dc = [[0; 4]; 3];
        self.last_dc[0][1] = 0x80;
        self.last_dc[0][2] = 0x80;
        self.dc_pred.reset();

        self.ilace_mb = false;
        for mb_y in 0..self.mb_h {
            self.fstate.mb_y = mb_y;
            self.fstate.coeff_cat = [[0; 64]; 4];
            self.fstate.last_idx = [24; 4];
            for mb_x in 0..self.mb_w {
                self.fstate.mb_x = mb_x;
                self.decode_mb(dframe, bc, &mut cr, hdr, alpha)?;
                self.dc_pred.next_mb();
            }
            self.dc_pred.update_row();
        }
        Ok(())
    }

    fn decode_mode_prob_models(&mut self, bc: &mut BoolCoder<'_>) -> Vp6Result<()> {
        for (ctx, vq_ctx) in VP56_MODE_VQ.iter().enumerate() {
            if bc.read_prob(174) {
                let idx = bc.read_bits(4) as usize;
                for (i, &val) in vq_ctx[idx].iter().enumerate() {
                    self.models.prob_xmitted[ctx][i ^ 1] = val;
                }
            }
            if bc.read_prob(254) {
                for set in 0..20 {
                    if bc.read_prob(205) {
                        let sign = bc.read_bool();
                        let diff = vp_tree!(
                            bc,
                            171,
                            vp_tree!(bc, 83, 2, 1),
                            vp_tree!(
                                bc,
                                199,
                                vp_tree!(bc, 140, vp_tree!(bc, 125, vp_tree!(bc, 104, 6, 5), 4), 3),
                                bc.read_bits(7)
                            )
                        ) * 4;
                        validate!(diff < 256);
                        let diff = diff as u8;
                        if !sign {
                            validate!(self.models.prob_xmitted[ctx][set ^ 1] <= 255 - diff);
                            self.models.prob_xmitted[ctx][set ^ 1] += diff;
                        } else {
                            validate!(self.models.prob_xmitted[ctx][set ^ 1] >= diff);
                            self.models.prob_xmitted[ctx][set ^ 1] -= diff;
                        }
                    }
                }
            }
        }
        for ctx in 0..3 {
            let prob_xmitted = &self.models.prob_xmitted[ctx];
            for mode in 0..10 {
                let mdl = &mut self.models.mbtype_models[ctx][mode];
                let mut cnt = [0u32; 10];
                let mut total = 0u32;
                for i in 0..10 {
                    if i == mode {
                        continue;
                    }
                    cnt[i] = 100 * u32::from(prob_xmitted[i * 2]);
                    total += cnt[i];
                }
                let sum = u32::from(prob_xmitted[mode * 2]) + u32::from(prob_xmitted[mode * 2 + 1]);
                mdl.probs[9] =
                    255 - rescale_mb_mode_prob(u32::from(prob_xmitted[mode * 2 + 1]), sum);

                let inter_mv0 = cnt[0] + cnt[2];
                let inter_mv1 = cnt[3] + cnt[4];
                let gold_mv0 = cnt[5] + cnt[6];
                let gold_mv1 = cnt[8] + cnt[9];
                let mix = cnt[1] + cnt[7];
                mdl.probs[0] = 1 + rescale_mb_mode_prob(inter_mv0 + inter_mv1, total);
                mdl.probs[1] = 1 + rescale_mb_mode_prob(inter_mv0, inter_mv0 + inter_mv1);
                mdl.probs[2] = 1 + rescale_mb_mode_prob(mix, mix + gold_mv0 + gold_mv1);
                mdl.probs[3] = 1 + rescale_mb_mode_prob(cnt[0], inter_mv0);
                mdl.probs[4] = 1 + rescale_mb_mode_prob(cnt[3], inter_mv1);
                mdl.probs[5] = 1 + rescale_mb_mode_prob(cnt[1], mix);
                mdl.probs[6] = 1 + rescale_mb_mode_prob(gold_mv0, gold_mv0 + gold_mv1);
                mdl.probs[7] = 1 + rescale_mb_mode_prob(cnt[5], gold_mv0);
                mdl.probs[8] = 1 + rescale_mb_mode_prob(cnt[8], gold_mv1);
            }
        }
        Ok(())
    }

    fn find_mv_pred(&self, ref_id: u8) -> (usize, MV, MV, MV) {
        const CAND_POS: [(i8, i8); 12] = [
            (-1, 0),
            (0, -1),
            (-1, -1),
            (-1, 1),
            (-2, 0),
            (0, -2),
            (-1, -2),
            (-2, -1),
            (-2, 1),
            (-1, 2),
            (-2, -2),
            (-2, 2),
        ];

        let mut nearest_mv = ZERO_MV;
        let mut near_mv = ZERO_MV;
        let mut pred_mv = ZERO_MV;
        let mut num_mv = 0usize;

        for (i, &(yoff, xoff)) in CAND_POS.iter().enumerate() {
            let cx = (self.fstate.mb_x as isize) + isize::from(xoff);
            let cy = (self.fstate.mb_y as isize) + isize::from(yoff);
            if cx < 0 || cy < 0 {
                continue;
            }
            let (cx, cy) = (cx as usize, cy as usize);
            if cx >= self.mb_w || cy >= self.mb_h {
                continue;
            }
            let mb_pos = cx + cy * self.mb_w;
            let mv = self.mb_info[mb_pos].mv;
            if self.mb_info[mb_pos].mb_type.get_ref_id() != ref_id || mv == ZERO_MV {
                continue;
            }
            if num_mv == 0 {
                nearest_mv = mv;
                num_mv += 1;
                if i < 2 {
                    pred_mv = mv;
                }
            } else if mv != nearest_mv {
                near_mv = mv;
                num_mv += 1;
                break;
            }
        }
        (num_mv, nearest_mv, near_mv, pred_mv)
    }

    fn decode_mv(&self, bc: &mut BoolCoder<'_>) -> MV {
        MV {
            x: self.parser.decode_mv_comp(bc, &self.models.mv_models[0]),
            y: self.parser.decode_mv_comp(bc, &self.models.mv_models[1]),
        }
    }

    fn decode_mb_type(&mut self, bc: &mut BoolCoder<'_>, ctx: usize) -> VPMBType {
        let probs = &self.models.mbtype_models[ctx][map_mb_type(self.last_mbt)].probs;
        if !bc.read_prob(probs[9]) {
            self.last_mbt = vp_tree!(
                bc,
                probs[0],
                vp_tree!(
                    bc,
                    probs[1],
                    vp_tree!(bc, probs[3], VPMBType::InterNoMV, VPMBType::InterMV),
                    vp_tree!(bc, probs[4], VPMBType::InterNearest, VPMBType::InterNear)
                ),
                vp_tree!(
                    bc,
                    probs[2],
                    vp_tree!(bc, probs[5], VPMBType::Intra, VPMBType::InterFourMV),
                    vp_tree!(
                        bc,
                        probs[6],
                        vp_tree!(bc, probs[7], VPMBType::GoldenNoMV, VPMBType::GoldenMV),
                        vp_tree!(bc, probs[8], VPMBType::GoldenNearest, VPMBType::GoldenNear)
                    )
                )
            );
        }
        self.last_mbt
    }

    fn decode_mb(
        &mut self,
        frm: &mut VPFrameBuf,
        bc: &mut BoolCoder<'_>,
        cr: &mut CoeffReader<'_>,
        hdr: &VP56Header,
        alpha: bool,
    ) -> Vp6Result<()> {
        const FOURMV_SUB_TYPE: [VPMBType; 4] = [
            VPMBType::InterNoMV,
            VPMBType::InterMV,
            VPMBType::InterNearest,
            VPMBType::InterNear,
        ];

        let mb_x = self.fstate.mb_x;
        let mb_y = self.fstate.mb_y;
        self.coeffs = [[0; 64]; 6];
        let mb_pos = mb_x + mb_y * self.mb_w;
        let mut four_mv = [ZERO_MV; 4];
        let mut four_mbt = [VPMBType::Intra; 4];

        if hdr.interlaced {
            let iprob = self.ilace_prob;
            let prob = if mb_x == 0 {
                iprob
            } else if !self.ilace_mb {
                iprob + (((256 - u16::from(iprob)) >> 1) as u8)
            } else {
                iprob - (iprob >> 1)
            };
            self.ilace_mb = bc.read_prob(prob);
        }

        let (num_mv, nearest_mv, near_mv, pred_mv) = if hdr.is_intra {
            (0, ZERO_MV, ZERO_MV, ZERO_MV)
        } else {
            self.find_mv_pred(VP_REF_INTER)
        };
        let mb_type = if hdr.is_intra {
            VPMBType::Intra
        } else {
            self.decode_mb_type(bc, (num_mv + 1) % 3)
        };
        self.mb_info[mb_pos].mb_type = mb_type;

        if mb_type.get_ref_id() != VP_REF_GOLDEN {
            match mb_type {
                VPMBType::Intra | VPMBType::InterNoMV => self.mb_info[mb_pos].mv = ZERO_MV,
                VPMBType::InterMV => {
                    let diff_mv = self.decode_mv(bc);
                    self.mb_info[mb_pos].mv = pred_mv + diff_mv;
                }
                VPMBType::InterNearest => self.mb_info[mb_pos].mv = nearest_mv,
                VPMBType::InterNear => self.mb_info[mb_pos].mv = near_mv,
                VPMBType::InterFourMV => {
                    for slot in &mut four_mbt {
                        *slot = FOURMV_SUB_TYPE[bc.read_bits(2) as usize];
                    }
                    for i in 0..4 {
                        four_mv[i] = match four_mbt[i] {
                            VPMBType::InterNoMV => ZERO_MV,
                            VPMBType::InterMV => pred_mv + self.decode_mv(bc),
                            VPMBType::InterNearest => nearest_mv,
                            VPMBType::InterNear => near_mv,
                            _ => ZERO_MV,
                        };
                    }
                    self.mb_info[mb_pos].mv = four_mv[3];
                }
                _ => {}
            }
        } else {
            let (_n, g_nearest, g_near, g_pred) = self.find_mv_pred(VP_REF_GOLDEN);
            self.mb_info[mb_pos].mv = match mb_type {
                VPMBType::GoldenNoMV => ZERO_MV,
                VPMBType::GoldenMV => g_pred + self.decode_mv(bc),
                VPMBType::GoldenNearest => g_nearest,
                VPMBType::GoldenNear => g_near,
                _ => ZERO_MV,
            };
        }

        if !mb_type.is_intra() && mb_type != VPMBType::InterFourMV {
            self.do_mc(frm, mb_type, self.mb_info[mb_pos].mv, alpha)?;
        } else if mb_type == VPMBType::InterFourMV {
            self.do_fourmv(frm, &four_mv, alpha)?;
        }

        for blk_no in 0..4 {
            self.fstate.plane = if !alpha { 0 } else { 3 };
            self.fstate.ctx_idx = blk_no >> 1;
            self.fstate.top_ctx = self.top_ctx[self.fstate.plane][mb_x * 2 + (blk_no & 1)];
            match cr {
                CoeffReader::None => self.parser.decode_block(
                    bc,
                    &mut self.coeffs[blk_no],
                    &self.models.coeff_models[0],
                    &self.models.vp6models,
                    &mut self.fstate,
                )?,
                CoeffReader::Bool(bcc) => self.parser.decode_block(
                    bcc,
                    &mut self.coeffs[blk_no],
                    &self.models.coeff_models[0],
                    &self.models.vp6models,
                    &mut self.fstate,
                )?,
                CoeffReader::Huff(brc) => self.parser.decode_block_huff(
                    brc,
                    &mut self.coeffs[blk_no],
                    &self.models.vp6models,
                    &self.models.vp6huff,
                    &mut self.fstate,
                )?,
            }
            self.top_ctx[self.fstate.plane][mb_x * 2 + (blk_no & 1)] = self.fstate.top_ctx;
            self.predict_dc(mb_type, blk_no);

            let bx = mb_x * 2 + (blk_no & 1);
            let by = mb_y * 2 + (blk_no >> 1);
            let has_ac = self.fstate.last_idx[self.fstate.ctx_idx] > 0;
            if mb_type.is_intra() {
                if !self.ilace_mb {
                    if has_ac {
                        vp_put_block(&mut self.coeffs[blk_no], bx, by, self.fstate.plane, frm);
                    } else {
                        vp_put_block_dc(&mut self.coeffs[blk_no], bx, by, self.fstate.plane, frm);
                    }
                } else {
                    vp_put_block_ilace(&mut self.coeffs[blk_no], bx, by, self.fstate.plane, frm);
                }
            } else if !self.ilace_mb {
                if has_ac {
                    vp_add_block(&mut self.coeffs[blk_no], bx, by, self.fstate.plane, frm);
                } else {
                    vp_add_block_dc(&mut self.coeffs[blk_no], bx, by, self.fstate.plane, frm);
                }
            } else {
                vp_add_block_ilace(&mut self.coeffs[blk_no], bx, by, self.fstate.plane, frm);
            }
        }

        for blk_no in 4..6 {
            self.fstate.plane = blk_no - 3;
            self.fstate.ctx_idx = blk_no - 2;
            self.fstate.top_ctx = self.top_ctx[self.fstate.plane][mb_x];
            match cr {
                CoeffReader::None => self.parser.decode_block(
                    bc,
                    &mut self.coeffs[blk_no],
                    &self.models.coeff_models[1],
                    &self.models.vp6models,
                    &mut self.fstate,
                )?,
                CoeffReader::Bool(bcc) => self.parser.decode_block(
                    bcc,
                    &mut self.coeffs[blk_no],
                    &self.models.coeff_models[1],
                    &self.models.vp6models,
                    &mut self.fstate,
                )?,
                CoeffReader::Huff(brc) => self.parser.decode_block_huff(
                    brc,
                    &mut self.coeffs[blk_no],
                    &self.models.vp6models,
                    &self.models.vp6huff,
                    &mut self.fstate,
                )?,
            }
            self.top_ctx[self.fstate.plane][mb_x] = self.fstate.top_ctx;
            self.predict_dc(mb_type, blk_no);
            if !alpha {
                let has_ac = self.fstate.last_idx[self.fstate.ctx_idx] > 0;
                if mb_type.is_intra() {
                    if has_ac {
                        vp_put_block(&mut self.coeffs[blk_no], mb_x, mb_y, self.fstate.plane, frm);
                    } else {
                        vp_put_block_dc(
                            &mut self.coeffs[blk_no],
                            mb_x,
                            mb_y,
                            self.fstate.plane,
                            frm,
                        );
                    }
                } else if has_ac {
                    vp_add_block(&mut self.coeffs[blk_no], mb_x, mb_y, self.fstate.plane, frm);
                } else {
                    vp_add_block_dc(&mut self.coeffs[blk_no], mb_x, mb_y, self.fstate.plane, frm);
                }
            }
        }
        Ok(())
    }

    fn do_mc(&self, frm: &mut VPFrameBuf, mb_type: VPMBType, mv: MV, alpha: bool) -> Vp6Result<()> {
        let src = if mb_type.get_ref_id() == VP_REF_INTER {
            self.shuf.get_last()
        } else {
            self.shuf.get_golden().or_else(|| self.shuf.get_last())
        }
        .ok_or(Vp6Error::MissingReference)?;
        validate!(src.width == frm.width && src.height == frm.height);

        let x = self.fstate.mb_x * 16;
        let y = self.fstate.mb_y * 16;
        let plane = if !alpha { 0 } else { 3 };
        self.parser
            .mc_block(frm, &src, plane, x, y, mv, self.loop_thr);
        self.parser
            .mc_block(frm, &src, plane, x + 8, y, mv, self.loop_thr);
        self.parser
            .mc_block(frm, &src, plane, x, y + 8, mv, self.loop_thr);
        self.parser
            .mc_block(frm, &src, plane, x + 8, y + 8, mv, self.loop_thr);
        if !alpha {
            let cx = self.fstate.mb_x * 8;
            let cy = self.fstate.mb_y * 8;
            self.parser
                .mc_block(frm, &src, 1, cx, cy, mv, self.loop_thr);
            self.parser
                .mc_block(frm, &src, 2, cx, cy, mv, self.loop_thr);
        }
        Ok(())
    }

    fn do_fourmv(&self, frm: &mut VPFrameBuf, mvs: &[MV; 4], alpha: bool) -> Vp6Result<()> {
        let src = self.shuf.get_last().ok_or(Vp6Error::MissingReference)?;
        validate!(src.width == frm.width && src.height == frm.height);

        let x = self.fstate.mb_x * 16;
        let y = self.fstate.mb_y * 16;
        let plane = if !alpha { 0 } else { 3 };
        for (blk_no, &mv) in mvs.iter().enumerate() {
            self.parser.mc_block(
                frm,
                &src,
                plane,
                x + (blk_no & 1) * 8,
                y + (blk_no & 2) * 4,
                mv,
                self.loop_thr,
            );
        }
        if !alpha {
            let cx = self.fstate.mb_x * 8;
            let cy = self.fstate.mb_y * 8;
            let sum_x = i32::from(mvs[0].x)
                + i32::from(mvs[1].x)
                + i32::from(mvs[2].x)
                + i32::from(mvs[3].x);
            let sum_y = i32::from(mvs[0].y)
                + i32::from(mvs[1].y)
                + i32::from(mvs[2].y)
                + i32::from(mvs[3].y);
            let xbias = if sum_x >= 0 { 2 } else { 1 };
            let ybias = if sum_y >= 0 { 2 } else { 1 };
            let mv = MV {
                x: ((sum_x + xbias) >> 2) as i16,
                y: ((sum_y + ybias) >> 2) as i16,
            };
            self.parser
                .mc_block(frm, &src, 1, cx, cy, mv, self.loop_thr);
            self.parser
                .mc_block(frm, &src, 2, cx, cy, mv, self.loop_thr);
        }
        Ok(())
    }

    fn predict_dc(&mut self, mb_type: VPMBType, blk_no: usize) {
        let is_luma = blk_no < 4;
        let (plane, dcs) = match blk_no {
            4 => (1, &mut self.dc_pred.dc_u),
            5 => (2, &mut self.dc_pred.dc_v),
            _ => (0, &mut self.dc_pred.dc_y),
        };
        let (dc_ref, dc_idx) = if is_luma {
            (&mut self.dc_pred.ref_y, self.dc_pred.y_idx + (blk_no & 1))
        } else {
            (&mut self.dc_pred.ref_c, self.dc_pred.c_idx)
        };
        let ref_id = mb_type.get_ref_id();
        let mut dc_pred = 0i32;
        let mut count = 0u8;
        let has_left_blk = is_luma && (blk_no & 1) == 1;
        if has_left_blk || self.dc_pred.ref_left == ref_id {
            dc_pred += i32::from(match blk_no {
                0 | 1 => self.dc_pred.ldc_y[0],
                2 | 3 => self.dc_pred.ldc_y[1],
                4 => self.dc_pred.ldc_u,
                _ => self.dc_pred.ldc_v,
            });
            count += 1;
        }
        if dc_ref[dc_idx] == ref_id {
            dc_pred += i32::from(dcs[dc_idx]);
            count += 1;
        }
        if count == 0 {
            dc_pred = i32::from(self.last_dc[usize::from(ref_id)][plane]);
        } else if count == 2 {
            dc_pred /= 2;
        }
        self.coeffs[blk_no][0] = self.coeffs[blk_no][0].wrapping_add(dc_pred as i16);

        let dc = self.coeffs[blk_no][0];
        if blk_no != 4 {
            dc_ref[dc_idx] = ref_id;
        }
        match blk_no {
            0 | 1 => self.dc_pred.ldc_y[0] = dc,
            2 | 3 => self.dc_pred.ldc_y[1] = dc,
            4 => self.dc_pred.ldc_u = dc,
            _ => {
                self.dc_pred.ldc_v = dc;
                self.dc_pred.ref_left = ref_id;
            }
        }
        dcs[dc_idx] = dc;
        self.last_dc[usize::from(ref_id)][plane] = dc;
        self.coeffs[blk_no][0] = self.coeffs[blk_no][0].wrapping_mul(self.fstate.dc_quant);
    }
}
