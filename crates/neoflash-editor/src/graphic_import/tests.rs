//! Atomic graphic, sequence, audio, video, and timeline drop import tests.

use super::*;
use crate::app::Tool;
use image::{ImageEncoder, codecs::png::PngEncoder};

fn make_png_bytes(w: u32, h: u32, rgba: [u8; 4]) -> Vec<u8> {
    let mut raw = Vec::with_capacity((w * h * 4) as usize);
    for _ in 0..(w * h) {
        raw.extend_from_slice(&rgba);
    }
    let mut out = Vec::new();
    PngEncoder::new(&mut out)
        .write_image(&raw, w, h, image::ExtendedColorType::Rgba8)
        .unwrap();
    out
}

fn make_hierarchical_psd_bytes(canvas_w: u32, canvas_h: u32) -> Vec<u8> {
    let mut out = Vec::new();
    out.extend_from_slice(b"8BPS");
    out.extend_from_slice(&1u16.to_be_bytes());
    out.extend_from_slice(&[0u8; 6]);
    out.extend_from_slice(&4u16.to_be_bytes());
    out.extend_from_slice(&canvas_h.to_be_bytes());
    out.extend_from_slice(&canvas_w.to_be_bytes());
    out.extend_from_slice(&8u16.to_be_bytes());
    out.extend_from_slice(&3u16.to_be_bytes());
    out.extend_from_slice(&0u32.to_be_bytes());
    // This fixture exercises editable layers. Its dummy merged pixels are not a saved Photoshop composite.
    let mut version_info = Vec::from(*b"8BIM");
    version_info.extend_from_slice(&1057u16.to_be_bytes());
    version_info.extend_from_slice(&[0, 0]);
    version_info.extend_from_slice(&17u32.to_be_bytes());
    version_info.extend_from_slice(&1u32.to_be_bytes());
    version_info.push(0); // hasRealMergedData
    version_info.extend_from_slice(&[0; 8]); // empty writer and reader Unicode strings
    version_info.extend_from_slice(&1u32.to_be_bytes());
    version_info.push(0); // even resource length
    out.extend_from_slice(&(version_info.len() as u32).to_be_bytes());
    out.extend_from_slice(&version_info);

    struct LRec<'a> {
        name: &'a str,
        bounds: [i32; 4],
        blend: &'a [u8; 4],
        clipping: u8,
        flags: u8,
        extra: Vec<u8>,
        channels: Vec<(i16, Vec<u8>)>,
    }

    let raw_ch = |val: u8, n: usize| -> Vec<u8> {
        let mut b = Vec::with_capacity(2 + n);
        b.extend_from_slice(&0u16.to_be_bytes());
        b.extend(std::iter::repeat_n(val, n));
        b
    };

    let lsct = |kind: u32| -> Vec<u8> {
        let mut b = Vec::new();
        b.extend_from_slice(b"8BIMlsct");
        b.extend_from_slice(&4u32.to_be_bytes());
        b.extend_from_slice(&kind.to_be_bytes());
        b
    };

    let mut tysh_extra = Vec::new();
    tysh_extra.extend_from_slice(b"8BIMTySh");
    let mut tysh = Vec::new();
    tysh.extend_from_slice(&1u16.to_be_bytes());
    for &v in &[1.0f64, 0.0, 0.0, 1.0, 8.0, 12.0] {
        tysh.extend_from_slice(&v.to_bits().to_be_bytes());
    }
    tysh.extend_from_slice(b"Txt TEXT");
    let utf16: Vec<u16> = "PSD Drop".encode_utf16().collect();
    tysh.extend_from_slice(&(utf16.len() as u32).to_be_bytes());
    for u in utf16 {
        tysh.extend_from_slice(&u.to_be_bytes());
    }
    if tysh.len() % 2 != 0 {
        tysh.push(0);
    }
    tysh_extra.extend_from_slice(&(tysh.len() as u32).to_be_bytes());
    tysh_extra.extend_from_slice(&tysh);
    tysh_extra.extend_from_slice(b"8BIMcurv");
    tysh_extra.extend_from_slice(&4u32.to_be_bytes());
    tysh_extra.extend_from_slice(&0u32.to_be_bytes());

    let layers = vec![
        LRec {
            name: "</Layer group>",
            bounds: [0, 0, 0, 0],
            blend: b"norm",
            clipping: 0,
            flags: 0,
            extra: lsct(3),
            channels: vec![
                (0, raw_ch(0, 0)),
                (1, raw_ch(0, 0)),
                (2, raw_ch(0, 0)),
                (-1, raw_ch(0, 0)),
            ],
        },
        LRec {
            name: "MaskBase",
            bounds: [0, 0, 4, 4],
            blend: b"norm",
            clipping: 0,
            flags: 0,
            extra: Vec::new(),
            channels: vec![
                (0, raw_ch(200, 16)),
                (1, raw_ch(100, 16)),
                (2, raw_ch(50, 16)),
                (-1, raw_ch(255, 16)),
            ],
        },
        LRec {
            name: "ClippedMul",
            bounds: [0, 0, 4, 4],
            blend: b"mult",
            clipping: 1,
            flags: 0,
            extra: Vec::new(),
            channels: vec![
                (0, raw_ch(40, 16)),
                (1, raw_ch(180, 16)),
                (2, raw_ch(240, 16)),
                (-1, raw_ch(255, 16)),
            ],
        },
        LRec {
            name: "TitleText",
            bounds: [2, 2, 6, 6],
            blend: b"norm",
            clipping: 0,
            flags: 0,
            extra: tysh_extra,
            channels: vec![
                (0, raw_ch(20, 16)),
                (1, raw_ch(20, 16)),
                (2, raw_ch(20, 16)),
                (-1, raw_ch(255, 16)),
            ],
        },
        LRec {
            name: "RigFolder",
            bounds: [0, 0, 0, 0],
            blend: b"pass",
            clipping: 0,
            flags: 0,
            extra: lsct(1),
            channels: vec![
                (0, raw_ch(0, 0)),
                (1, raw_ch(0, 0)),
                (2, raw_ch(0, 0)),
                (-1, raw_ch(0, 0)),
            ],
        },
    ];

    let mut linfo = Vec::new();
    linfo.extend_from_slice(&(layers.len() as i16).to_be_bytes());
    for l in &layers {
        for b in l.bounds {
            linfo.extend_from_slice(&b.to_be_bytes());
        }
        linfo.extend_from_slice(&(l.channels.len() as u16).to_be_bytes());
        for (cid, blob) in &l.channels {
            linfo.extend_from_slice(&cid.to_be_bytes());
            linfo.extend_from_slice(&(blob.len() as u32).to_be_bytes());
        }
        linfo.extend_from_slice(b"8BIM");
        linfo.extend_from_slice(l.blend);
        linfo.push(255);
        linfo.push(l.clipping);
        linfo.push(l.flags);
        linfo.push(0);

        let mut extra = Vec::new();
        extra.extend_from_slice(&0u32.to_be_bytes());
        extra.extend_from_slice(&0u32.to_be_bytes());
        let nb = l.name.as_bytes();
        extra.push(nb.len() as u8);
        extra.extend_from_slice(nb);
        let pad = (4 - ((1 + nb.len()) % 4)) % 4;
        extra.extend(std::iter::repeat_n(0u8, pad));
        extra.extend_from_slice(&l.extra);

        linfo.extend_from_slice(&(extra.len() as u32).to_be_bytes());
        linfo.extend_from_slice(&extra);
    }
    for l in &layers {
        for (_, blob) in &l.channels {
            linfo.extend_from_slice(blob);
        }
    }
    let mut lsection = Vec::new();
    lsection.extend_from_slice(&(linfo.len() as u32).to_be_bytes());
    lsection.extend_from_slice(&linfo);
    out.extend_from_slice(&(lsection.len() as u32).to_be_bytes());
    out.extend_from_slice(&lsection);
    out.extend_from_slice(&0u16.to_be_bytes());
    out.extend(std::iter::repeat_n(
        128u8,
        (canvas_w * canvas_h * 4) as usize,
    ));
    out
}

fn make_ase_bytes() -> Vec<u8> {
    let mut ase = Vec::new();
    ase.extend_from_slice(b"ASEF");
    ase.extend_from_slice(&1u16.to_be_bytes());
    ase.extend_from_slice(&0u16.to_be_bytes());
    ase.extend_from_slice(&1u32.to_be_bytes());
    let mut blk = Vec::new();
    let name_utf16: [u16; 5] = [b'G' as u16, b'o' as u16, b'l' as u16, b'd' as u16, 0];
    blk.extend_from_slice(&(name_utf16.len() as u16).to_be_bytes());
    for u in name_utf16 {
        blk.extend_from_slice(&u.to_be_bytes());
    }
    blk.extend_from_slice(b"RGB ");
    blk.extend_from_slice(&1.0f32.to_be_bytes());
    blk.extend_from_slice(&0.75f32.to_be_bytes());
    blk.extend_from_slice(&0.25f32.to_be_bytes());
    blk.extend_from_slice(&0u16.to_be_bytes());
    ase.extend_from_slice(&0x0001u16.to_be_bytes());
    ase.extend_from_slice(&(blk.len() as u32).to_be_bytes());
    ase.extend_from_slice(&blk);
    ase
}

#[test]
fn professional_imports_via_finder_drop_and_menus_preserve_hierarchy_placement_undo_and_export() {
    let temp = std::env::temp_dir().join(format!(
        "neoflash-editor-pro-imports-{}",
        std::process::id()
    ));
    let _ = std::fs::remove_dir_all(&temp);
    std::fs::create_dir_all(&temp).unwrap();

    let ctx = egui::Context::default();
    let mut base_project = Project::blank();
    base_project.name = "AuthoringHost".into();
    base_project.width = 960;
    base_project.height = 540;
    base_project.fps = 30;
    base_project.background = [18, 22, 28, 255];
    base_project.symbols[0].timeline.frame_count = 1;

    let mut editor = Editor::from_project(&ctx, base_project);
    editor.set_tool(Tool::Pen);
    editor.history.clear();
    let before = editor.project.clone();

    let mapping =
        crate::stage_mapping::StageMapping::try_new([1.2, 0.1, -0.2, 0.8, 40.0, 20.0]).unwrap();
    let origin = egui::pos2(50.0, 70.0);
    editor.zoom = 1.5;
    let local = egui::pos2(200.0, 140.0);
    let screen = mapping.edit_to_screen(origin, editor.zoom, local);
    let area = egui::Rect::from_min_size(egui::Pos2::ZERO, egui::vec2(800.0, 600.0));

    // 1. Finder drop of PSD onto Stage at pointer coordinates
    let psd_path = temp.join("HeroRig.psd");
    std::fs::write(&psd_path, make_hierarchical_psd_bytes(60, 40)).unwrap();
    let raw_psd = egui::RawInput {
        screen_rect: Some(area),
        events: vec![egui::Event::PointerMoved(screen)],
        dropped_files: vec![egui::DroppedFile {
            path: Some(psd_path.clone()),
            ..Default::default()
        }],
        ..Default::default()
    };
    let _ = ctx.run(raw_psd, |ctx| {
        egui::CentralPanel::default().show(ctx, |ui| {
            editor.stage_file_drop(ui, area, origin, mapping);
        });
    });

    // Open-document identity and sticky tool are preserved
    assert_eq!(editor.tool, Tool::Pen);
    assert_eq!(editor.project.name, "AuthoringHost");
    assert_eq!(editor.project.width, 960);
    assert_eq!(editor.project.height, 540);
    assert_eq!(editor.project.fps, 30);
    assert_eq!(editor.project.background, [18, 22, 28, 255]);
    assert_eq!(editor.project.root, before.root);
    assert!(
        editor
            .status
            .contains("[psd-adjustment-layer-approximated]"),
        "PSD approximation warning must be reported to Output/status: {}",
        editor.status
    );

    let psd_sym = editor
        .project
        .symbols
        .iter()
        .find(|s| s.name == "HeroRig")
        .expect("HeroRig symbol created in Library");
    assert!(
        psd_sym
            .timeline
            .layers
            .iter()
            .any(|l| l.name == "RigFolder" && l.properties.role == LayerRole::Folder)
    );
    let layers = &psd_sym.timeline.layers;
    let base = layers.iter().find(|l| l.name == "MaskBase").unwrap();
    let clipped = layers.iter().find(|l| l.name == "ClippedMul").unwrap();
    let mask = layers
        .iter()
        .find(|l| clipped.properties.mask.as_ref() == Some(&l.id))
        .expect("Clipping must keep the original base visible and refer to a separate mask");
    assert_eq!(base.properties.role, LayerRole::Normal);
    assert_eq!(mask.properties.role, LayerRole::Mask);
    assert_eq!(base.properties.parent, mask.properties.parent);
    assert_eq!(
        base.keyframes[0].elements[0].kind,
        mask.keyframes[0].elements[0].kind
    );
    assert_eq!(clipped.properties.blend_mode, BlendMode::Multiply);
    let placed_psd = editor
        .symbol()
        .timeline
        .layers
        .iter()
        .flat_map(|l| &l.keyframes)
        .flat_map(|k| &k.elements)
        .find(|el| {
            matches!(&el.kind, ElementKind::Instance { symbol_id, .. } if *symbol_id == psd_sym.id)
        })
        .expect("PSD symbol instance placed on Stage");
    assert!((placed_psd.transform.x - (f64::from(local.x) - 30.0)).abs() < 1e-4);
    assert!((placed_psd.transform.y - (f64::from(local.y) - 20.0)).abs() < 1e-4);
    editor.project.validate().unwrap();

    // Single Undo restores exact prior project
    editor.undo();
    assert_eq!(editor.project, before);

    // 2. Finder drop of numbered PNG sequence with gap hold (walk_0001, walk_0002, walk_0004)
    let f1 = temp.join("walk_0001.png");
    let f2 = temp.join("walk_0002.png");
    let f4 = temp.join("walk_0004.png");
    std::fs::write(&f1, make_png_bytes(40, 30, [255, 0, 0, 255])).unwrap();
    std::fs::write(&f2, make_png_bytes(40, 30, [0, 255, 0, 255])).unwrap();
    std::fs::write(&f4, make_png_bytes(40, 30, [0, 0, 255, 255])).unwrap();

    let raw_seq = egui::RawInput {
        screen_rect: Some(area),
        events: vec![egui::Event::PointerMoved(screen)],
        dropped_files: vec![
            egui::DroppedFile {
                path: Some(f1.clone()),
                ..Default::default()
            },
            egui::DroppedFile {
                path: Some(f2.clone()),
                ..Default::default()
            },
            egui::DroppedFile {
                path: Some(f4.clone()),
                ..Default::default()
            },
        ],
        ..Default::default()
    };
    let _ = ctx.run(raw_seq, |ctx| {
        egui::CentralPanel::default().show(ctx, |ui| {
            editor.stage_file_drop(ui, area, origin, mapping);
        });
    });

    assert!(
        editor.status.contains("[sequence-missing-frame]"),
        "Gap warning must be reported: {}",
        editor.status
    );
    let seq_sym = editor
        .project
        .symbols
        .iter()
        .find(|s| s.name == "walk")
        .expect("walk sequence symbol created");
    assert_eq!(seq_sym.timeline.frame_count, 4);
    assert_eq!(seq_sym.timeline.layers[0].keyframes.len(), 3);
    assert_eq!(editor.symbol().timeline.frame_count, 4);
    let placed_seq = editor
        .symbol()
        .timeline
        .layers
        .iter()
        .flat_map(|l| &l.keyframes)
        .flat_map(|k| &k.elements)
        .find(|el| {
            matches!(
                &el.kind,
                ElementKind::Instance {
                    symbol_id,
                    playback: InstancePlayback::Loop,
                } if *symbol_id == seq_sym.id
            )
        })
        .expect("looping sequence instance placed on Stage");
    assert!((placed_seq.transform.x - (f64::from(local.x) - 20.0)).abs() < 1e-4);
    assert!((placed_seq.transform.y - (f64::from(local.y) - 15.0)).abs() < 1e-4);
    editor.project.validate().unwrap();

    editor.undo();
    assert_eq!(editor.project, before);

    // 3. PDF/AI and FXG 2.0 imports + ACT/CLR/ASE palettes, then save/reopen and HTML5 export
    let pdf_path = temp.join("VectorCard.ai");
    let pdf_bytes = b"%PDF-1.4\n\
        1 0 obj << /Type /Page /MediaBox [0 0 100 80] >> endobj\n\
        2 0 obj << /Length 160 >>\n\
        stream\n\
        /CardLayer BDC\n\
        q 0 0 100 80 re W n 0.2 0.6 0.9 rg 10 10 m 90 10 l 90 70 l h f BT /F1 14 Tf 10 20 Td (Card) Tj ET Q\n\
        EMC\n\
        endstream\n\
        endobj\n";
    std::fs::write(&pdf_path, pdf_bytes).unwrap();

    let fxg_path = temp.join("IconPack.fxg");
    let fxg_xml = r##"<?xml version="1.0" encoding="utf-8"?>
<Graphic version="2.0" viewWidth="80" viewHeight="60" xmlns="http://ns.adobe.com/fxg/2008">
  <Library>
<Definition name="StarSub">
  <Ellipse width="20" height="20"><fill><SolidColor color="#FFAA00"/></fill></Ellipse>
</Definition>
  </Library>
  <Group id="IconGroup">
<Rect x="0" y="0" width="80" height="60"><fill><SolidColor color="#113355"/></fill></Rect>
<StarSub x="20" y="20"/>
  </Group>
</Graphic>"##;
    std::fs::write(&fxg_path, fxg_xml).unwrap();

    let act_path = temp.join("Theme.act");
    std::fs::write(
        &act_path,
        neoflash_import::export_act_palette(&[GlobalSwatch {
            id: "act-1".into(),
            name: "Crimson".into(),
            color: [210, 30, 50, 255],
        }]),
    )
    .unwrap();
    let clr_path = temp.join("Theme.clr");
    std::fs::write(
        &clr_path,
        neoflash_import::export_clr_palette(&[GlobalSwatch {
            id: "clr-1".into(),
            name: "Teal".into(),
            color: [20, 180, 170, 255],
        }]),
    )
    .unwrap();
    let ase_path = temp.join("Theme.ase");
    std::fs::write(&ase_path, make_ase_bytes()).unwrap();

    editor
        .import_graphics_paths(
            &[
                psd_path.clone(),
                pdf_path.clone(),
                fxg_path.clone(),
                act_path.clone(),
                clr_path.clone(),
                ase_path.clone(),
            ],
            Some([200.0, 140.0]),
        )
        .expect("combined batch import succeeds");
    assert_eq!(editor.project.name, "AuthoringHost");
    assert!(editor.project.symbols.iter().any(|s| s.name == "HeroRig"));
    assert!(
        editor
            .project
            .symbols
            .iter()
            .any(|s| s.name == "VectorCard")
    );
    assert!(editor.project.symbols.iter().any(|s| s.name == "IconPack"));
    assert!(editor.project.symbols.iter().any(|s| s.name == "StarSub"));
    assert_eq!(editor.project.custom_swatches().len(), 3);
    assert_eq!(editor.project.global_swatches().len(), 3);

    // Save/reopen round-trip and HTML5 export (`neoflash_export::export_project`)
    let saved_json = editor
        .project
        .to_json()
        .expect("serialize imported project");
    let reopened = Project::from_json(&saved_json).expect("reopen imported project");
    reopened.validate().expect("reopened project validates");
    assert_eq!(reopened, editor.project);
    let runtime_dir = temp.join("runtime");
    std::fs::create_dir_all(&runtime_dir).unwrap();
    std::fs::write(
        runtime_dir.join("neoflash_web.js"),
        "globalThis.NeoFlashWasm = {};",
    )
    .unwrap();
    std::fs::write(
        runtime_dir.join("neoflash_web_bg.wasm"),
        b"\0asm\x01\x00\x00\x00",
    )
    .unwrap();
    let html_out = temp.join("html5-out");
    let index_path = neoflash_export::export_project(&reopened, &html_out, &runtime_dir)
        .expect("HTML5 export succeeds");
    assert!(index_path.exists());

    // Single Undo reverts the entire combined import batch
    editor.undo();
    assert_eq!(editor.project, before);

    // 4. Atomic failure on malformed inputs leaves `editor.project` completely untouched
    let bad_psd = temp.join("corrupt.psd");
    std::fs::write(&bad_psd, b"8BPS\x00\x01truncated").unwrap();
    let err_psd = editor
        .import_graphics_paths(std::slice::from_ref(&bad_psd), Some([100.0, 100.0]))
        .expect_err("truncated PSD must fail");
    assert!(err_psd.contains("corrupt.psd"), "{err_psd}");
    assert_eq!(editor.project, before);

    let bad_seq_2 = temp.join("walk_0002.png");
    std::fs::write(&bad_seq_2, b"NOT_A_PNG_FRAME").unwrap();
    let err_seq = editor
        .import_graphics_paths(&[f1.clone(), bad_seq_2], Some([100.0, 100.0]))
        .expect_err("corrupt sequence frame must fail atomically");
    assert!(err_seq.contains("sequence-unreadable-frame"), "{err_seq}");
    assert_eq!(editor.project, before);

    let bad_pdf = temp.join("empty.pdf");
    std::fs::write(&bad_pdf, b"%PDF-1.4\n1 0 obj << >> endobj\n").unwrap();
    let err_pdf = editor
        .import_graphics_paths(std::slice::from_ref(&bad_pdf), None)
        .expect_err("empty PDF must fail atomically");
    assert!(err_pdf.contains("pdf-no-vector-content"), "{err_pdf}");
    assert_eq!(editor.project, before);

    let bad_fxg = temp.join("broken.fxg");
    std::fs::write(&bad_fxg, b"<Graphic version='2.0'><unclosed").unwrap();
    let err_fxg = editor
        .import_graphics_paths(std::slice::from_ref(&bad_fxg), None)
        .expect_err("malformed FXG must fail atomically");
    assert!(err_fxg.contains("broken.fxg"), "{err_fxg}");
    assert_eq!(editor.project, before);

    let bad_ase = temp.join("broken.ase");
    std::fs::write(&bad_ase, b"ASEF\x00").unwrap();
    let err_ase = editor
        .import_palette_paths(std::slice::from_ref(&bad_ase))
        .expect_err("truncated ASE must fail atomically");
    assert!(err_ase.contains("broken.ase"), "{err_ase}");
    assert_eq!(editor.project, before);

    let _ = std::fs::remove_dir_all(&temp);
}

#[test]
fn over_limit_numbered_sequence_fails_atomically_before_decoding() {
    let temp = std::env::temp_dir().join(format!(
        "neoflash-editor-sequence-bounds-{}-{}",
        std::process::id(),
        new_id("test")
    ));
    std::fs::create_dir_all(&temp).unwrap();
    let oversized = temp.join("bounded_0001.png");
    std::fs::File::create(&oversized)
        .unwrap()
        .set_len(MAX_RESOURCE_BYTES as u64 + 1)
        .unwrap();
    let valid = temp.join("bounded_0002.png");
    std::fs::write(&valid, make_png_bytes(2, 2, [10, 20, 30, 255])).unwrap();

    let ctx = egui::Context::default();
    let mut editor = Editor::from_project(&ctx, Project::blank());
    editor.history.clear();
    let project_before = editor.project.clone();
    let saved_before = editor.saved_project.clone();
    let selection_before = editor.selection.clone();
    let dirty_before = editor.dirty();

    let error = editor
        .import_graphics_paths(&[oversized, valid], Some([25.0, 30.0]))
        .expect_err("oversized sequence frame must be rejected");
    assert!(error.contains("resource limit"), "{error}");
    assert_eq!(editor.project, project_before);
    assert_eq!(editor.saved_project, saved_before);
    assert_eq!(editor.selection, selection_before);
    assert_eq!(editor.dirty(), dirty_before);
    assert!(!editor.history.can_undo());

    let _ = std::fs::remove_dir_all(&temp);
}

#[test]
fn mixed_font_and_invalid_asset_import_is_byte_atomic_without_undo() {
    let temp = std::env::temp_dir().join(format!(
        "neoflash-editor-mixed-font-atomic-{}-{}",
        std::process::id(),
        new_id("test")
    ));
    std::fs::create_dir_all(&temp).unwrap();
    let font = temp.join("Inter-Regular.ttf");
    std::fs::copy(
        std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("../neoflash-ui/assets/fonts/Inter-Regular.ttf"),
        &font,
    )
    .unwrap();
    let invalid_graphic = temp.join("broken.png");
    std::fs::write(&invalid_graphic, b"not a PNG").unwrap();
    let invalid_palette = temp.join("broken.ase");
    std::fs::write(&invalid_palette, b"ASEF\0").unwrap();

    let ctx = egui::Context::default();
    let mut editor = Editor::from_project(&ctx, Project::blank());
    editor.history.clear();
    let before = editor.project.to_json().unwrap();

    for invalid in [&invalid_graphic, &invalid_palette] {
        let error = editor
            .import_graphics_to_library_paths(&[font.clone(), invalid.clone()])
            .expect_err("a malformed palette/graphic must reject its mixed font batch");
        assert!(!error.trim().is_empty());
        assert_eq!(
            editor.project.to_json().unwrap(),
            before,
            "failed mixed import must leave the serialized project byte-identical"
        );
        assert_eq!(
            editor.history.undo_len(),
            0,
            "failed mixed import must not add a partial font Undo entry"
        );
    }

    let _ = std::fs::remove_dir_all(&temp);
}

#[test]
fn mixed_swc_font_palette_graphic_and_invalid_audio_leave_no_partial_state() {
    let temp = std::env::temp_dir().join(format!(
        "neoflash-editor-mixed-import-failure-{}-{}",
        std::process::id(),
        new_id("test")
    ));
    std::fs::create_dir_all(&temp).unwrap();
    let swc = write_test_swc(&temp);
    let font = temp.join("Inter-Regular.ttf");
    std::fs::copy(
        std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("../neoflash-ui/assets/fonts/Inter-Regular.ttf"),
        &font,
    )
    .unwrap();
    let palette = temp.join("Theme.ase");
    std::fs::write(&palette, make_ase_bytes()).unwrap();
    let graphic = temp.join("poster.png");
    std::fs::write(&graphic, make_png_bytes(4, 4, [20, 120, 220, 255])).unwrap();
    let invalid_audio = temp.join("oversized.wav");
    std::fs::File::create(&invalid_audio)
        .unwrap()
        .set_len(MAX_RESOURCE_BYTES as u64 + 1)
        .unwrap();

    let ctx = egui::Context::default();
    let mut editor = Editor::from_project(&ctx, Project::blank());
    editor.history.clear();
    let project_before = editor.project.to_json().unwrap();
    let sources_before = editor.timeline_audio.source_paths.clone();
    let output_before = editor.output.len();
    let resource_selection_before = editor.resource_panel.selected.clone();

    let error = editor
        .import_graphics_paths(
            &[swc, font, invalid_audio, palette, graphic],
            Some([120.0, 80.0]),
        )
        .expect_err("an invalid late category must reject the complete mixed import");
    assert!(!error.trim().is_empty());
    assert_eq!(editor.project.to_json().unwrap(), project_before);
    assert_eq!(editor.history.undo_len(), 0);
    assert_eq!(editor.timeline_audio.source_paths, sources_before);
    assert_eq!(editor.output.len(), output_before);
    assert_eq!(editor.resource_panel.selected, resource_selection_before);

    let _ = std::fs::remove_dir_all(&temp);
}

#[test]
fn late_graphic_capacity_failure_does_not_leak_audio_attachment_or_source_path() {
    let temp = std::env::temp_dir().join(format!(
        "neoflash-editor-mixed-import-capacity-{}-{}",
        std::process::id(),
        new_id("test")
    ));
    std::fs::create_dir_all(&temp).unwrap();
    let wav = write_test_wav(&temp);
    let graphic = temp.join("poster.png");
    std::fs::write(&graphic, make_png_bytes(4, 4, [20, 120, 220, 255])).unwrap();

    let mut project = Project::blank();
    for index in 0..(MAX_RESOURCES - 1) {
        project.resources.push(
            ResourceUnit::from_bytes(
                format!("padding-{index}"),
                format!("padding/{index:04}.txt"),
                "text/plain",
                &[],
            )
            .unwrap(),
        );
    }
    crate::timeline_commands::upgrade_all_format_versions(&mut project);
    project.validate().unwrap();
    let ctx = egui::Context::default();
    let mut editor = Editor::from_project(&ctx, project);
    editor.history.clear();
    let project_before = editor.project.to_json().unwrap();
    let sources_before = editor.timeline_audio.source_paths.clone();
    let output_before = editor.output.len();

    let error = editor
        .import_graphics_paths(&[wav, graphic], Some([120.0, 80.0]))
        .expect_err("the final graphic must exceed the combined resource count");
    assert!(!error.trim().is_empty());
    assert_eq!(editor.project.to_json().unwrap(), project_before);
    assert_eq!(editor.history.undo_len(), 0);
    assert_eq!(editor.timeline_audio.source_paths, sources_before);
    assert_eq!(editor.output.len(), output_before);
    assert!(
        editor.symbol().timeline.layers[0].keyframes[0]
            .sound
            .is_none()
    );

    let _ = std::fs::remove_dir_all(&temp);
}

#[test]
fn mixed_swc_audio_font_palette_and_graphic_import_is_one_undo() {
    let temp = std::env::temp_dir().join(format!(
        "neoflash-editor-mixed-import-success-{}-{}",
        std::process::id(),
        new_id("test")
    ));
    std::fs::create_dir_all(&temp).unwrap();
    let swc = write_test_swc(&temp);
    let wav = write_test_wav(&temp);
    let font = temp.join("Inter-Regular.ttf");
    std::fs::copy(
        std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("../neoflash-ui/assets/fonts/Inter-Regular.ttf"),
        &font,
    )
    .unwrap();
    let palette = temp.join("Theme.ase");
    std::fs::write(&palette, make_ase_bytes()).unwrap();
    let graphic = temp.join("poster.png");
    std::fs::write(&graphic, make_png_bytes(4, 4, [20, 120, 220, 255])).unwrap();

    let ctx = egui::Context::default();
    let mut editor = Editor::from_project(&ctx, Project::blank());
    editor.history.clear();
    let project_before = editor.project.to_json().unwrap();
    editor
        .import_graphics_paths(
            &[swc, wav.clone(), font, palette, graphic],
            Some([120.0, 80.0]),
        )
        .expect("all mixed categories should commit together");

    assert_eq!(editor.history.undo_len(), 1);
    assert!(
        editor
            .project
            .sources
            .iter()
            .any(|source| source.path.ends_with("com/example/BadgeClip.as"))
    );
    assert!(
        editor
            .project
            .resources
            .iter()
            .any(|unit| unit.media_type.starts_with("font/"))
    );
    assert!(
        editor
            .project
            .resources
            .iter()
            .any(|unit| unit.path == "fonts/embedding.json")
    );
    let audio_id = editor
        .project
        .resources
        .iter()
        .find(|unit| unit.path == "click.wav" && unit.media_type == "audio/wav")
        .unwrap()
        .id
        .clone();
    assert_eq!(
        editor.timeline_audio.source_paths.get(&audio_id),
        Some(&wav)
    );
    assert_eq!(
        editor.symbol().timeline.layers[0].keyframes[0]
            .sound
            .as_ref()
            .map(|sound| &sound.resource),
        Some(&audio_id)
    );
    assert!(
        editor
            .project
            .global_swatches()
            .iter()
            .any(|swatch| swatch.name == "Gold")
    );
    let poster = editor
        .project
        .symbols
        .iter()
        .find(|symbol| symbol.name == "poster")
        .expect("graphic symbol");
    assert!(
        editor.symbol().timeline.layers[0].keyframes[0]
            .elements
            .iter()
            .any(|element| matches!(
                &element.kind,
                ElementKind::Instance { symbol_id, .. } if symbol_id == &poster.id
            ))
    );
    assert!(
        editor
            .output
            .events()
            .iter()
            .any(|event| event.message.contains("Linked SWC 'badge_kit'"))
    );
    editor.project.validate().unwrap();

    editor.undo();
    assert_eq!(editor.project.to_json().unwrap(), project_before);
    assert_eq!(editor.history.undo_len(), 0);

    let _ = std::fs::remove_dir_all(&temp);
}

#[test]
fn figma_swf_tiff_and_avi_imports_preserve_layers_undo_and_export() {
    let temp = std::env::temp_dir().join(format!(
        "neoflash-editor-t247-t249-{}-{}",
        std::process::id(),
        new_id("test")
    ));
    std::fs::create_dir_all(&temp).unwrap();

    // 1. Author a layered `.figma.json` file with background rectangle, vector path, and text
    let figma_path = temp.join("HeroBanner.figma.json");
    std::fs::write(
        &figma_path,
        r#"{
          "name": "HeroBanner",
          "document": {
            "id": "0:0",
            "type": "DOCUMENT",
            "children": [{
              "id": "0:1",
              "name": "Page 1",
              "type": "CANVAS",
              "children": [{
                "id": "1:1",
                "name": "HeroBanner",
                "type": "FRAME",
                "absoluteBoundingBox": { "x": 0, "y": 0, "width": 320, "height": 180 },
                "fills": [{ "type": "SOLID", "color": { "r": 0.1, "g": 0.12, "b": 0.2, "a": 1.0 } }],
                "children": [
                  {
                    "id": "1:2",
                    "name": "AccentBar",
                    "type": "RECTANGLE",
                    "absoluteBoundingBox": { "x": 16, "y": 16, "width": 120, "height": 32 },
                    "fills": [{ "type": "SOLID", "color": { "r": 0.95, "g": 0.45, "b": 0.15, "a": 1.0 } }]
                  },
                  {
                    "id": "1:3",
                    "name": "TitleText",
                    "type": "TEXT",
                    "characters": "NEOFLASH FIGMA",
                    "absoluteBoundingBox": { "x": 16, "y": 64, "width": 240, "height": 40 },
                    "style": { "fontFamily": "Inter", "fontSize": 20 },
                    "fills": [{ "type": "SOLID", "color": { "r": 1.0, "g": 1.0, "b": 1.0, "a": 1.0 } }]
                  }
                ]
              }]
            }]
          }
        }"#,
    )
    .unwrap();

    // 2. Build a valid minimal SWF and TIFF + BMP + WebP rasters + MJPEG AVI video
    let mut swf_proj = Project::blank();
    swf_proj.name = "MiniClip".into();
    swf_proj.symbols[0].timeline.layers[0].keyframes[0]
        .elements
        .push(Element {
            id: new_id("rect"),
            name: "Box".into(),
            kind: ElementKind::Rectangle {
                width: 48.0,
                height: 36.0,
                fill: [40, 190, 140, 255],
                stroke: [0, 0, 0, 0],
                stroke_width: 0.0,
            },
            ..Element::default()
        });
    let (swf_bytes, _) = neoflash_export::publish_swf_bytes(
        &swf_proj,
        &neoflash_export::SwfPublishOptions::default(),
    )
    .expect("compile minimal SWF fixture");
    let swf_path = temp.join("MiniClip.swf");
    std::fs::write(&swf_path, &swf_bytes).unwrap();

    let rgba_img = image::RgbaImage::from_pixel(12, 8, image::Rgba([220, 80, 120, 255]));
    let tiff_path = temp.join("Poster.tiff");
    {
        let mut cursor = std::io::Cursor::new(Vec::new());
        image::DynamicImage::ImageRgba8(rgba_img.clone())
            .write_to(&mut cursor, image::ImageFormat::Tiff)
            .unwrap();
        std::fs::write(&tiff_path, cursor.into_inner()).unwrap();
    }
    let bmp_path = temp.join("Badge.bmp");
    {
        let mut cursor = std::io::Cursor::new(Vec::new());
        image::DynamicImage::ImageRgba8(rgba_img.clone())
            .write_to(&mut cursor, image::ImageFormat::Bmp)
            .unwrap();
        std::fs::write(&bmp_path, cursor.into_inner()).unwrap();
    }
    let webp_path = temp.join("Sticker.webp");
    {
        let mut cursor = std::io::Cursor::new(Vec::new());
        image::DynamicImage::ImageRgba8(rgba_img)
            .write_to(&mut cursor, image::ImageFormat::WebP)
            .unwrap();
        std::fs::write(&webp_path, cursor.into_inner()).unwrap();
    }

    let jpeg_frames: Vec<Vec<u8>> = [[240, 60, 60], [60, 220, 120], [60, 120, 240]]
        .into_iter()
        .map(|rgb| {
            let frame = image::RgbImage::from_pixel(24, 16, image::Rgb(rgb));
            let mut cur = std::io::Cursor::new(Vec::new());
            image::DynamicImage::ImageRgb8(frame)
                .write_to(&mut cur, image::ImageFormat::Jpeg)
                .unwrap();
            cur.into_inner()
        })
        .collect();
    let avi_bytes = neoflash_core::avi::build_minimal_mjpeg_avi(24, 16, 12, &jpeg_frames, None);
    let avi_path = temp.join("Teaser.avi");
    std::fs::write(&avi_path, &avi_bytes).unwrap();

    let ctx = egui::Context::default();
    let mut editor = Editor::from_project(&ctx, Project::blank());
    editor.history.clear();
    let initial = editor.project.clone();

    // Import Figma + TIFF + BMP + WebP + SWF #1 in one transaction
    editor
        .import_graphics_paths(
            &[
                figma_path.clone(),
                tiff_path.clone(),
                bmp_path.clone(),
                webp_path.clone(),
                swf_path.clone(),
            ],
            Some([200.0, 150.0]),
        )
        .expect("import Figma, TIFF, BMP, WebP, and SWF #1");

    // Import the exact same SWF a second time to verify zero symbol/layer/element ID collisions
    editor
        .import_graphics_paths(std::slice::from_ref(&swf_path), Some([260.0, 180.0]))
        .expect("second SWF import succeeds without ID collisions");

    let hero_sym = editor
        .project
        .symbols
        .iter()
        .find(|s| s.name == "HeroBanner")
        .expect("HeroBanner MovieClip created");
    assert!(
        hero_sym.timeline.layers.len() >= 2,
        "Figma frame decomposed into separate timeline layers"
    );

    // Import AVI video onto the timeline
    let _vid_id = editor
        .import_video_path_at(&ctx, &avi_path, [160.0, 120.0])
        .expect("import AVI video onto Stage");
    editor
        .project
        .validate()
        .expect("project with Figma, repeated SWF, TIFF/BMP/WebP, and AVI validates");

    // Verify pure-Rust offline video decoder handles the imported AVI bytes
    let decoded_avi = neoflash_export::video::decode_video_stream_bytes(
        "Teaser.avi",
        "video/x-msvideo",
        &avi_bytes,
    )
    .expect("pure-Rust AVI offline video decode");
    assert_eq!(decoded_avi.width, 24);
    assert_eq!(decoded_avi.height, 16);
    assert_eq!(decoded_avi.frames.len(), 3);

    // Save/reopen roundtrip + HTML5 export
    let json = editor.project.to_json().expect("serialize project");
    let reopened = Project::from_json(&json).expect("deserialize project");
    reopened.validate().expect("reopened project validates");

    let runtime_dir = temp.join("runtime");
    std::fs::create_dir_all(&runtime_dir).unwrap();
    std::fs::write(
        runtime_dir.join("neoflash_web.js"),
        "globalThis.NeoFlashWasm = {};",
    )
    .unwrap();
    std::fs::write(
        runtime_dir.join("neoflash_web_bg.wasm"),
        b"\0asm\x01\x00\x00\x00",
    )
    .unwrap();
    let html_out = temp.join("html5-out");
    let index_path = neoflash_export::export_project(&reopened, &html_out, &runtime_dir)
        .expect("HTML5 export succeeds with Figma + AVI + TIFF/BMP/WebP + SWF");
    assert!(index_path.exists());

    // Three Undos restore exact initial project state
    editor.undo();
    editor.undo();
    editor.undo();
    assert_eq!(editor.project, initial);

    let _ = std::fs::remove_dir_all(&temp);
}

fn build_stored_zip(entries: &[(&str, &[u8])]) -> Vec<u8> {
    fn crc32(data: &[u8]) -> u32 {
        let mut crc = 0xFFFF_FFFFu32;
        for &b in data {
            crc ^= u32::from(b);
            for _ in 0..8 {
                let mask = (crc & 1).wrapping_neg();
                crc = (crc >> 1) ^ (0xEDB8_8320 & mask);
            }
        }
        !crc
    }

    let mut out = Vec::new();
    let mut central = Vec::new();
    for &(name, data) in entries {
        let offset = out.len() as u32;
        let crc = crc32(data);
        let len = data.len() as u32;
        let name_bytes = name.as_bytes();
        let name_len = name_bytes.len() as u16;

        out.extend_from_slice(b"PK\x03\x04");
        out.extend_from_slice(&20u16.to_le_bytes());
        out.extend_from_slice(&0u16.to_le_bytes());
        out.extend_from_slice(&0u16.to_le_bytes()); // store
        out.extend_from_slice(&0u16.to_le_bytes());
        out.extend_from_slice(&0u16.to_le_bytes());
        out.extend_from_slice(&crc.to_le_bytes());
        out.extend_from_slice(&len.to_le_bytes());
        out.extend_from_slice(&len.to_le_bytes());
        out.extend_from_slice(&name_len.to_le_bytes());
        out.extend_from_slice(&0u16.to_le_bytes());
        out.extend_from_slice(name_bytes);
        out.extend_from_slice(data);

        central.extend_from_slice(b"PK\x01\x02");
        central.extend_from_slice(&20u16.to_le_bytes());
        central.extend_from_slice(&20u16.to_le_bytes());
        central.extend_from_slice(&0u16.to_le_bytes());
        central.extend_from_slice(&0u16.to_le_bytes());
        central.extend_from_slice(&0u16.to_le_bytes());
        central.extend_from_slice(&0u16.to_le_bytes());
        central.extend_from_slice(&crc.to_le_bytes());
        central.extend_from_slice(&len.to_le_bytes());
        central.extend_from_slice(&len.to_le_bytes());
        central.extend_from_slice(&name_len.to_le_bytes());
        central.extend_from_slice(&0u16.to_le_bytes());
        central.extend_from_slice(&0u16.to_le_bytes());
        central.extend_from_slice(&0u16.to_le_bytes());
        central.extend_from_slice(&0u16.to_le_bytes());
        central.extend_from_slice(&0u32.to_le_bytes());
        central.extend_from_slice(&offset.to_le_bytes());
        central.extend_from_slice(name_bytes);
    }
    let cd_offset = out.len() as u32;
    let cd_len = central.len() as u32;
    let count = entries.len() as u16;
    out.extend_from_slice(&central);
    out.extend_from_slice(b"PK\x05\x06");
    out.extend_from_slice(&0u16.to_le_bytes());
    out.extend_from_slice(&0u16.to_le_bytes());
    out.extend_from_slice(&count.to_le_bytes());
    out.extend_from_slice(&count.to_le_bytes());
    out.extend_from_slice(&cd_len.to_le_bytes());
    out.extend_from_slice(&cd_offset.to_le_bytes());
    out.extend_from_slice(&0u16.to_le_bytes());
    out
}

fn write_test_swc(temp: &std::path::Path) -> PathBuf {
    let mut swc_source_project = Project::blank();
    let mut badge_symbol = swc_source_project.symbols[0].clone();
    badge_symbol.id = "sym-badge-mc".into();
    badge_symbol.name = "BadgeClip".into();
    badge_symbol.class_name = Some("com.example.BadgeClip".into());
    badge_symbol.timeline.layers[0].keyframes[0]
        .elements
        .push(Element {
            id: "badge-rect".into(),
            name: "Rect".into(),
            transform: Transform::default(),
            kind: ElementKind::Rectangle {
                width: 32.0,
                height: 32.0,
                fill: [40, 160, 240, 255],
                stroke: [0, 0, 0, 0],
                stroke_width: 0.0,
            },
            ..Element::default()
        });
    swc_source_project.symbols.push(badge_symbol);
    let library_swf = temp.join("library.swf");
    neoflash_export::publish_swf_to_path(
        &swc_source_project,
        &library_swf,
        &neoflash_export::SwfPublishOptions {
            profile: neoflash_export::SwfPublishProfile::FlashPlayer10Avm2,
            scriptless_mode: true,
            ..neoflash_export::SwfPublishOptions::default()
        },
    )
    .expect("build library.swf for SWC fixture");
    let library_swf_bytes = std::fs::read(&library_swf).unwrap();
    let badge_png = make_png_bytes(4, 4, [40, 160, 240, 255]);
    let catalog_xml = br#"<?xml version="1.0" encoding="utf-8"?>
<swc xmlns="http://www.adobe.com/flash/swccatalog/9">
  <versions><swc version="1.2"/></versions>
  <features><feature-script-deps/><feature-files/></features>
  <libraries>
<library path="library.swf">
  <script name="com/example/BadgeClip" mod="1700000100">
    <def id="com.example:BadgeClip"/>
    <dep id="flash.display:MovieClip" type="i"/>
  </script>
</library>
  </libraries>
  <files>
<file path="assets/badge.png" mod="1700000100"/>
  </files>
</swc>"#;
    let swc_path = temp.join("badge_kit.swc");
    let swc_bytes = build_stored_zip(&[
        ("catalog.xml", catalog_xml),
        ("library.swf", &library_swf_bytes),
        ("assets/badge.png", &badge_png),
    ]);
    std::fs::write(&swc_path, swc_bytes).unwrap();
    swc_path
}

fn write_test_wav(temp: &std::path::Path) -> PathBuf {
    let wav_path = temp.join("click.wav");
    let pcm_samples: [i16; 8] = [0, 4096, 8192, 4096, 0, -4096, -8192, -4096];
    let data_len = (pcm_samples.len() * 2) as u32;
    let mut wav_bytes = Vec::new();
    wav_bytes.extend_from_slice(b"RIFF");
    wav_bytes.extend_from_slice(&(36 + data_len).to_le_bytes());
    wav_bytes.extend_from_slice(b"WAVEfmt ");
    wav_bytes.extend_from_slice(&16u32.to_le_bytes());
    wav_bytes.extend_from_slice(&1u16.to_le_bytes());
    wav_bytes.extend_from_slice(&1u16.to_le_bytes());
    wav_bytes.extend_from_slice(&44100u32.to_le_bytes());
    wav_bytes.extend_from_slice(&88200u32.to_le_bytes());
    wav_bytes.extend_from_slice(&2u16.to_le_bytes());
    wav_bytes.extend_from_slice(&16u16.to_le_bytes());
    wav_bytes.extend_from_slice(b"data");
    wav_bytes.extend_from_slice(&data_len.to_le_bytes());
    for sample in pcm_samples {
        wav_bytes.extend_from_slice(&sample.to_le_bytes());
    }
    std::fs::write(&wav_path, wav_bytes).unwrap();
    wav_path
}

#[test]
fn audio_files_with_matching_names_keep_distinct_resource_paths_and_sources() {
    let temp = std::env::temp_dir().join(new_id("neoflash-audio-collision"));
    let first = temp.join("first");
    let second = temp.join("second");
    std::fs::create_dir_all(&first).unwrap();
    std::fs::create_dir_all(&second).unwrap();
    let first_wav = write_test_wav(&first);
    let second_wav = second.join("CLICK.WAV");
    std::fs::copy(&first_wav, &second_wav).unwrap();
    let paths = [first_wav, second_wav];
    let ctx = egui::Context::default();

    for attach_to_timeline in [true, false] {
        let original = Project::blank();
        let mut editor = Editor::from_project(&ctx, original.clone());
        editor.history.clear();
        if attach_to_timeline {
            editor
                .import_media_paths(
                    &paths,
                    MediaPlacementMode::Timeline(TimelineDropPlacement {
                        frame: 3,
                        hovered_layer: Some(0),
                    }),
                )
                .unwrap();
        } else {
            editor.import_resource_paths(&paths).unwrap();
        }
        let resources = &editor.project.resources;
        assert_eq!(resources.len(), 2);
        assert_eq!(resources[0].path, "click.wav");
        assert_eq!(resources[1].path, "CLICK-2.WAV");
        for (resource, file) in resources.iter().zip(&paths) {
            assert_eq!(
                editor.timeline_audio.source_paths.get(&resource.id),
                Some(file)
            );
        }
        if attach_to_timeline {
            let mut sounds = editor
                .symbol()
                .timeline
                .layers
                .iter()
                .flat_map(|layer| &layer.keyframes)
                .filter_map(|key| key.sound.as_ref().map(|sound| (key.frame, &sound.resource)));
            assert_eq!(sounds.next(), Some((0, &resources[0].id)));
            assert_eq!(sounds.next(), Some((0, &resources[1].id)));
            assert_eq!(sounds.next(), None);
        }
        editor.project.validate().unwrap();
        assert_eq!(editor.history.undo_len(), 1);
        editor.undo();
        assert_eq!(editor.project, original);
    }

    std::fs::remove_dir_all(temp).unwrap();
}

#[test]
fn t311_swc_linking_and_audio_import_reachability_undo_and_ffmpeg_diagnostics() {
    assert!(crate::app::Editor::is_legacy_flash_path(
        std::path::Path::new("ui_kit.swc")
    ));
    assert!(crate::app::Editor::is_legacy_flash_path(
        std::path::Path::new("Hero.figma.json")
    ));

    let temp = std::env::temp_dir().join(format!(
        "neoflash-editor-t311-swc-audio-{}-{}",
        std::process::id(),
        new_id("test")
    ));
    std::fs::create_dir_all(&temp).unwrap();

    // 1. Build a genuine `.swc` library archive (`catalog.xml` + `library.swf` + `assets/badge.png`).
    let swc_path = write_test_swc(&temp);

    let ctx = egui::Context::default();
    let mut editor = Editor::from_project(&ctx, Project::blank());
    editor.history.clear();
    let initial = editor.project.clone();

    editor
        .import_graphics_to_library_paths(std::slice::from_ref(&swc_path))
        .expect("link SWC into active project via Import to Library");
    assert_eq!(editor.undo_menu_label(), "Undo Link SWC");
    assert!(
        editor
            .project
            .sources
            .iter()
            .any(|s| s.path.ends_with("com/example/BadgeClip.as"))
    );
    assert!(
        editor
            .project
            .resources
            .iter()
            .any(|r| r.path.contains("badge.png") && r.media_type == "image/png")
    );
    editor.project.validate().unwrap();
    editor.undo();
    assert_eq!(editor.project, initial);

    // 2. Build a minimal 16-bit PCM mono WAV and test Stage + Library import + single Undo.
    let wav_path = write_test_wav(&temp);

    editor
        .import_graphics_paths(std::slice::from_ref(&wav_path), Some([120.0, 80.0]))
        .expect("import WAV to Stage attaches frame sound");
    assert_eq!(editor.undo_menu_label(), "Undo Import audio");
    assert!(
        editor
            .project
            .resources
            .iter()
            .any(|r| r.path == "click.wav" && r.media_type == "audio/wav")
    );
    assert!(
        editor.symbol().timeline.layers[0].keyframes[0]
            .sound
            .is_some(),
        "importing audio to Stage on an editable layer must attach FrameSound"
    );
    editor.project.validate().unwrap();
    editor.undo();
    assert_eq!(editor.project, initial);

    editor
        .import_graphics_to_library_paths(std::slice::from_ref(&wav_path))
        .expect("import WAV to Library");
    assert!(
        editor
            .project
            .resources
            .iter()
            .any(|r| r.path == "click.wav" && r.media_type == "audio/wav")
    );
    assert!(
        editor.symbol().timeline.layers[0].keyframes[0]
            .sound
            .is_none(),
        "importing audio to Library must not attach FrameSound to Stage"
    );
    editor.undo();
    assert_eq!(editor.project, initial);

    // 3. `.ogg` without FFmpeg returns an actionable diagnostic and NEVER `application/octet-stream`.
    let ogg_path = temp.join("music.ogg");
    std::fs::write(&ogg_path, b"OggS\x00\x02dummy").unwrap();
    let no_ffmpeg_err = crate::resources::read_audio_resource_with_ffmpeg(
        &ogg_path,
        neoflash_core::MAX_RESOURCE_BYTES,
        None,
    )
    .expect_err("missing FFmpeg must fail cleanly on .ogg");
    assert!(
        no_ffmpeg_err.contains("FFmpeg"),
        "expected actionable FFmpeg message, got: {no_ffmpeg_err}"
    );

    // If FFmpeg is available locally, verify real `.flac` -> 16-bit PCM WAV transcode.
    if let Some(ffmpeg) = neoflash_export::detect_ffmpeg() {
        let flac_path = temp.join("tone.flac");
        let mut cmd = std::process::Command::new(&ffmpeg);
        neoflash_export::configure_media_subprocess_command(&mut cmd, &ffmpeg);
        let status = cmd
            .args(["-y", "-hide_banner", "-loglevel", "error", "-i"])
            .arg(&wav_path)
            .arg(&flac_path)
            .status();
        if status.is_ok_and(|s| s.success()) && flac_path.is_file() {
            editor
                .import_graphics_to_library_paths(std::slice::from_ref(&flac_path))
                .expect("transcode .flac to 16-bit PCM WAV via FFmpeg");
            let unit = editor
                .project
                .resources
                .iter()
                .find(|r| r.path == "tone.wav")
                .expect("transcoded tone.wav resource");
            assert_eq!(unit.media_type, "audio/wav");
            let decoded = unit.decoded_bytes().unwrap();
            assert!(decoded.starts_with(b"RIFF") && &decoded[8..12] == b"WAVE");
            editor.undo();
        }
    }

    let _ = std::fs::remove_dir_all(&temp);
}
