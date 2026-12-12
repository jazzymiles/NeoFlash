//! Unit tests for `swf_loader` timeline OOM budgets, JS literal escaping, sandbox-hardened codegen, and actionable warnings.

use super::vm::js_string_literal;
use super::{MAX_SWF_KEYFRAMES, decode_swf_bundle};
use std::time::Instant;

fn make_tag(code: u16, payload: &[u8]) -> Vec<u8> {
    let mut out = Vec::with_capacity(6 + payload.len());
    if payload.len() < 0x3F {
        let hdr = (code << 6) | (payload.len() as u16);
        out.extend_from_slice(&hdr.to_le_bytes());
    } else {
        let hdr = (code << 6) | 0x3F;
        out.extend_from_slice(&hdr.to_le_bytes());
        out.extend_from_slice(&(payload.len() as u32).to_le_bytes());
    }
    out.extend_from_slice(payload);
    out
}

fn wrap_fws(version: u8, frame_count: u16, tags: &[Vec<u8>]) -> Vec<u8> {
    // RECT(0, 2000, 0, 2000) with nbits = 13:
    // 5 + 4*13 = 57 bits -> 8 bytes; simpler: nbits = 0 -> 1 byte `0x00` (clamped to 1x1 px in decoder)
    let mut body = vec![0x00];
    body.extend_from_slice(&24u16.wrapping_shl(8).to_le_bytes());
    body.extend_from_slice(&frame_count.to_le_bytes());
    for t in tags {
        body.extend_from_slice(t);
    }
    body.extend_from_slice(&[0x00, 0x00]); // End tag
    let total_len = (8 + body.len()) as u32;
    let mut swf = Vec::with_capacity(total_len as usize);
    swf.extend_from_slice(b"FWS");
    swf.push(version);
    swf.extend_from_slice(&total_len.to_le_bytes());
    swf.extend_from_slice(&body);
    swf
}

fn minimal_define_shape_tag(char_id: u16) -> Vec<u8> {
    let mut p = Vec::new();
    p.extend_from_slice(&char_id.to_le_bytes());
    p.push(0x00); // empty RECT (nbits = 0)
    p.push(0x00); // 0 fill styles
    p.push(0x00); // 0 line styles
    p.push(0x00); // numFillBits = 0, numLineBits = 0
    p.push(0x00); // EndShapeRecord
    make_tag(2, &p)
}

fn minimal_place_object2_tag(depth: u16, char_id: u16) -> Vec<u8> {
    let mut p = Vec::with_capacity(6);
    p.push(0x02); // HasCharacter only (no matrix)
    p.extend_from_slice(&depth.to_le_bytes());
    p.extend_from_slice(&char_id.to_le_bytes());
    make_tag(26, &p)
}

fn push_string(actions: &mut Vec<u8>, value: &str) {
    actions.extend_from_slice(&[0x96, (value.len() + 2) as u8, 0, 0]);
    actions.extend_from_slice(value.as_bytes());
    actions.push(0);
}

#[test]
fn avm1_load_movie_preserves_object_targets_tell_target_and_method_bits() {
    fn call(actions: &mut Vec<u8>, name: &str, count: u8) {
        actions.extend([0x96, 5, 0, 7, count, 0, 0, 0]);
        push_string(actions, name);
        actions.extend([0x3D, 0x17]); // CallFunction, Pop
    }

    let mut actions = Vec::new();
    push_string(&mut actions, "panel");
    actions.extend([0x1C, 0x20]); // tellTarget(panel)
    push_string(&mut actions, "first.swf");
    push_string(&mut actions, "slot");
    actions.extend([0x1C, 0x9A, 1, 0, 0x41]); // GetURL2, GET, object target
    push_string(&mut actions, "POST");
    push_string(&mut actions, "slot");
    actions.push(0x1C);
    push_string(&mut actions, "second.swf");
    call(&mut actions, "loadMovie", 3);
    push_string(&mut actions, "slot");
    actions.push(0x1C);
    call(&mut actions, "unloadMovie", 1);
    actions.extend([0x8B, 1, 0, 0]); // SetTarget("") resets tellTarget
    actions.extend([0x96, 5, 0, 7, 0, 0, 0, 0]);
    push_string(&mut actions, "third.swf");
    call(&mut actions, "loadMovieNum", 2);
    actions.extend([0x96, 5, 0, 7, 0, 0, 0, 0]);
    call(&mut actions, "unloadMovieNum", 1);
    actions.push(0);

    let swf = wrap_fws(8, 1, &[make_tag(12, &actions), make_tag(1, &[])]);
    let bundle = decode_swf_bundle(&swf).unwrap();
    let code = &bundle.scripts[0].code;
    let harness = format!(
        r#"
"use strict";
const __nfSwfEnv = null, __nfSwfGet = (o,k) => o?.[k];
const slot = {{}}, panel = {{slot, loadMovie() {{ throw Error("wrong receiver"); }} }};
const root = {{panel}};
const __nfSwfGetURL = (owner,url,target,flags) =>
  console.log([owner === panel ? 'panel' : owner === root ? 'root' : '?',
               url,target === slot ? 'object' : target,flags].join(':'));
(function() {{ {code} }}).call(root);
"#
    );
    assert_eq!(
        run_swf_test_js(&harness).lines().collect::<Vec<_>>(),
        [
            "panel:first.swf:object:65",
            "panel:second.swf:object:66",
            "panel::object:64",
            "root:third.swf:_level0:64",
            "root::_level0:64",
        ]
    );
}

#[test]
fn avm1_missing_child_cannot_redirect_a_label_jump_to_the_caller() {
    let mut sprite = vec![7, 0, 2, 0]; // DefineSprite 7, two frames.
    sprite.extend(make_tag(1, &[]));
    sprite.extend(make_tag(43, b"open\0"));
    sprite.extend(make_tag(1, &[]));
    sprite.extend(make_tag(0, &[]));
    let mut actions = Vec::new();
    for (name, label) in [("panel", "open"), ("missing", "out"), ("empty", "out")] {
        push_string(&mut actions, label);
        actions.extend_from_slice(&[0x96, 5, 0, 7, 1, 0, 0, 0]); // One argument.
        push_string(&mut actions, "this");
        actions.push(0x1C); // GetVariable
        push_string(&mut actions, name);
        actions.push(0x4E); // GetMember
        push_string(&mut actions, "gotoAndPlay");
        actions.extend_from_slice(&[0x52, 0x26]); // CallMethod, Trace the return value.
    }
    actions.push(0);
    let swf = wrap_fws(
        8,
        1,
        &[
            make_tag(39, &sprite),
            make_tag(26, b"\x22\x01\x00\x07\x00panel\0"),
            make_tag(12, &actions),
            make_tag(1, &[]),
        ],
    );
    let bundle = decode_swf_bundle(&swf).unwrap();
    let player = neoflash_core::Player::new(&bundle.project);
    let path = player.child_path(&bundle.project, &[], "panel").unwrap();
    assert_eq!(
        player.resolve_frame_as2(&bundle.project, &path, "open"),
        Some(1)
    );
    let unit = bundle
        .scripts
        .iter()
        .find(|u| u.location == "root:frame-1")
        .unwrap();
    let harness = format!(
        r#"
"use strict";
const __nfSwfEnv = null;
const __nfSwfGet = (o,k) => o?.[k];
const __nfSwfCall = (o,k,args) => o?.[k]?.(...args);
const trace = v => console.log(String(v));
const caller = {{
  gotoAndPlay(label) {{ return "caller:" + label; }},
  panel: {{ gotoAndPlay(label) {{ return "panel:" + label; }} }},
  empty: null,
}};
(function() {{ {} }}).call(caller);
"#,
        unit.code
    );
    assert_eq!(
        run_swf_test_js(&harness).lines().collect::<Vec<_>>(),
        ["panel:open", "undefined", "undefined"]
    );
}

#[test]
fn swf_loader_bounds_keyframes_without_oom_on_thousands_of_placements_and_4096_frames() {
    let mut tags = Vec::with_capacity(8_010);
    tags.push(minimal_define_shape_tag(1));
    for depth in 1..=8_000u16 {
        tags.push(minimal_place_object2_tag(depth, 1));
    }
    tags.push(make_tag(1, &[])); // 1 ShowFrame, header declares 4096 frames!
    // Add 4095 empty ShowFrame tags as well to verify unchanged frames never clone BTreeMap
    for _ in 1..4096 {
        tags.push(make_tag(1, &[]));
    }

    let swf = wrap_fws(8, 4096, &tags);
    let started = Instant::now();
    let bundle = decode_swf_bundle(&swf).expect("decode 8000-depth x 4096-frame SWF cleanly");
    let elapsed = started.elapsed();

    assert!(
        elapsed.as_secs_f64() < 2.0,
        "expected fast O(changes) timeline decode, took {elapsed:?}"
    );
    assert_eq!(bundle.swf_info.frame_count, 4096);
    let root_sym = bundle
        .project
        .symbols
        .iter()
        .find(|s| s.id == bundle.project.root)
        .expect("root symbol");
    assert_eq!(root_sym.timeline.frame_count, 4096);
    assert_eq!(root_sym.timeline.layers.len(), 8_000);
    let total_kfs: usize = bundle
        .project
        .symbols
        .iter()
        .flat_map(|s| &s.timeline.layers)
        .map(|l| l.keyframes.len())
        .sum();
    assert!(
        total_kfs <= MAX_SWF_KEYFRAMES + 16,
        "expected bounded keyframes <= {MAX_SWF_KEYFRAMES}, got {total_kfs}"
    );
    // Each unchanged depth must hold a single keyframe at frame 0 across all 4096 frames
    assert!(
        root_sym
            .timeline
            .layers
            .iter()
            .all(|l| l.keyframes.len() == 1 && l.keyframes[0].frame == 0)
    );
}

#[test]
fn js_string_literal_escapes_nul_digits_and_line_separators_for_strict_mode() {
    let s1 = js_string_literal("\x001");
    assert_eq!(s1, "\"\\u00001\"");
    assert!(!s1.contains("\\0"));

    let s8 = js_string_literal("\x008");
    assert_eq!(s8, "\"\\u00008\"");

    let sep = js_string_literal("a\u{2028}b\u{2029}c");
    assert_eq!(sep, "\"a\\u2028b\\u2029c\"");
}

#[test]
fn swf_loader_emits_deduplicated_warnings_and_never_emits_unguarded_js_member_access() {
    // DoAction with GetMember (0x4E), GetURL (0x83), and duplicate unsupported 0x7F opcodes
    let mut do_action = Vec::new();
    // Push "obj", "prop" -> GetMember
    do_action.extend_from_slice(&[0x96, 10, 0, 0, b'o', b'b', b'j', 0, 0, b'p', b'r', b'o', 0]);
    do_action.push(0x4E);
    // GetURL("https://example.com", "_blank") -> 0x83 (now supported via __nfSwfGetURL!)
    do_action.extend_from_slice(&[0x83, 4, 0, b'a', 0, b'b', 0]);
    // Duplicate unsupported opcode 0x7F to verify warning deduplication
    do_action.push(0x7F);
    do_action.push(0x7F);
    do_action.push(0x00);

    // PlaceObject3 with unsupported blendMode = 99
    let place3 = make_tag(70, &[0x02, 0x02, 1, 0, 1, 0, 99]);
    let sym_class = make_tag(76, &[1, 0, 1, 0, b'C', b'h', b'i', b'l', b'd', 0]);

    let swf = wrap_fws(
        9,
        1,
        &[
            minimal_define_shape_tag(1),
            place3,
            make_tag(12, &do_action),
            sym_class,
            make_tag(1, &[]),
        ],
    );
    let bundle = decode_swf_bundle(&swf).expect("decode SWF with unsupported opcodes/features");
    assert!(
        !bundle.warnings.iter().any(|w| w.contains("GetURL")),
        "GetURL (0x83) is supported and must not warn: {:?}",
        bundle.warnings
    );
    assert!(
        bundle
            .warnings
            .iter()
            .any(|w| w.contains("bytecode offset") && w.contains("root frame 1 DoAction"))
    );
    assert_eq!(
        bundle
            .warnings
            .iter()
            .filter(|w| w.contains("0x7F"))
            .count(),
        1,
        "unsupported opcode warnings must be deduplicated: {:?}",
        bundle.warnings
    );
    assert!(
        bundle
            .warnings
            .iter()
            .any(|w| w.contains("PlaceObject3 blendMode 99")),
        "expected invalid blendMode warning, got {:?}",
        bundle.warnings
    );
    assert!(
        bundle
            .warnings
            .iter()
            .any(|w| w.contains("SymbolClass binding 'Child'")),
        "unbound SymbolClass on shape must warn, got {:?}",
        bundle.warnings
    );

    for unit in &bundle.scripts {
        assert!(!unit.code.contains("__o[__m]"));
        assert!(!unit.code.contains(".apply("));
        assert!(!unit.code.contains("function(){}"));
        assert!(unit.code.contains("__nfSwfGet"));
        assert!(unit.code.contains("__nfSwfGetURL"));
    }
}

fn push_u30(out: &mut Vec<u8>, mut val: u32) {
    loop {
        let mut b = (val & 0x7F) as u8;
        val >>= 7;
        if val != 0 {
            b |= 0x80;
        }
        out.push(b);
        if val == 0 {
            break;
        }
    }
}

#[test]
fn swf_loader_clamps_avm1_and_avm2_inner_opcode_arity_and_uses_null_proto_locals() {
    // 1. AVM1 DoAction with InitArray (0x42), InitObject (0x43), CallFunction (0x3D), CallMethod (0x52)
    let mut avm1 = Vec::new();
    avm1.extend_from_slice(&[0x96, 5, 0, 7, 0xFF, 0xFF, 0xFF, 0x7F]); // Push i32::MAX
    avm1.push(0x42); // InitArray
    avm1.push(0x43); // InitObject
    avm1.push(0x3D); // CallFunction
    avm1.push(0x52); // CallMethod
    avm1.push(0x00);

    // 2. AVM2 DoABC2 with 0x56 newarray(0x3FFF_FFFF), 0x55 newobject(0x3FFF_FFFF),
    //    0x41 call(0x3FFF_FFFF), 0x4F callpropvoid(1, 0x3FFF_FFFF), 0x63 setlocal(0x3FFF_FFFF)
    let mut abc = vec![16, 0, 46, 0];
    push_u30(&mut abc, 1); // ints
    push_u30(&mut abc, 1); // uints
    push_u30(&mut abc, 1); // doubles
    push_u30(&mut abc, 4); // strings: [0], "", "Doc", "Object"
    abc.push(0); // str 1: ""
    abc.extend_from_slice(&[3, b'D', b'o', b'c']); // str 2
    abc.extend_from_slice(&[6, b'O', b'b', b'j', b'e', b'c', b't']); // str 3
    push_u30(&mut abc, 2);
    abc.extend_from_slice(&[0x16, 1]); // ns 1
    push_u30(&mut abc, 1); // ns_sets
    push_u30(&mut abc, 3);
    abc.extend_from_slice(&[0x07, 1, 2, 0x07, 1, 3]); // mn 1=Doc, 2=Object
    push_u30(&mut abc, 3);
    for _ in 0..3 {
        abc.extend_from_slice(&[0, 0, 0, 0]);
    }
    push_u30(&mut abc, 0); // metadata
    push_u30(&mut abc, 1); // 1 class
    abc.extend_from_slice(&[1, 2, 0, 0, 1, 0, 0, 0]); // instance + class
    push_u30(&mut abc, 1);
    abc.extend_from_slice(&[2, 0]); // script

    let mut code = Vec::new();
    code.push(0x56);
    push_u30(&mut code, 0x3FFF_FFFF); // newarray(1B)
    code.push(0x55);
    push_u30(&mut code, 0x3FFF_FFFF); // newobject(1B)
    code.push(0x41);
    push_u30(&mut code, 0x3FFF_FFFF); // call(1B)
    code.push(0x4F);
    push_u30(&mut code, 1);
    push_u30(&mut code, 0x3FFF_FFFF); // callpropvoid(1, 1B)
    code.push(0x49);
    push_u30(&mut code, 0x3FFF_FFFF); // constructsuper(1B)
    code.push(0x63);
    push_u30(&mut code, 0x3FFF_FFFF); // setlocal(1B)
    code.push(0x47); // returnvoid

    push_u30(&mut abc, 1); // 1 body (method 1 = iinit)
    push_u30(&mut abc, 1);
    abc.extend_from_slice(&[8, 4, 0, 4]);
    push_u30(&mut abc, code.len() as u32);
    abc.extend_from_slice(&code);
    abc.extend_from_slice(&[0, 0]);

    let mut do_abc2 = vec![1, 0, 0, 0, b't', 0];
    do_abc2.extend_from_slice(&abc);
    let sym_doc = make_tag(76, &[1, 0, 0, 0, b'D', b'o', b'c', 0]);

    let swf_avm1 = wrap_fws(8, 1, &[make_tag(12, &avm1), make_tag(1, &[])]);
    let b1 = decode_swf_bundle(&swf_avm1).expect("decode AVM1 arity clamp SWF");
    let c1 = &b1.scripts[0].code;
    assert_eq!(c1.matches("Math.min(4096,").count(), 4, "{c1}");

    let swf_avm2 = wrap_fws(
        13,
        1,
        &[
            make_tag(69, &[0x08, 0, 0, 0]),
            make_tag(82, &do_abc2),
            sym_doc,
            make_tag(1, &[]),
        ],
    );
    let b2 = decode_swf_bundle(&swf_avm2).expect("decode AVM2 arity clamp SWF");
    let c2 = &b2.scripts[0].code;
    assert!(
        !c2.contains("1073741823") || c2.contains("__loc[1073741823]"),
        "{c2}"
    );
    assert!(!c2.contains("new Array(1073741823)"), "{c2}");
    assert!(c2.contains("new Array(4096)"), "{c2}");
    assert!(
        c2.contains("__loc = Object.create(null); __loc[0] = this;"),
        "{c2}"
    );
}

#[test]
fn swf_loader_decodes_avm1_define_function2_preload_flags_with_try_and_geturl() {
    let push_str = |s: &str| -> Vec<u8> {
        let len = (1 + s.len() + 1) as u16;
        let mut out = vec![0x96];
        out.extend_from_slice(&len.to_le_bytes());
        out.push(0);
        out.extend_from_slice(s.as_bytes());
        out.push(0);
        out
    };

    let mut actions = Vec::new();
    // 1. Named ActionDefineFunction (0x9B): function legacyAdd(a, b) { return a + b; }
    let mut fn1_body = Vec::new();
    fn1_body.extend_from_slice(&push_str("a"));
    fn1_body.push(0x1C); // GetVariable("a")
    fn1_body.extend_from_slice(&push_str("b"));
    fn1_body.push(0x1C); // GetVariable("b")
    fn1_body.push(0x47); // ActionAdd2
    fn1_body.push(0x3E); // ActionReturn
    let mut fn1_hdr = Vec::new();
    fn1_hdr.extend_from_slice(b"legacyAdd\0");
    fn1_hdr.extend_from_slice(&2u16.to_le_bytes());
    fn1_hdr.extend_from_slice(b"a\0b\0");
    fn1_hdr.extend_from_slice(&(fn1_body.len() as u16).to_le_bytes());
    actions.push(0x9B);
    actions.extend_from_slice(&(fn1_hdr.len() as u16).to_le_bytes());
    actions.extend_from_slice(&fn1_hdr);
    actions.extend_from_slice(&fn1_body);

    // 2. Anonymous ActionDefineFunction2 (0x8E) with preload_this(0x01) | preload_arguments(0x04)
    //    | preload_super(0x10) | preload_root(0x40) | preload_parent(0x80) | preload_global(0x100) = 0x01D5
    let fn2_body = vec![0x96, 2, 0, 4, 7, 0x3E]; // Push reg[7], Return
    let mut fn2_hdr = Vec::new();
    fn2_hdr.push(0); // anonymous ""
    fn2_hdr.extend_from_slice(&1u16.to_le_bytes()); // 1 param
    fn2_hdr.push(10); // register_count = 10
    fn2_hdr.extend_from_slice(&0x01D5u16.to_le_bytes()); // all 6 preload flags
    fn2_hdr.push(7); // param in reg 7
    fn2_hdr.extend_from_slice(b"x\0");
    fn2_hdr.extend_from_slice(&(fn2_body.len() as u16).to_le_bytes());
    actions.push(0x8E);
    actions.extend_from_slice(&(fn2_hdr.len() as u16).to_le_bytes());
    actions.extend_from_slice(&fn2_hdr);
    actions.extend_from_slice(&fn2_body);
    actions.push(0x17); // Pop

    // 3. ActionWith (0x94) + ActionTry (0x8F catch in register 2 + finally) + ActionGetURL2 (0x9A)
    actions.extend_from_slice(&[0x96, 5, 0, 7, 0, 0, 0, 0, 0x43]); // {}
    let mut with_inner = push_str("k");
    with_inner.extend_from_slice(&[0x1C, 0x17]);
    actions.push(0x94);
    actions.extend_from_slice(&2u16.to_le_bytes());
    actions.extend_from_slice(&(with_inner.len() as u16).to_le_bytes());
    actions.extend_from_slice(&with_inner);

    let mut try_b = push_str("e!");
    try_b.push(0x2A); // Throw "e!"
    let catch_b = vec![0x96, 2, 0, 4, 2, 0x17]; // Push reg[2], Pop
    let mut fin_b = push_str("f");
    fin_b.push(0x17);
    let mut try_hdr = vec![0x07]; // has_catch | has_finally | catch_in_register
    try_hdr.extend_from_slice(&(try_b.len() as u16).to_le_bytes());
    try_hdr.extend_from_slice(&(catch_b.len() as u16).to_le_bytes());
    try_hdr.extend_from_slice(&(fin_b.len() as u16).to_le_bytes());
    try_hdr.push(2); // catch register 2
    actions.push(0x8F);
    actions.extend_from_slice(&(try_hdr.len() as u16).to_le_bytes());
    actions.extend_from_slice(&try_hdr);
    actions.extend_from_slice(&try_b);
    actions.extend_from_slice(&catch_b);
    actions.extend_from_slice(&fin_b);

    // Push "FSCommand:ping", "ok" -> GetURL2(0)
    actions.extend_from_slice(&push_str("FSCommand:ping"));
    actions.extend_from_slice(&push_str("ok"));
    actions.extend_from_slice(&[0x9A, 1, 0, 0]);
    actions.push(0x00);

    let swf = wrap_fws(8, 1, &[make_tag(12, &actions), make_tag(1, &[])]);
    let bundle = decode_swf_bundle(&swf).expect("decode AVM1 functions/with/try/geturl");
    assert!(
        bundle.warnings.is_empty(),
        "unexpected warnings: {:?}",
        bundle.warnings
    );
    let code = &bundle.scripts[0].code;
    assert!(code.contains("__nfSwfFn(function(...__callArgs)"), "{code}");
    assert!(code.contains("__regs[1] = __curThis;"), "{code}");
    assert!(code.contains("__regs[2] = __argsObj;"), "{code}");
    assert!(code.contains("__regs[3] = __superCtor;"), "{code}");
    assert!(
        code.contains("__regs[4] = __avm1Root(__curThis);"),
        "{code}"
    );
    assert!(code.contains("__regs[5] = "), "{code}");
    assert!(code.contains("__regs[6] = __global;"), "{code}");
    assert!(code.contains("__regs[7] = __callArgs[0];"), "{code}");
    assert!(code.contains("__withStack.length < 16"), "{code}");
    assert!(code.contains("catchReg: 2"), "{code}");
    assert!(code.contains("__nfSwfGetURL("), "{code}");
    assert!(!code.contains("Function("), "{code}");
}

#[test]
fn swf_loader_decodes_place_object3_filters_blend_modes_and_cache_as_bitmap() {
    use neoflash_core::{BlendMode, FilterSpec};

    let mut po3 = Vec::new();
    po3.push(0x02); // flags1: HasCharacter
    po3.push(0x07); // flags2: HasFilterList(0x01) | HasBlendMode(0x02) | HasCacheAsBitmap(0x04)
    po3.extend_from_slice(&1u16.to_le_bytes()); // depth 1
    po3.extend_from_slice(&1u16.to_le_bytes()); // char_id 1

    // FilterList: 3 filters (Blur=1, Glow=2, ColorMatrix=6)
    po3.push(3);
    // 1) BlurFilter (id = 1): blur_x = 4.0 (FIXED 16.16), blur_y = 6.0, flags = 2 << 3 (passes = 2)
    po3.push(1);
    po3.extend_from_slice(&(4i32 << 16).to_le_bytes());
    po3.extend_from_slice(&(6i32 << 16).to_le_bytes());
    po3.push(2 << 3);
    // 2) GlowFilter (id = 2): rgba(255, 64, 32, 255), blur_x = 8.0, blur_y = 8.0, strength = 2.0 (FIXED8 8.8 = 512), flags = inner(0x80) | knockout(0x40) | passes=1(0x01)
    po3.push(2);
    po3.extend_from_slice(&[255, 64, 32, 255]);
    po3.extend_from_slice(&(8i32 << 16).to_le_bytes());
    po3.extend_from_slice(&(8i32 << 16).to_le_bytes());
    po3.extend_from_slice(&(2i16 << 8).to_le_bytes());
    po3.push(0x80 | 0x40 | 0x01);
    // 3) ColorMatrixFilter (id = 6): 20 * f32 identity
    po3.push(6);
    let mut ident = [0.0f32; 20];
    ident[0] = 1.0;
    ident[6] = 1.0;
    ident[12] = 1.0;
    ident[18] = 1.0;
    for v in ident {
        po3.extend_from_slice(&v.to_le_bytes());
    }

    // BlendMode = 8 (Add), bitmap_cache = 1
    po3.push(8);
    po3.push(1);

    let swf = wrap_fws(
        10,
        1,
        &[
            minimal_define_shape_tag(1),
            make_tag(70, &po3),
            make_tag(1, &[]),
        ],
    );
    let bundle = decode_swf_bundle(&swf).expect("decode PlaceObject3 filters/blend/cache");
    assert!(
        bundle.warnings.is_empty(),
        "unexpected warnings: {:?}",
        bundle.warnings
    );
    bundle.project.validate().expect("project must validate");
    let root_sym = bundle
        .project
        .symbols
        .iter()
        .find(|s| s.id == bundle.project.root)
        .unwrap();
    let el = &root_sym.timeline.layers[0].keyframes[0].elements[0];
    assert!(el.cache_as_bitmap);
    assert_eq!(el.blend_mode, BlendMode::Add);
    assert_eq!(el.filters.len(), 3);
    assert!(
        matches!(el.filters[0], FilterSpec::Blur { blur_x, blur_y, quality: 2, .. } if (blur_x - 4.0).abs() < 1e-3 && (blur_y - 6.0).abs() < 1e-3)
    );
    assert!(matches!(
        el.filters[1],
        FilterSpec::Glow {
            color: 0xFF4020,
            inner: true,
            knockout: true,
            ..
        }
    ));
    assert!(matches!(el.filters[2], FilterSpec::ColorMatrix { .. }));
}

#[test]
fn swf_loader_binds_non_root_symbol_class_sprites_and_avm2_closures() {
    // DefineSprite(char_id=2, frames=2): frame 1 ShowFrame, frame 2 ShowFrame, End
    let mut sprite_payload = Vec::new();
    sprite_payload.extend_from_slice(&2u16.to_le_bytes());
    sprite_payload.extend_from_slice(&2u16.to_le_bytes());
    sprite_payload.extend_from_slice(&make_tag(1, &[]));
    sprite_payload.extend_from_slice(&make_tag(1, &[]));
    sprite_payload.extend_from_slice(&[0, 0]);
    let define_sprite = make_tag(39, &sprite_payload);

    // DoABC2 with 2 classes: ChildSprite (0) and DocMain (1), where ChildSprite iinit registers addFrameScript(1, newfunction 4)
    let mut abc = vec![16, 0, 46, 0];
    push_u30(&mut abc, 1);
    push_u30(&mut abc, 1);
    push_u30(&mut abc, 1);
    let strs = [
        "",
        "ChildSprite",
        "DocMain",
        "MovieClip",
        "addFrameScript",
        "hit",
    ];
    push_u30(&mut abc, (strs.len() + 1) as u32);
    for s in strs {
        push_u30(&mut abc, s.len() as u32);
        abc.extend_from_slice(s.as_bytes());
    }
    push_u30(&mut abc, 2);
    abc.extend_from_slice(&[0x16, 1]); // ns 1 = ""
    push_u30(&mut abc, 1);
    // mn: 1=ChildSprite, 2=DocMain, 3=MovieClip, 4=addFrameScript, 5=hit
    push_u30(&mut abc, 6);
    for sid in 2..=6u8 {
        abc.extend_from_slice(&[0x07, 1, sid]);
    }
    // methods: 0=Child.cinit, 1=Child.iinit, 2=Doc.cinit, 3=Doc.iinit, 4=Child.frame2Closure, 5=script_init
    push_u30(&mut abc, 6);
    for _ in 0..6 {
        abc.extend_from_slice(&[0, 0, 0, 0]);
    }
    push_u30(&mut abc, 0); // metadata
    push_u30(&mut abc, 2); // 2 classes
    // instance 0: ChildSprite extends MovieClip, iinit=1
    abc.extend_from_slice(&[1, 3, 0, 0, 1, 0]);
    // instance 1: DocMain extends MovieClip, iinit=3
    abc.extend_from_slice(&[2, 3, 0, 0, 3, 0]);
    // class 0 cinit=0, class 1 cinit=2
    abc.extend_from_slice(&[0, 0, 2, 0]);
    // script 0 init=5
    push_u30(&mut abc, 1);
    abc.extend_from_slice(&[5, 0]);

    // Bodies for 1 (Child.iinit), 3 (Doc.iinit), 4 (frame2Closure)
    let child_iinit = vec![
        0xD0, 0x30, // getlocal_0, pushscope
        0xD0, 0x49, 0, // constructsuper 0
        0x5D, 4, 0x24, 1, 0x40, 4, 0x4F, 4, 2, // addFrameScript(1, newfunction 4)
        0x47,
    ];
    let doc_iinit = vec![0xD0, 0x30, 0xD0, 0x49, 0, 0x47];
    let frame2_fn = vec![0xD0, 0x24, 99, 0x61, 5, 0x47]; // this.hit = 99
    push_u30(&mut abc, 3);
    for (mid, code) in [(1u32, child_iinit), (3, doc_iinit), (4, frame2_fn)] {
        push_u30(&mut abc, mid);
        abc.extend_from_slice(&[6, 4, 4, 6]);
        push_u30(&mut abc, code.len() as u32);
        abc.extend_from_slice(&code);
        abc.extend_from_slice(&[0, 0]);
    }
    let mut do_abc2 = vec![1, 0, 0, 0, b'm', 0];
    do_abc2.extend_from_slice(&abc);

    // SymbolClass: cid 0 -> DocMain, cid 2 -> ChildSprite
    let mut sym_cls = Vec::new();
    sym_cls.extend_from_slice(&2u16.to_le_bytes());
    sym_cls.extend_from_slice(&0u16.to_le_bytes());
    sym_cls.extend_from_slice(b"DocMain\0");
    sym_cls.extend_from_slice(&2u16.to_le_bytes());
    sym_cls.extend_from_slice(b"ChildSprite\0");

    let swf = wrap_fws(
        13,
        1,
        &[
            make_tag(69, &[0x08, 0, 0, 0]),
            define_sprite,
            minimal_place_object2_tag(1, 2),
            make_tag(82, &do_abc2),
            make_tag(76, &sym_cls),
            make_tag(1, &[]),
        ],
    );
    let bundle = decode_swf_bundle(&swf).expect("decode SymbolClass child sprite SWF");
    assert!(
        bundle.warnings.is_empty(),
        "non-root SymbolClass sprite must bind without warnings: {:?}",
        bundle.warnings
    );
    let child_sym = bundle
        .project
        .symbols
        .iter()
        .find(|s| s.class_name.as_deref() == Some("ChildSprite"))
        .expect("DefineSprite symbol bound to ChildSprite");
    assert_eq!(child_sym.linkage_id.as_deref(), Some("ChildSprite"));
    assert_eq!(child_sym.timeline.scripts.len(), 1);
    assert_eq!(child_sym.timeline.scripts[0].frame, 1);
    assert!(bundle.scripts.iter().any(|u| u.location == "avm2-abc-init"));
    assert!(bundle.scripts.iter().any(|u| {
        u.location == "avm2-sprite-frame:frame-2" && u.code.contains("\"ChildSprite\"")
    }));
}

#[test]
fn swf_loader_non_root_only_symbol_class_does_not_attach_child_class_to_root() {
    let mut sprite_payload = Vec::new();
    sprite_payload.extend_from_slice(&2u16.to_le_bytes());
    sprite_payload.extend_from_slice(&2u16.to_le_bytes());
    sprite_payload.extend_from_slice(&make_tag(1, &[]));
    sprite_payload.extend_from_slice(&make_tag(1, &[]));
    sprite_payload.extend_from_slice(&[0, 0]);
    let define_sprite = make_tag(39, &sprite_payload);

    let mut abc = vec![16, 0, 46, 0];
    push_u30(&mut abc, 1);
    push_u30(&mut abc, 1);
    push_u30(&mut abc, 1);
    let strs = ["", "ChildOnly", "MovieClip", "addFrameScript", "hit"];
    push_u30(&mut abc, (strs.len() + 1) as u32);
    for s in strs {
        push_u30(&mut abc, s.len() as u32);
        abc.extend_from_slice(s.as_bytes());
    }
    push_u30(&mut abc, 2);
    abc.extend_from_slice(&[0x16, 1]);
    push_u30(&mut abc, 1);
    push_u30(&mut abc, 5);
    for sid in 2..=5u8 {
        abc.extend_from_slice(&[0x07, 1, sid]);
    }
    push_u30(&mut abc, 4);
    for _ in 0..4 {
        abc.extend_from_slice(&[0, 0, 0, 0]);
    }
    push_u30(&mut abc, 0);
    push_u30(&mut abc, 1); // 1 class: ChildOnly (idx 0)
    abc.extend_from_slice(&[1, 2, 0, 0, 1, 0]);
    abc.extend_from_slice(&[0, 0]);
    push_u30(&mut abc, 1);
    abc.extend_from_slice(&[3, 0]);

    let child_iinit = vec![
        0xD0, 0x30, 0xD0, 0x49, 0, 0x5D, 3, 0x24, 1, 0x40, 2, 0x4F, 3, 2, 0x47,
    ];
    let frame2_fn = vec![0xD0, 0x24, 55, 0x61, 4, 0x47];
    let script_init = vec![0xD0, 0x30, 0x47];
    push_u30(&mut abc, 3);
    for (mid, code) in [(1u32, child_iinit), (2, frame2_fn), (3, script_init)] {
        push_u30(&mut abc, mid);
        abc.extend_from_slice(&[6, 4, 4, 6]);
        push_u30(&mut abc, code.len() as u32);
        abc.extend_from_slice(&code);
        abc.extend_from_slice(&[0, 0]);
    }
    let mut do_abc2 = vec![1, 0, 0, 0, b'c', 0];
    do_abc2.extend_from_slice(&abc);

    // SymbolClass maps ONLY cid 2 -> ChildOnly (no cid == 0 Document Class!)
    let mut sym_cls = Vec::new();
    sym_cls.extend_from_slice(&1u16.to_le_bytes());
    sym_cls.extend_from_slice(&2u16.to_le_bytes());
    sym_cls.extend_from_slice(b"ChildOnly\0");

    let swf = wrap_fws(
        13,
        2,
        &[
            make_tag(69, &[0x08, 0, 0, 0]),
            define_sprite,
            minimal_place_object2_tag(1, 2),
            make_tag(82, &do_abc2),
            make_tag(76, &sym_cls),
            make_tag(1, &[]),
            make_tag(1, &[]),
        ],
    );
    let bundle = decode_swf_bundle(&swf).expect("decode non-root-only SymbolClass SWF");
    assert!(bundle.warnings.is_empty(), "{:?}", bundle.warnings);
    let root_sym = bundle
        .project
        .symbols
        .iter()
        .find(|s| s.id == bundle.project.root)
        .unwrap();
    assert!(
        root_sym.timeline.scripts.is_empty(),
        "root timeline must NOT receive ChildOnly doc-ctor or frame scripts when cid 0 is absent: {:?}",
        root_sym.timeline.scripts
    );
    assert!(
        !bundle
            .scripts
            .iter()
            .any(|u| u.location.starts_with("avm2-doc-ctor")
                || u.location.starts_with("avm2-script")),
        "unexpected root AVM2 script unit: {:?}",
        bundle.scripts
    );
}

#[test]
fn loaded_swf_decodes_short_legacy_video_without_a_publisher_proxy() {
    // Same RGB, motion and alpha samples as the native SWF player.
    let spark: &[u8] = [
        0x00, 0x00, 0x84, 0x00, 0x08, 0x08, 0x15, 0x26, 0xe0, 0xe0, 0xe0, 0xe1, 0x50, 0xb0,
    ]
    .as_slice();
    let vp6: &[u8] = [
        61, 64, 0, 16, 1, 2, 1, 2, 0, 0, 3, 176, 0, 0, 0, 0, 253, 229, 224, 217, 224, 172, 62, 88,
        139, 153, 42, 200, 100, 21, 0, 0, 0, 0, 0,
    ]
    .as_slice();
    let delta: &[u8] = [
        189, 0, 16, 0, 0, 0, 11, 76, 87, 115, 28, 128, 0, 0, 0, 0, 0, 0, 0, 4, 160, 0, 0, 0, 0,
    ]
    .as_slice();
    let alpha: &[u8] = [
        61, 64, 0, 16, 1, 2, 1, 2, 0, 0, 3, 176, 0, 0, 0, 0, 253, 191, 16, 7, 106, 64, 164, 90,
        129, 248, 0, 0, 0, 0,
    ]
    .as_slice();
    let rgba = [&[0, 0, vp6.len() as u8], vp6, alpha].concat();
    let load = |codec: u8, width: u16, packets: &[&[u8]]| {
        let mut def = vec![1, 0, packets.len() as u8, 0];
        def.extend_from_slice(&width.to_le_bytes());
        def.extend_from_slice(&[16, 0, 0, codec]);
        let mut tags = vec![make_tag(60, &def), minimal_place_object2_tag(1, 1)];
        for (frame, packet) in packets.iter().enumerate() {
            tags.push(make_tag(61, &[&[1, 0, frame as u8, 0], *packet].concat()));
            tags.push(make_tag(1, &[]));
        }
        let bundle = decode_swf_bundle(&wrap_fws(8, packets.len() as u16, &tags)).unwrap();
        bundle.project.validate_published_bundle().unwrap();
        bundle
    };
    for (codec, width, packets, colors) in [
        (2, 16, vec![spark], vec![[48, 129, 192, 255]]),
        (
            4,
            32,
            vec![vp6, delta],
            vec![[206, 206, 206, 255], [55, 55, 55, 255]],
        ),
        (5, 32, vec![rgba.as_slice()], vec![[206, 206, 206, 79]]),
    ] {
        let bundle = load(codec, width, &packets);
        assert!(bundle.warnings.is_empty(), "{:?}", bundle.warnings);
        let pixels: Vec<_> = bundle
            .project
            .resources
            .iter()
            .filter(|r| r.is_image())
            .map(|r| {
                let img = r.decode_image().unwrap();
                let pos = (4 * img.width as usize + 4) * 4;
                <[u8; 4]>::try_from(&img.rgba[pos..pos + 4]).unwrap()
            })
            .collect();
        assert_eq!(pixels, colors, "codec {codec}");
    }
    for broken in [load(4, 32, &[vp6, &[0]]), load(2, 4096, &[spark; 65])] {
        assert!(!broken.project.resources.iter().any(|r| r.is_image()));
        assert!(
            broken
                .warnings
                .iter()
                .any(|w| w.contains("offline transcoding"))
        );
    }
}

#[test]
fn decodes_raw_swf_audio_video_tags_and_avm2_fastmem_e4x_opcodes_cleanly() {
    use neoflash_core::SoundSync;

    // 1. DefineSound #1: 16-bit LE mono 22050 Hz PCM (format=3, rate=2, 16bit=1, mono=0 -> 0x3A)
    let mut def_snd_pcm = Vec::new();
    def_snd_pcm.extend_from_slice(&1u16.to_le_bytes());
    def_snd_pcm.push(0x3A);
    def_snd_pcm.extend_from_slice(&4u32.to_le_bytes());
    for s in [1000i16, -1000, 2000, -2000] {
        def_snd_pcm.extend_from_slice(&s.to_le_bytes());
    }

    // 2. DefineSound #2: SWF 4-bit ADPCM mono 22050 Hz (format=1, rate=2, 16bit=1, mono=0 -> 0x1A)
    // Bitstream: code_bits=2 (0b10 -> 4-bit codes), init_sample=512 (SB16), init_idx=10 (UB6), 2 4-bit deltas
    // 0b10 (2b) + 0x0200 (16b) + 0b001010 (6b) = 24 bits: [0b1000_0000, 0b1000_0000, 0b0000_1010] + [0x31]
    let mut def_snd_adpcm = Vec::new();
    def_snd_adpcm.extend_from_slice(&2u16.to_le_bytes());
    def_snd_adpcm.push(0x1A);
    def_snd_adpcm.extend_from_slice(&3u32.to_le_bytes());
    def_snd_adpcm.extend_from_slice(&[0x80, 0x80, 0x0A, 0x31]);

    // 3. StartSound #1 on frame 0 with loops=3 & stereo envelope
    let mut start_snd = Vec::new();
    start_snd.extend_from_slice(&1u16.to_le_bytes());
    start_snd.push(0x04 | 0x08); // HasLoops | HasEnvelope
    start_snd.extend_from_slice(&3u16.to_le_bytes());
    start_snd.push(2); // 2 envelope points
    start_snd.extend_from_slice(&0u32.to_le_bytes());
    start_snd.extend_from_slice(&32768u16.to_le_bytes());
    start_snd.extend_from_slice(&16384u16.to_le_bytes());
    start_snd.extend_from_slice(&2000u32.to_le_bytes());
    start_snd.extend_from_slice(&16384u16.to_le_bytes());
    start_snd.extend_from_slice(&32768u16.to_le_bytes());

    // 4. SoundStreamHead2 (PCM 16-bit mono 22050 Hz) + SoundStreamBlock
    let stream_head = vec![0x0A, 0x3A, 0x96, 0x03];
    let stream_blk = vec![0x10, 0x01, 0xF0, 0xFE, 0x20, 0x02, 0xE0, 0xFD];

    // 5. DefineVideoStream #3 (2x2 ScreenVideo codec_id = 3) + VideoFrame #0
    let mut def_vid = Vec::new();
    def_vid.extend_from_slice(&3u16.to_le_bytes());
    def_vid.extend_from_slice(&1u16.to_le_bytes()); // num_frames = 1
    def_vid.extend_from_slice(&2u16.to_le_bytes()); // width = 2
    def_vid.extend_from_slice(&2u16.to_le_bytes()); // height = 2
    def_vid.push(0); // flags
    def_vid.push(3); // codec_id = 3 (ScreenVideo)

    // 2x2 BGR24 pixels (bottom-up): 4 pixels * 3 bytes = 12 bytes
    let raw_bgr = [0u8, 0, 255, 0, 255, 0, 255, 0, 0, 255, 255, 255];
    let zblock = neoflash_core::as_binary::binary_transform("compress", &raw_bgr, "", "zlib", 4096)
        .expect("zlib compress ScreenVideo block");
    let mut vid_frame = Vec::new();
    vid_frame.extend_from_slice(&3u16.to_le_bytes()); // stream_id = 3
    vid_frame.extend_from_slice(&0u16.to_le_bytes()); // frame_num = 0
    vid_frame.extend_from_slice(&0x0002u16.to_be_bytes()); // block_w=16 (0), img_w=2
    vid_frame.extend_from_slice(&0x0002u16.to_be_bytes()); // block_h=16 (0), img_h=2
    vid_frame.extend_from_slice(&(zblock.len() as u16).to_be_bytes());
    vid_frame.extend_from_slice(&zblock);

    let swf = wrap_fws(
        13,
        2,
        &[
            make_tag(69, &[0x08, 0, 0, 0]),
            make_tag(14, &def_snd_pcm),
            make_tag(14, &def_snd_adpcm),
            make_tag(60, &def_vid),
            make_tag(61, &vid_frame),
            minimal_place_object2_tag(3, 1),
            make_tag(15, &start_snd),
            make_tag(45, &stream_head),
            make_tag(19, &stream_blk),
            make_tag(1, &[]),
            make_tag(19, &stream_blk),
            make_tag(1, &[]),
        ],
    );

    let bundle = decode_swf_bundle(&swf).expect("decode SWF audio + ScreenVideo bundle");
    assert!(
        bundle.warnings.is_empty(),
        "warnings: {:?}",
        bundle.warnings
    );
    bundle
        .project
        .validate_published_bundle()
        .expect("decoded SWF audio/video project must pass validate_published_bundle");

    assert!(
        bundle
            .project
            .resources
            .iter()
            .filter(|r| r.is_audio())
            .count()
            >= 3,
        "expected DefineSound PCM, ADPCM, and Stream WAV resources"
    );
    assert!(
        bundle
            .project
            .resources
            .iter()
            .any(|r| r.is_video() && r.media_type == "video/x-flv"),
        "expected FLV video resource from DefineVideoStream + VideoFrame"
    );
    let root_sym = bundle
        .project
        .symbols
        .iter()
        .find(|s| s.id == bundle.project.root)
        .unwrap();
    let has_ev = root_sym
        .timeline
        .layers
        .iter()
        .flat_map(|l| &l.keyframes)
        .any(|k| {
            k.sound
                .as_ref()
                .is_some_and(|s| s.sync == SoundSync::Event && s.loops == 3)
        });
    let has_strm = root_sym
        .timeline
        .layers
        .iter()
        .flat_map(|l| &l.keyframes)
        .any(|k| {
            k.sound
                .as_ref()
                .is_some_and(|s| s.sync == SoundSync::Stream)
        });
    assert!(
        has_ev && has_strm,
        "expected Event and Stream FrameSounds on root timeline"
    );
}

#[test]
fn swf_loader_executes_avm2_interfaces_super_is_as_instanceof_and_skips_interface_cinit() {
    // Build a multi-class/interface ABC 46.16 stream:
    //   0: interface pkg.contracts.IScorable  (flags = 0x05, cinit deliberately traces "BAD_IFACE_CINIT")
    //   1: interface pkg.contracts.ITaggable extends pkg.contracts.IScorable (flags = 0x05)
    //   2: interface pkg.other.IScorable      (flags = 0x05, distinct package with same short name)
    //   3: class Base                         (compute(x) => x + 10)
    //   4: class Child extends Base implements pkg.contracts.ITaggable
    //                                         (override compute(x) => super.compute(x) + 5)
    //   5: class DocMain extends MovieClip    (traces super.compute, is, as, instanceof)
    let mut abc = vec![16, 0, 46, 0];
    push_u30(&mut abc, 1); // ints
    push_u30(&mut abc, 1); // uints
    push_u30(&mut abc, 1); // doubles
    let strs = [
        "",                        // 1
        "pkg.contracts",           // 2
        "pkg.other",               // 3
        "flash.display",           // 4
        "IScorable",               // 5
        "ITaggable",               // 6
        "Base",                    // 7
        "Child",                   // 8
        "DocMain",                 // 9
        "Object",                  // 10
        "MovieClip",               // 11
        "compute",                 // 12
        "trace",                   // 13
        "BAD_IFACE_CINIT",         // 14
        "pkg.contracts:IScorable", // 15
    ];
    push_u30(&mut abc, (strs.len() + 1) as u32);
    for s in strs {
        push_u30(&mut abc, s.len() as u32);
        abc.extend_from_slice(s.as_bytes());
    }

    // Namespaces:
    //   1: PackageNamespace("")
    //   2: PackageNamespace("pkg.contracts")
    //   3: PackageNamespace("pkg.other")
    //   4: PackageNamespace("flash.display")
    //   5: Namespace("pkg.contracts:IScorable") (0x08)
    push_u30(&mut abc, 6);
    abc.extend_from_slice(&[
        0x16, 1, // ns 1
        0x16, 2, // ns 2
        0x16, 3, // ns 3
        0x16, 4, // ns 4
        0x08, 15, // ns 5
    ]);

    // Namespace sets for CONSTANT_Multiname (0x09) interface entries:
    //   1: [ns 2] ("pkg.contracts")
    //   2: [ns 3] ("pkg.other")
    push_u30(&mut abc, 3);
    abc.extend_from_slice(&[1, 2, 1, 3]);

    // Multinames:
    //   1: QName(ns 2, "IScorable")   -> pkg.contracts.IScorable
    //   2: QName(ns 2, "ITaggable")   -> pkg.contracts.ITaggable
    //   3: QName(ns 3, "IScorable")   -> pkg.other.IScorable
    //   4: QName(ns 1, "Base")        -> Base
    //   5: QName(ns 1, "Child")       -> Child
    //   6: QName(ns 1, "DocMain")     -> DocMain
    //   7: QName(ns 1, "Object")      -> Object
    //   8: QName(ns 4, "MovieClip")   -> flash.display.MovieClip
    //   9: QName(ns 1, "compute")     -> compute
    //  10: QName(ns 1, "trace")       -> trace
    //  11: Multiname("IScorable", ns_set 1) -> interface ref pkg.contracts.IScorable
    //  12: Multiname("ITaggable", ns_set 1) -> interface ref pkg.contracts.ITaggable
    //  13: QName(ns 5, "compute")     -> interface method trait
    push_u30(&mut abc, 14);
    abc.extend_from_slice(&[
        0x07, 2, 5, // 1
        0x07, 2, 6, // 2
        0x07, 3, 5, // 3
        0x07, 1, 7, // 4
        0x07, 1, 8, // 5
        0x07, 1, 9, // 6
        0x07, 1, 10, // 7
        0x07, 4, 11, // 8
        0x07, 1, 12, // 9
        0x07, 1, 13, // 10
        0x09, 5, 1, // 11
        0x09, 6, 1, // 12
        0x07, 5, 12, // 13
    ]);

    // Methods:
    //   0: IScorable.cinit (0 params)
    //   1: IScorable.iinit (0 params)
    //   2: IScorable.compute (1 param, bodyless)
    //   3: ITaggable.cinit
    //   4: ITaggable.iinit
    //   5: other.IScorable.cinit
    //   6: other.IScorable.iinit
    //   7: Base.cinit
    //   8: Base.iinit
    //   9: Base.compute (1 param)
    //  10: Child.cinit
    //  11: Child.iinit
    //  12: Child.compute (1 param)
    //  13: DocMain.cinit
    //  14: DocMain.iinit
    //  15: script_init
    push_u30(&mut abc, 16);
    for mid in 0..16 {
        if matches!(mid, 2 | 9 | 12) {
            abc.extend_from_slice(&[1, 0, 0, 0, 0]); // 1 param, ret=*, p0=*, name=0, flags=0
        } else {
            abc.extend_from_slice(&[0, 0, 0, 0]);
        }
    }

    push_u30(&mut abc, 0); // metadata

    // 6 Instances:
    push_u30(&mut abc, 6);
    // 0: IScorable (name=1, super=0, flags=0x05, intf=0, iinit=1, 1 method trait mn=13 -> m=2)
    abc.extend_from_slice(&[1, 0, 0x05, 0, 1, 1, 13, 0x01, 0, 2]);
    // 1: ITaggable extends IScorable (name=2, super=0, flags=0x05, intf=1 [11], iinit=4, 0 traits)
    abc.extend_from_slice(&[2, 0, 0x05, 1, 11, 4, 0]);
    // 2: pkg.other.IScorable (name=3, super=0, flags=0x05, intf=0, iinit=6, 0 traits)
    abc.extend_from_slice(&[3, 0, 0x05, 0, 6, 0]);
    // 3: Base extends Object (name=4, super=7, flags=0x00, intf=0, iinit=8, 1 trait compute->9)
    abc.extend_from_slice(&[4, 7, 0x00, 0, 8, 1, 9, 0x01, 0, 9]);
    // 4: Child extends Base implements ITaggable (name=5, super=4, flags=0x00, intf=1 [12], iinit=11, 1 override trait compute->12)
    abc.extend_from_slice(&[5, 4, 0x00, 1, 12, 11, 1, 9, 0x21, 0, 12]);
    // 5: DocMain extends MovieClip (name=6, super=8, flags=0x00, intf=0, iinit=14, 0 traits)
    abc.extend_from_slice(&[6, 8, 0x00, 0, 14, 0]);

    // 6 Classes (cinit + 0 static traits):
    for cinit_id in [0u8, 3, 5, 7, 10, 13] {
        abc.extend_from_slice(&[cinit_id, 0]);
    }

    // 1 Script (init=15, 6 class traits):
    push_u30(&mut abc, 1);
    push_u30(&mut abc, 15);
    push_u30(&mut abc, 6);
    for (slot_id, (mn_id, cls_idx)) in [(1u8, 0u8), (2, 1), (3, 2), (4, 3), (5, 4), (6, 5)]
        .into_iter()
        .enumerate()
    {
        abc.extend_from_slice(&[mn_id, 0x04, (slot_id + 1) as u8, cls_idx]);
    }

    // Method bodies:
    // m0 (IScorable.cinit): findpropstrict trace(10), pushstring "BAD_IFACE_CINIT"(14), callpropvoid trace(10, 1), returnvoid
    let bad_iface_cinit = vec![0xD0, 0x30, 0x5D, 10, 0x2C, 14, 0x4F, 10, 1, 0x47];
    let ret_void = vec![0x47];
    let std_iinit = vec![0xD0, 0x30, 0xD0, 0x49, 0, 0x47]; // getlocal_0, pushscope, getlocal_0, constructsuper 0, returnvoid
    // m9 (Base.compute): getlocal_1, pushbyte 10, add (0xA0), returnvalue (0x48)
    let base_compute = vec![0xD0, 0x30, 0xD1, 0x24, 10, 0xA0, 0x48];
    // m12 (Child.compute): getlocal_0, getlocal_1, callsuper compute(9, 1), pushbyte 5, add, returnvalue
    let child_compute = vec![0xD0, 0x30, 0xD0, 0xD1, 0x45, 9, 1, 0x24, 5, 0xA0, 0x48];
    // m14 (DocMain.iinit):
    //   constructsuper 0
    //   loc1 = new Child()  (findpropstrict 5, constructprop 5 0, setlocal_1)
    //   loc2 = new Base()   (findpropstrict 4, constructprop 4 0, setlocal_2)
    //   trace(loc1.compute(7))                      -> "22"
    //   trace(loc1 is pkg.contracts.IScorable [0xB2 1]) -> "true"
    //   trace(loc1 is ITaggable [getlex 2, 0xB3])       -> "true"
    //   trace(loc1 is pkg.other.IScorable [0xB2 3])     -> "false"
    //   trace((loc1 as pkg.contracts.IScorable [0x86 1]) === loc1) -> "true"
    //   trace((loc1 as ITaggable [getlex 2, 0x87]) === loc1)       -> "true"
    //   trace((loc2 as pkg.contracts.IScorable [0x86 1]) === null) -> "true"
    //   trace(loc1 instanceof pkg.contracts.IScorable [getlex 1, 0xB1]) -> "false"
    //   trace(loc1 instanceof Base [getlex 4, 0xB1])    -> "true"
    let doc_iinit = vec![
        0xD0, 0x30, 0xD0, 0x49, 0, // super()
        0x5D, 5, 0x4A, 5, 0, 0xD5, // loc1 = new Child()
        0x5D, 4, 0x4A, 4, 0, 0xD6, // loc2 = new Base()
        // 1) trace(loc1.compute(7))
        0x5D, 10, 0xD1, 0x24, 7, 0x46, 9, 1, 0x4F, 10, 1,
        // 2) trace(loc1 is pkg.contracts.IScorable) via 0xB2 istype
        0x5D, 10, 0xD1, 0xB2, 1, 0x4F, 10, 1,
        // 3) trace(loc1 is pkg.contracts.ITaggable) via 0xB3 istypelate
        0x5D, 10, 0xD1, 0x60, 2, 0xB3, 0x4F, 10, 1,
        // 4) trace(loc1 is pkg.other.IScorable) via 0xB2 istype
        0x5D, 10, 0xD1, 0xB2, 3, 0x4F, 10, 1,
        // 5) trace((loc1 as pkg.contracts.IScorable) === loc1) via 0x86 astype
        0x5D, 10, 0xD1, 0x86, 1, 0xD1, 0xAC, 0x4F, 10, 1,
        // 6) trace((loc1 as pkg.contracts.ITaggable) === loc1) via 0x87 astypelate
        0x5D, 10, 0xD1, 0x60, 2, 0x87, 0xD1, 0xAC, 0x4F, 10, 1,
        // 7) trace((loc2 as pkg.contracts.IScorable) === null)
        0x5D, 10, 0xD2, 0x86, 1, 0x20, 0xAC, 0x4F, 10, 1,
        // 8) trace(loc1 instanceof pkg.contracts.IScorable) via 0xB1 instanceof
        0x5D, 10, 0xD1, 0x60, 1, 0xB1, 0x4F, 10, 1,
        // 9) trace(loc1 instanceof Base) via 0xB1 instanceof
        0x5D, 10, 0xD1, 0x60, 4, 0xB1, 0x4F, 10, 1, 0x47,
    ];
    // m15 (script_init): initialize all 6 classes in topological order
    let sinit = vec![
        0xD0, 0x30, // getlocal_0, pushscope
        0x65, 0, 0x20, 0x58, 0, 0x68, 1, // IScorable
        0x65, 0, 0x20, 0x58, 1, 0x68, 2, // ITaggable
        0x65, 0, 0x20, 0x58, 2, 0x68, 3, // other.IScorable
        0x65, 0, 0x60, 7, 0x30, 0x60, 7, 0x58, 3, 0x1D, 0x68, 4, // Base
        0x65, 0, 0x60, 7, 0x30, 0x60, 4, 0x30, 0x60, 4, 0x58, 4, 0x1D, 0x1D, 0x68, 5, // Child
        0x65, 0, 0x60, 7, 0x30, 0x60, 8, 0x58, 5, 0x1D, 0x68, 6, // DocMain
        0x47,
    ];

    let bodies: [(u32, Vec<u8>); 12] = [
        (0, bad_iface_cinit),
        (3, ret_void.clone()),
        (5, ret_void.clone()),
        (7, ret_void.clone()),
        (8, std_iinit.clone()),
        (9, base_compute),
        (10, ret_void.clone()),
        (11, std_iinit),
        (12, child_compute),
        (13, ret_void),
        (14, doc_iinit),
        (15, sinit),
    ];
    push_u30(&mut abc, bodies.len() as u32);
    for (mid, code) in bodies {
        push_u30(&mut abc, mid);
        abc.extend_from_slice(&[8, 6, 1, 6]);
        push_u30(&mut abc, code.len() as u32);
        abc.extend_from_slice(&code);
        abc.extend_from_slice(&[0, 0]);
    }

    let mut do_abc2 = vec![1, 0, 0, 0, b'f', 0];
    do_abc2.extend_from_slice(&abc);
    let mut sym_cls = Vec::new();
    sym_cls.extend_from_slice(&1u16.to_le_bytes());
    sym_cls.extend_from_slice(&0u16.to_le_bytes());
    sym_cls.extend_from_slice(b"DocMain\0");

    let swf = wrap_fws(
        13,
        1,
        &[
            make_tag(69, &[0x08, 0, 0, 0]),
            make_tag(82, &do_abc2),
            make_tag(76, &sym_cls),
            make_tag(1, &[]),
        ],
    );
    let bundle = decode_swf_bundle(&swf).expect("decode interface + super SWF");
    assert!(
        bundle.warnings.is_empty(),
        "unexpected warnings: {:?}",
        bundle.warnings
    );

    let init_unit = bundle
        .scripts
        .iter()
        .find(|u| u.location == "avm2-abc-init")
        .expect("avm2-abc-init script unit");
    let ctor_unit = bundle
        .scripts
        .iter()
        .find(|u| u.location.starts_with("avm2-doc-ctor"))
        .expect("avm2-doc-ctor script unit");
    assert!(
        init_unit
            .code
            .contains("qname: \"pkg.contracts.ITaggable\", shortName: \"ITaggable\", superQname: \"\", superShort: \"\", isInterface: true, interfaces: [\"pkg.contracts.IScorable\"]"),
        "{}",
        init_unit.code
    );
    assert!(
        init_unit.code.contains("if (!spec.isInterface)"),
        "{}",
        init_unit.code
    );

    // Execute generated JS in Node with sandbox helper shims matching web/runtime.js
    let js_harness = format!(
        r#"
"use strict";
const traces = [];
const trace = (...a) => traces.push(a.join(" "));
const swfClassMeta = new WeakMap();
const swfSuperMap = new WeakMap();
const swfInstanceClass = new WeakMap();
const swfSlots = new WeakMap();
const __nfSwfEnv = Object.create(null);
const __nfDisplay = null;
const __nfXML = null;
const __nfSwfFn = fn => fn;
const __nfSwfStubFn = () => () => undefined;
const __nfSwfHas = (o, k) => o != null && k in Object(o);
const __nfSwfHasOwn = (o, k) => o != null && Object.prototype.hasOwnProperty.call(Object(o), k);
const __nfSwfGet = (o, k) => o != null ? o[k] : undefined;
const __nfSwfSet = (o, k, v) => {{ if (o != null) o[k] = v; return v; }};
const __nfSwfDelete = (o, k) => o != null ? delete o[k] : true;
const __nfSwfKeys = o => o != null ? Object.keys(o) : [];
const __nfSwfApply = (fn, recv, args) => typeof fn === "function" ? Reflect.apply(fn, recv, args || []) : undefined;
const __nfSwfCall = (o, m, args) => (o != null && typeof o[m] === "function") ? Reflect.apply(o[m], o, args || []) : undefined;
const __nfSwfExtends = (sub, sup) => {{
  if (typeof sub === "function" && typeof sup === "function") {{
    sub.prototype = Object.create(sup.prototype || null);
    sub.prototype.constructor = sub;
    swfSuperMap.set(sub, sup);
  }}
}};
const __nfSwfSetClassMeta = (ctor, qname, shortName, superShort) => {{
  if (typeof ctor === "function") swfClassMeta.set(ctor, {{ qname, shortName, superShort }});
}};
const __nfSwfTagInstance = (inst, ctor) => {{ if (inst && typeof ctor === "function") swfInstanceClass.set(inst, ctor); }};
const __nfSwfSlotMeta = (obj, pairs) => {{ if (obj) swfSlots.set(obj, new Map(pairs)); }};
const __nfSwfGetSlot = (obj, sid) => {{ const m = swfSlots.get(obj); const k = m && m.get(sid); return k ? obj[k] : undefined; }};
const __nfSwfSetSlot = (obj, sid, v) => {{ const m = swfSlots.get(obj); const k = m && m.get(sid); if (k) obj[k] = v; }};
const __nfSwfGetURL = () => undefined;
const __nfSwfNew = (ctorOrObj, methodName, args) => {{
  const ctor = methodName ? ctorOrObj[methodName] : ctorOrObj;
  if (typeof ctor !== "function") return {{}};
  const inst = Object.create(ctor.prototype || null);
  swfInstanceClass.set(inst, ctor);
  const ret = Reflect.apply(ctor, inst, args || []);
  return (ret !== null && (typeof ret === "object" || typeof ret === "function")) ? ret : inst;
}};
const __nfSwfInstanceOf = (val, ctorOrName) => {{
  if (val == null || ctorOrName == null) return false;
  const typeName = typeof ctorOrName === "string" ? ctorOrName : (typeof ctorOrName === "function" ? (swfClassMeta.get(ctorOrName)?.shortName || "") : "");
  if (typeName === "Object") return typeof val === "object" || typeof val === "function";
  if (typeof val !== "object" && typeof val !== "function") return false;
  if (typeof ctorOrName === "function") {{
    if (ctorOrName.prototype && Object.prototype.isPrototypeOf.call(ctorOrName.prototype, val)) return true;
    for (let cur = swfInstanceClass.get(val), g = 0; cur && g < 32; g++) {{
      if (cur === ctorOrName) return true;
      cur = swfSuperMap.get(cur);
    }}
  }}
  return false;
}};
const rootClip = Object.create(null);
(function() {{ {init_code} }}).call(rootClip);
(function() {{ {ctor_code} }}).call(rootClip);
process.stdout.write(JSON.stringify(traces));
"#,
        init_code = init_unit.code,
        ctor_code = ctor_unit.code,
    );

    static SEQ: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(1);
    let harness_path = std::env::temp_dir().join(format!(
        "neoflash-swf-avm2-test-{}-{}.cjs",
        std::process::id(),
        SEQ.fetch_add(1, std::sync::atomic::Ordering::Relaxed)
    ));
    std::fs::write(&harness_path, &js_harness).expect("write temporary SWF AVM2 JS harness");

    let exe = if cfg!(windows) { "node.exe" } else { "node" };
    let node_bin = std::env::var_os("PATH")
        .and_then(|path_var| {
            std::env::split_paths(&path_var)
                .map(|dir| dir.join(exe))
                .find(|candidate| candidate.is_file())
        })
        .or_else(|| {
            ["/opt/homebrew/bin/node", "/usr/local/bin/node"]
                .into_iter()
                .map(std::path::PathBuf::from)
                .find(|p| p.is_file())
        })
        .unwrap_or_else(|| std::path::PathBuf::from(exe));

    let out = std::process::Command::new(node_bin)
        .arg(&harness_path)
        .output();
    let _ = std::fs::remove_file(&harness_path);
    let out = out.expect("execute generated SWF AVM2 JS in node");
    assert!(
        out.status.success(),
        "node execution failed: {}",
        String::from_utf8_lossy(&out.stderr)
    );
    let stdout = String::from_utf8(out.stdout).unwrap();
    assert_eq!(
        stdout, r#"["22","true","true","false","true","true","true","false","true"]"#,
        "expected super.compute + transitive interface is/as + false interface instanceof without running interface cinit"
    );
}

#[test]
fn rt12_chain_segments_to_commands_chains_10k_edges_in_linear_time() {
    use super::{DirectedSeg, chain_segments_to_commands};
    use neoflash_core::PathCommand;

    let edge_count = 10_000i32;
    let mut segs = Vec::with_capacity(edge_count as usize);
    for i in 0..(edge_count - 1) {
        segs.push(DirectedSeg::Line {
            x0: i * 20,
            y0: (i % 7) * 20,
            x1: (i + 1) * 20,
            y1: ((i + 1) % 7) * 20,
        });
    }
    segs.push(DirectedSeg::Line {
        x0: (edge_count - 1) * 20,
        y0: ((edge_count - 1) % 7) * 20,
        x1: 0,
        y1: 0,
    });
    // Deterministic permutation while keeping index 0 first so contour starts at (0, 0)
    let tail_len = segs.len() - 1;
    let mut scrambled = Vec::with_capacity(segs.len());
    scrambled.push(segs[0]);
    for step in 0..tail_len {
        let idx = 1 + ((step * 7919) % tail_len);
        scrambled.push(segs[idx]);
    }

    let started = Instant::now();
    let cmds = chain_segments_to_commands(&scrambled, true);
    let elapsed = started.elapsed();

    assert!(
        elapsed.as_secs_f64() < 0.5,
        "expected O(E) contour chaining on 10k edges, took {elapsed:?}"
    );
    assert_eq!(cmds.len(), (edge_count as usize) + 2);
    assert!(matches!(cmds.first(), Some(PathCommand::MoveTo { x, y }) if *x == 0.0 && *y == 0.0));
    assert!(matches!(cmds.last(), Some(PathCommand::Close)));
}

#[test]
fn rt13_define_bits_jpeg3_and_jpeg4_preserve_zlib_alpha_plane_as_rgba_png() {
    const JPEG_2X1: &[u8] = &[
        255, 216, 255, 192, 0, 17, 8, 0, 1, 0, 2, 3, 1, 17, 0, 2, 17, 1, 3, 17, 1, 255, 196, 0, 31,
        0, 0, 1, 5, 1, 1, 1, 1, 1, 1, 0, 0, 0, 0, 0, 0, 0, 0, 1, 2, 3, 4, 5, 6, 7, 8, 9, 10, 11,
        255, 196, 0, 181, 16, 0, 2, 1, 3, 3, 2, 4, 3, 5, 5, 4, 4, 0, 0, 1, 125, 1, 2, 3, 0, 4, 17,
        5, 18, 33, 49, 65, 6, 19, 81, 97, 7, 34, 113, 20, 50, 129, 145, 161, 8, 35, 66, 177, 193,
        21, 82, 209, 240, 36, 51, 98, 114, 130, 9, 10, 22, 23, 24, 25, 26, 37, 38, 39, 40, 41, 42,
        52, 53, 54, 55, 56, 57, 58, 67, 68, 69, 70, 71, 72, 73, 74, 83, 84, 85, 86, 87, 88, 89, 90,
        99, 100, 101, 102, 103, 104, 105, 106, 115, 116, 117, 118, 119, 120, 121, 122, 131, 132,
        133, 134, 135, 136, 137, 138, 146, 147, 148, 149, 150, 151, 152, 153, 154, 162, 163, 164,
        165, 166, 167, 168, 169, 170, 178, 179, 180, 181, 182, 183, 184, 185, 186, 194, 195, 196,
        197, 198, 199, 200, 201, 202, 210, 211, 212, 213, 214, 215, 216, 217, 218, 225, 226, 227,
        228, 229, 230, 231, 232, 233, 234, 241, 242, 243, 244, 245, 246, 247, 248, 249, 250, 255,
        196, 0, 31, 1, 0, 3, 1, 1, 1, 1, 1, 1, 1, 1, 1, 0, 0, 0, 0, 0, 0, 1, 2, 3, 4, 5, 6, 7, 8,
        9, 10, 11, 255, 196, 0, 181, 17, 0, 2, 1, 2, 4, 4, 3, 4, 7, 5, 4, 4, 0, 1, 2, 119, 0, 1, 2,
        3, 17, 4, 5, 33, 49, 6, 18, 65, 81, 7, 97, 113, 19, 34, 50, 129, 8, 20, 66, 145, 161, 177,
        193, 9, 35, 51, 82, 240, 21, 98, 114, 209, 10, 22, 36, 52, 225, 37, 241, 23, 24, 25, 26,
        38, 39, 40, 41, 42, 53, 54, 55, 56, 57, 58, 67, 68, 69, 70, 71, 72, 73, 74, 83, 84, 85, 86,
        87, 88, 89, 90, 99, 100, 101, 102, 103, 104, 105, 106, 115, 116, 117, 118, 119, 120, 121,
        122, 130, 131, 132, 133, 134, 135, 136, 137, 138, 146, 147, 148, 149, 150, 151, 152, 153,
        154, 162, 163, 164, 165, 166, 167, 168, 169, 170, 178, 179, 180, 181, 182, 183, 184, 185,
        186, 194, 195, 196, 197, 198, 199, 200, 201, 202, 210, 211, 212, 213, 214, 215, 216, 217,
        218, 226, 227, 228, 229, 230, 231, 232, 233, 234, 242, 243, 244, 245, 246, 247, 248, 249,
        250, 255, 219, 0, 67, 0, 1, 1, 1, 1, 1, 1, 1, 1, 1, 1, 1, 1, 1, 1, 1, 1, 1, 1, 1, 1, 1, 1,
        1, 1, 1, 1, 1, 1, 1, 1, 1, 1, 1, 1, 1, 1, 1, 1, 1, 1, 1, 1, 1, 1, 1, 1, 1, 1, 1, 1, 1, 1,
        1, 1, 1, 1, 1, 1, 1, 1, 1, 1, 1, 1, 255, 219, 0, 67, 1, 1, 1, 1, 1, 1, 1, 1, 1, 1, 1, 1, 1,
        1, 1, 1, 1, 1, 1, 1, 1, 1, 1, 1, 1, 1, 1, 1, 1, 1, 1, 1, 1, 1, 1, 1, 1, 1, 1, 1, 1, 1, 1,
        1, 1, 1, 1, 1, 1, 1, 1, 1, 1, 1, 1, 1, 1, 1, 1, 1, 1, 1, 1, 1, 1, 255, 221, 0, 4, 0, 1,
        255, 218, 0, 12, 3, 1, 0, 2, 17, 3, 17, 0, 63, 0, 254, 31, 255, 0, 107, 47, 249, 58, 127,
        218, 95, 254, 206, 3, 227, 47, 254, 172, 95, 17, 208, 7, 255, 217,
    ];

    let alpha_plane: [u8; 2] = [128, 0];
    let alpha_zlib =
        neoflash_core::as_binary::binary_transform("compress", &alpha_plane, "", "zlib", 4096)
            .expect("zlib compress alpha plane");

    // Tag 35: DefineBitsJPEG3 (char_id=1, alpha_data_offset: u32, jpeg_bytes, alpha_zlib)
    let mut jpeg3_payload = Vec::new();
    jpeg3_payload.extend_from_slice(&1u16.to_le_bytes());
    jpeg3_payload.extend_from_slice(&(JPEG_2X1.len() as u32).to_le_bytes());
    jpeg3_payload.extend_from_slice(JPEG_2X1);
    jpeg3_payload.extend_from_slice(&alpha_zlib);

    // Tag 90: DefineBitsJPEG4 (char_id=2, alpha_data_offset: u32, deblock_param: u16, jpeg_bytes, alpha_zlib)
    let mut jpeg4_payload = Vec::new();
    jpeg4_payload.extend_from_slice(&2u16.to_le_bytes());
    jpeg4_payload.extend_from_slice(&(JPEG_2X1.len() as u32).to_le_bytes());
    jpeg4_payload.extend_from_slice(&0x0100u16.to_le_bytes());
    jpeg4_payload.extend_from_slice(JPEG_2X1);
    jpeg4_payload.extend_from_slice(&alpha_zlib);

    let swf = wrap_fws(
        10,
        1,
        &[
            make_tag(35, &jpeg3_payload),
            make_tag(90, &jpeg4_payload),
            minimal_place_object2_tag(1, 1),
            minimal_place_object2_tag(2, 2),
            make_tag(1, &[]),
        ],
    );

    let bundle = decode_swf_bundle(&swf).expect("decode SWF with DefineBitsJPEG3 and JPEG4");
    assert!(
        bundle.warnings.is_empty(),
        "unexpected warnings: {:?}",
        bundle.warnings
    );
    assert_eq!(bundle.project.resources.len(), 2);
    for res in &bundle.project.resources {
        assert_eq!(res.media_type, "image/png");
        let img = res.decode_image().expect("decode PNG resource");
        assert_eq!((img.width, img.height), (2, 1));
        assert_eq!(img.rgba[3], 128, "expected alpha=128 on pixel 0");
        assert!(
            img.rgba[0] >= 240,
            "expected un-premultiplied channel on pixel 0, got {}",
            img.rgba[0]
        );
        assert_eq!(img.rgba[7], 0, "expected transparent pixel 1");
    }
}

#[test]
fn rt15_dynamic_clip_depth_shrink_and_removal_unmasks_depths_on_later_frames() {
    fn place_with_clip(depth: u16, char_id: u16, clip_depth: u16, replace: bool) -> Vec<u8> {
        let mut flags = 0x02u8; // HasCharacter
        if replace {
            flags |= 0x01; // Move
        }
        if clip_depth > 0 {
            flags |= 0x40; // HasClipDepth
        }
        let mut p = Vec::new();
        p.push(flags);
        p.extend_from_slice(&depth.to_le_bytes());
        p.extend_from_slice(&char_id.to_le_bytes());
        if clip_depth > 0 {
            p.extend_from_slice(&clip_depth.to_le_bytes());
        }
        make_tag(26, &p)
    }

    // Frame 0: depth 1 clips 2..=5; depths 3 and 4 hold shapes.
    // Frame 1: depth 1 modified to clip 2..=3 (depth 4 must now be unmasked!).
    // Frame 2: depth 1 removed via RemoveObject2 (both depth 3 and depth 4 must be unmasked!).
    let swf = wrap_fws(
        9,
        3,
        &[
            minimal_define_shape_tag(10),
            minimal_define_shape_tag(11),
            minimal_define_shape_tag(12),
            place_with_clip(1, 10, 5, false),
            minimal_place_object2_tag(3, 11),
            minimal_place_object2_tag(4, 12),
            make_tag(1, &[]),
            place_with_clip(1, 10, 3, true),
            make_tag(1, &[]),
            make_tag(28, &1u16.to_le_bytes()),
            make_tag(1, &[]),
        ],
    );

    let bundle = decode_swf_bundle(&swf).expect("decode dynamic clip_depth SWF");
    bundle
        .project
        .validate_published_bundle()
        .expect("dynamic clip_depth bundle must pass validation");

    let root_sym = bundle
        .project
        .symbols
        .iter()
        .find(|s| s.id == bundle.project.root)
        .expect("root symbol");

    let active_layer_for_char_at_frame = |char_suffix: &str, frame: u32| {
        root_sym.timeline.layers.iter().find(|l| {
            if l.properties.role != neoflash_core::LayerRole::Normal {
                return false;
            }
            let idx = l.keyframes.partition_point(|kf| kf.frame <= frame);
            idx.checked_sub(1).is_some_and(|i| {
                l.keyframes[i]
                    .elements
                    .first()
                    .is_some_and(|el| el.id.contains(char_suffix))
            })
        })
    };

    // Frame 0: both depth 3 (c11) and depth 4 (c12) are masked
    assert!(
        active_layer_for_char_at_frame("d3-c11", 0)
            .expect("d3 frame 0")
            .properties
            .mask
            .is_some()
    );
    assert!(
        active_layer_for_char_at_frame("d4-c12", 0)
            .expect("d4 frame 0")
            .properties
            .mask
            .is_some()
    );

    // Frame 1: depth 3 remains masked, while depth 4 is now unmasked (`mask == None`)!
    assert!(
        active_layer_for_char_at_frame("d3-c11", 1)
            .expect("d3 frame 1")
            .properties
            .mask
            .is_some()
    );
    assert!(
        active_layer_for_char_at_frame("d4-c12", 1)
            .expect("d4 frame 1")
            .properties
            .mask
            .is_none()
    );

    // Frame 2: mask removed -> both depth 3 and depth 4 are unmasked (`mask == None`)!
    assert!(
        active_layer_for_char_at_frame("d3-c11", 2)
            .expect("d3 frame 2")
            .properties
            .mask
            .is_none()
    );
    assert!(
        active_layer_for_char_at_frame("d4-c12", 2)
            .expect("d4 frame 2")
            .properties
            .mask
            .is_none()
    );
}

#[test]
fn rt16_multi_abc_qualified_lookup_prefers_exact_package_over_earlier_short_name() {
    fn build_single_class_abc(pkg: &str, short_name: &str) -> Vec<u8> {
        let mut abc = vec![16, 0, 46, 0];
        abc.extend_from_slice(&[1, 1, 1]); // ints, uints, doubles
        let strs = ["", pkg, "flash.display", short_name, "MovieClip"];
        abc.push((strs.len() + 1) as u8);
        for s in strs {
            abc.push(s.len() as u8);
            abc.extend_from_slice(s.as_bytes());
        }
        // Namespaces: 1=Package(""), 2=Package(pkg), 3=Package("flash.display")
        abc.extend_from_slice(&[4, 0x16, 1, 0x16, 2, 0x16, 3]);
        abc.push(1); // ns_sets = 1
        // Multinames: 1=QName(ns 2, short_name), 2=QName(ns 3, "MovieClip")
        abc.extend_from_slice(&[3, 0x07, 2, 4, 0x07, 3, 5]);
        // Methods: 0=cinit, 1=iinit, 2=script_init
        abc.extend_from_slice(&[3, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0]);
        abc.push(0); // metadata_count = 0
        // 1 class: mn 1 extends mn 2 (flags = 0x00, iinit = 1, cinit = 0)
        abc.extend_from_slice(&[1, 1, 2, 0x00, 0, 1, 0, 0, 0]);
        // 1 script: init=2, 1 trait_class slot 1 class 0
        abc.extend_from_slice(&[1, 2, 1, 1, 0x04, 1, 0]);
        // 3 method bodies (returnvoid = 0x47)
        abc.push(3);
        for mid in 0..3u8 {
            abc.extend_from_slice(&[mid, 1, 1, 0, 1, 1, 0x47, 0, 0]);
        }
        let mut do_abc = vec![1, 0, 0, 0, 0]; // flags + empty name
        do_abc.extend_from_slice(&abc);
        make_tag(82, &do_abc)
    }

    let mut sprite1 = Vec::new();
    sprite1.extend_from_slice(&1u16.to_le_bytes());
    sprite1.extend_from_slice(&1u16.to_le_bytes());
    sprite1.extend_from_slice(&make_tag(1, &[]));
    sprite1.extend_from_slice(&[0, 0]);

    let mut sprite2 = Vec::new();
    sprite2.extend_from_slice(&2u16.to_le_bytes());
    sprite2.extend_from_slice(&1u16.to_le_bytes());
    sprite2.extend_from_slice(&make_tag(1, &[]));
    sprite2.extend_from_slice(&[0, 0]);

    // SymbolClass:
    //   cid 0 -> "pkgA.MainDoc" (while ABC 1 also defines "pkgB.MainDoc" later!)
    //   cid 1 -> "pkgB.Widget"  (while ABC 0 defines "pkgA.Widget" earlier!)
    //   cid 2 -> "pkgC.Widget"  (nonexistent package — must warn instead of binding to pkgA/pkgB!)
    let mut sym_cls = Vec::new();
    sym_cls.extend_from_slice(&3u16.to_le_bytes());
    for (cid, name) in [
        (0u16, "pkgA.MainDoc"),
        (1u16, "pkgB.Widget"),
        (2u16, "pkgC.Widget"),
    ] {
        sym_cls.extend_from_slice(&cid.to_le_bytes());
        sym_cls.extend_from_slice(name.as_bytes());
        sym_cls.push(0);
    }

    let swf = wrap_fws(
        10,
        1,
        &[
            make_tag(69, &[0x08, 0, 0, 0]),
            make_tag(39, &sprite1),
            make_tag(39, &sprite2),
            build_single_class_abc("pkgA", "Widget"),
            build_single_class_abc("pkgA", "MainDoc"),
            build_single_class_abc("pkgB", "Widget"),
            build_single_class_abc("pkgB", "MainDoc"),
            make_tag(76, &sym_cls),
            make_tag(1, &[]),
        ],
    );

    let bundle = decode_swf_bundle(&swf).expect("decode multi-ABC SWF");
    let root_sym = bundle
        .project
        .symbols
        .iter()
        .find(|s| s.id == bundle.project.root)
        .expect("root symbol");
    assert_eq!(
        root_sym.class_name.as_deref(),
        Some("pkgA.MainDoc"),
        "later ABC short-name match must not displace exact root document class"
    );
    let char1_sym = bundle
        .project
        .symbols
        .iter()
        .find(|s| s.id.ends_with("-char-1"))
        .expect("sprite 1 symbol");
    assert_eq!(
        char1_sym.class_name.as_deref(),
        Some("pkgB.Widget"),
        "earlier ABC short-name match must not capture pkgB.Widget"
    );
    let char2_sym = bundle
        .project
        .symbols
        .iter()
        .find(|s| s.id.ends_with("-char-2"))
        .expect("sprite 2 symbol");
    assert_eq!(
        char2_sym.class_name, None,
        "mismatched package pkgC.Widget must not bind to pkgA/pkgB"
    );
    assert!(
        bundle.warnings.iter().any(|w| w.contains("pkgC.Widget")),
        "expected warning for unresolved pkgC.Widget, got {:?}",
        bundle.warnings
    );
}

#[test]
fn rt17_and_rt18_getlex_single_getter_eval_and_avm1_stop_sounds() {
    // Part A (RT-18): AVM1 0x09 ActionStopSounds compiles cleanly with zero warnings
    let avm1_swf = wrap_fws(
        8,
        1,
        &[
            make_tag(12, &[0x09, 0x00]), // ActionStopSounds + End
            make_tag(1, &[]),
        ],
    );
    let avm1_bundle = decode_swf_bundle(&avm1_swf).expect("decode AVM1 ActionStopSounds SWF");
    assert!(
        avm1_bundle.warnings.is_empty(),
        "ActionStopSounds must not warn as unsupported: {:?}",
        avm1_bundle.warnings
    );
    assert_eq!(avm1_bundle.scripts.len(), 1);
    assert!(
        avm1_bundle.scripts[0].code.contains("stopAllSounds"),
        "ActionStopSounds must invoke stopAllSounds()"
    );

    // Part B (RT-17): AVM2 getlex (0x60) on getter traits evaluates getter once (even when returning undefined)
    let mut abc = vec![16, 0, 46, 0];
    abc.extend_from_slice(&[2, 1, 1, 1]); // ints=[0, 1], uints, doubles
    let strs = [
        "",
        "flash.display",
        "DocGetter",
        "MovieClip",
        "Object",
        "hits",
        "probeVal",
        "probeUndef",
        "trace",
    ];
    abc.push((strs.len() + 1) as u8);
    for s in strs {
        abc.push(s.len() as u8);
        abc.extend_from_slice(s.as_bytes());
    }
    abc.extend_from_slice(&[3, 0x16, 1, 0x16, 2]); // ns 1="", ns 2="flash.display"
    abc.push(1); // ns_sets
    // Multinames:
    // 1: QName(ns 1, "DocGetter")
    // 2: QName(ns 2, "MovieClip")
    // 3: QName(ns 1, "Object")
    // 4: QName(ns 1, "hits")
    // 5: QName(ns 1, "probeVal")
    // 6: QName(ns 1, "probeUndef")
    // 7: QName(ns 1, "trace")
    abc.extend_from_slice(&[
        8, 0x07, 1, 3, 0x07, 2, 4, 0x07, 1, 5, 0x07, 1, 6, 0x07, 1, 7, 0x07, 1, 8, 0x07, 1, 9,
    ]);
    // Methods: 0=cinit, 1=iinit, 2=get probeVal, 3=get probeUndef, 4=script_init
    abc.push(5);
    for _ in 0..5 {
        abc.extend_from_slice(&[0, 0, 0, 0]);
    }
    abc.push(0); // metadata_count = 0
    // Instance 0: DocGetter extends MovieClip, iinit=1, 3 instance traits:
    //   slot hits (mn 4), getter probeVal (mn 5, method 2), getter probeUndef (mn 6, method 3)
    abc.extend_from_slice(&[
        1, 1, 2, 0x00, 0, 1, 3, // class header (flags=0, intrf_count=0, iinit=1, 3 traits)
        4, 0x00, 1, 0, 0, // slot 1: hits
        5, 0x02, 0, 2, // getter probeVal -> method 2
        6, 0x02, 0, 3, // getter probeUndef -> method 3
        0, 0, // cinit=0, 0 static traits
    ]);
    abc.extend_from_slice(&[1, 4, 1, 1, 0x04, 1, 0]); // script

    // Method bodies:
    // 0 (cinit): returnvoid
    // 2 (get probeVal): getlocal0, getlocal0, getproperty hits(4), pushbyte 1, add(0xA0), setproperty hits(4), getlocal0, getproperty hits(4), returnvalue(0x48)
    let body2 = [
        0xD0, 0xD0, 0x66, 4, 0x24, 1, 0xA0, 0x68, 4, 0xD0, 0x66, 4, 0x48,
    ];
    // 3 (get probeUndef): getlocal0, getlocal0, getproperty hits(4), pushbyte 10, add(0xA0), setproperty hits(4), pushundefined(0x21), returnvalue(0x48)
    let body3 = [0xD0, 0xD0, 0x66, 4, 0x24, 10, 0xA0, 0x68, 4, 0x21, 0x48];
    // 1 (iinit): getlocal0, pushscope, getlocal0, constructsuper 0,
    //            getlocal0, pushbyte 0, initproperty hits(4),
    //            getlex probeVal(5), pop,
    //            getlex probeUndef(6), pop,
    //            findpropstrict trace(7), getlocal0, getproperty hits(4), callpropvoid trace(7) 1,
    //            returnvoid
    let body1 = [
        0xD0, 0x30, 0xD0, 0x49, 0, 0xD0, 0x24, 0, 0x68, 4, 0x60, 5, 0x29, 0x60, 6, 0x29, 0x5D, 7,
        0xD0, 0x66, 4, 0x4F, 7, 1, 0x47,
    ];
    abc.push(5);
    abc.extend_from_slice(&[0, 1, 1, 0, 1, 1, 0x47, 0, 0]);
    abc.extend_from_slice(&[1, 4, 1, 0, 2]);
    abc.push(body1.len() as u8);
    abc.extend_from_slice(&body1);
    abc.extend_from_slice(&[0, 0]);
    abc.extend_from_slice(&[2, 4, 1, 0, 1]);
    abc.push(body2.len() as u8);
    abc.extend_from_slice(&body2);
    abc.extend_from_slice(&[0, 0]);
    abc.extend_from_slice(&[3, 4, 1, 0, 1]);
    abc.push(body3.len() as u8);
    abc.extend_from_slice(&body3);
    abc.extend_from_slice(&[0, 0]);
    abc.extend_from_slice(&[4, 1, 1, 0, 1, 1, 0x47, 0, 0]);

    let mut do_abc = vec![1, 0, 0, 0, 0];
    do_abc.extend_from_slice(&abc);
    let mut sym_cls = Vec::new();
    sym_cls.extend_from_slice(&1u16.to_le_bytes());
    sym_cls.extend_from_slice(&0u16.to_le_bytes());
    sym_cls.extend_from_slice(b"DocGetter\0");

    let avm2_swf = wrap_fws(
        10,
        1,
        &[
            make_tag(69, &[0x08, 0, 0, 0]),
            make_tag(82, &do_abc),
            make_tag(76, &sym_cls),
            make_tag(1, &[]),
        ],
    );
    let avm2_bundle = decode_swf_bundle(&avm2_swf).expect("decode AVM2 getlex getter SWF");
    let init_unit = avm2_bundle
        .scripts
        .iter()
        .find(|u| u.location == "avm2-abc-init")
        .expect("avm2-abc-init");
    let ctor_unit = avm2_bundle
        .scripts
        .iter()
        .find(|u| u.location.starts_with("avm2-doc-ctor"))
        .expect("avm2-doc-ctor");

    // Verify no double avm2Get on getlex exists in generated JS AND execute via Node
    assert!(
        !init_unit
            .code
            .contains("!== undefined) ? __nfSwfEnv.avm2Get("),
        "generated getlex must not evaluate avm2Get twice"
    );

    let js_harness = format!(
        r#"
"use strict";
const traces = [];
const trace = (...a) => traces.push(a.map(String).join(" "));
const __nfSwfEnv = Object.create(null);
const __nfDisplay = null, __nfXML = null, __nfProgram = null, __nfLegacy = null;
const __nfAs2Method = null, __nfAs2Value = null;
const event = null, _root = null, _parent = null;
const play = () => {{}}, stop = () => {{}}, gotoAndPlay = () => {{}}, gotoAndStop = () => {{}}, nextFrame = () => {{}}, prevFrame = () => {{}};
const __nfSwfFn = fn => fn;
const __nfSwfStubFn = () => function() {{}};
const __nfSwfGet = (o, k) => o != null ? o[k] : undefined;
const __nfSwfSet = (o, k, v) => {{ if (o != null) o[k] = v; return v; }};
const __nfSwfHas = (o, k) => o != null && (k in Object(o));
const __nfSwfHasOwn = (o, k) => o != null && Object.prototype.hasOwnProperty.call(o, k);
const __nfSwfDelete = (o, k) => o != null ? delete o[k] : false;
const __nfSwfKeys = o => o != null ? Object.keys(o) : [];
const __nfSwfApply = (fn, th, a) => typeof fn === "function" ? Reflect.apply(fn, th, a || []) : undefined;
const __nfSwfCall = (o, m, a) => (o != null && typeof o[m] === "function") ? Reflect.apply(o[m], o, a || []) : undefined;
const __nfSwfExtends = (sub, sup) => {{
  if (typeof sub === "function" && typeof sup === "function") {{
    const p = Object.create(sup.prototype || null);
    p.constructor = sub;
    sub.prototype = p;
  }}
}};
const __nfSwfSuper = () => null;
const __nfSwfSuperConstruct = () => {{}};
const __nfSwfTagInstance = () => {{}};
const __nfSwfSetClassMeta = () => {{}};
const __nfSwfSlotMeta = () => {{}};
const __nfSwfGetSlot = () => undefined;
const __nfSwfSetSlot = () => undefined;
const __nfSwfGetURL = () => undefined;
const __nfSwfNew = () => ({{}});
const __nfSwfInstanceOf = () => false;
const rootClip = Object.create(null);
(function() {{ {init_code} }}).call(rootClip);
(function() {{ {ctor_code} }}).call(rootClip);
process.stdout.write(JSON.stringify(traces));
"#,
        init_code = init_unit.code,
        ctor_code = ctor_unit.code,
    );
    assert_eq!(
        run_swf_test_js(&js_harness),
        r#"["11"]"#,
        "probeVal (+1) + probeUndef (+10) must equal 11 (each getter invoked once, not 22!)"
    );
}

fn run_swf_test_js(js: &str) -> String {
    use std::io::Write;
    use std::process::Stdio;

    let exe = if cfg!(windows) { "node.exe" } else { "node" };
    let node_bin = std::env::var_os("PATH")
        .and_then(|path_var| {
            std::env::split_paths(&path_var)
                .map(|dir| dir.join(exe))
                .find(|candidate| candidate.is_file())
        })
        .or_else(|| {
            ["/opt/homebrew/bin/node", "/usr/local/bin/node"]
                .into_iter()
                .map(std::path::PathBuf::from)
                .find(|p| p.is_file())
        })
        .unwrap_or_else(|| std::path::PathBuf::from(exe));
    let mut child = std::process::Command::new(node_bin)
        .arg("-")
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .expect("start Node for SWF test");
    child
        .stdin
        .take()
        .unwrap()
        .write_all(js.as_bytes())
        .unwrap();
    let out = child.wait_with_output().expect("execute SWF test in Node");
    assert!(
        out.status.success(),
        "node failed: {}",
        String::from_utf8_lossy(&out.stderr)
    );
    String::from_utf8(out.stdout).unwrap()
}

#[test]
fn swf_video_proxies_play_on_a_mounted_sprite_timeline_and_rewind_by_ratio() {
    use neoflash_core::{DynamicKind, Player, Project, ResourcePayload, VideoCommand};
    let mut sprite = vec![9, 0, 3, 0];
    for frame in 0..3 {
        sprite.extend(make_tag(61, &[8, 0, frame, 0, 0x14, frame]));
        let ratio = [0, 2, 1][usize::from(frame)];
        let placement = if frame == 0 {
            vec![0x12, 1, 0, 8, 0, ratio, 0]
        } else {
            vec![0x11, 1, 0, ratio, 0]
        };
        sprite.extend(make_tag(26, &placement));
        sprite.extend(make_tag(1, &[]));
    }
    sprite.extend(make_tag(0, &[]));
    let bytes = wrap_fws(
        8,
        1,
        &[
            make_tag(60, &[8, 0, 3, 0, 32, 0, 16, 0, 0, 4]),
            make_tag(39, &sprite),
            minimal_place_object2_tag(1, 9),
            make_tag(1, &[]),
        ],
    );
    let raw = decode_swf_bundle(&bytes).unwrap();
    assert!(raw.warnings.iter().any(|w| w.contains("codec 4")));
    let payload = ResourcePayload::from_bytes(b"\x00\x00\x00\x18ftypisom".as_slice());
    let json = serde_json::to_string(&super::VideoProxies::from([(8, payload)])).unwrap();
    let bundle = super::decode_with_video_json(&bytes, &json).unwrap();
    assert!(bundle.warnings.is_empty(), "{:?}", bundle.warnings);
    bundle.project.validate_published_bundle().unwrap();
    let mut host = Project::blank();
    host.fps = 24;
    let mut player = Player::new(&host);
    let slot = player.create_display(DynamicKind::MovieClip).unwrap();
    player
        .loader_mount_project(&mut host, &slot, bundle.project, true)
        .unwrap();
    for time in [0, 83, 42, 0] {
        let commands = player.drain_video_commands();
        let [
            VideoCommand::SeekAndPresent {
                resource,
                target_time_ms,
                muted,
                playing,
                ..
            },
        ] = commands.as_slice()
        else {
            panic!("expected mounted video command, got {commands:?}");
        };
        assert_eq!(host.resource(resource).unwrap().media_type, "video/mp4");
        assert_eq!(*target_time_ms, time);
        assert!(*muted && *playing);
        player.tick_published(&host);
    }
    player
        .loader_unload_published(&mut host, &slot, true, true)
        .unwrap();
    assert!(host.resources.is_empty());
}
