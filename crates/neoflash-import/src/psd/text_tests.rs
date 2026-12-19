use super::*;
use crate::psd::{PsdImportOptions, PsdLayerMapping, import_psd_bytes};
use neoflash_core::TextFieldState;
use std::path::Path;

fn tysh(text: &str, engine: &[u8]) -> Vec<u8> {
    let mut block = vec![0, 1];
    for v in [0_f64, 2., -2., 0., 0., 12.] {
        block.extend(v.to_be_bytes());
    }
    block.extend(b"\0\x32\0\0\0\x10\0\0\0\0\0\0\0\0TxLr\0\0\0\x02");
    block.extend(b"\0\0\0\0Txt TEXT");
    block.extend((text.encode_utf16().count() as u32 + 1).to_be_bytes());
    for unit in text.encode_utf16().chain([0]) {
        block.extend(unit.to_be_bytes());
    }
    block.extend(b"\0\0\0\x0aEngineDatatdta");
    block.extend((engine.len() as u32).to_be_bytes());
    block.extend(engine);
    block
}

#[test]
fn tysh_decodes_utf16_style_runs_and_rotated_paragraph_bounds() {
    let engine = br#"<< /EngineDict <<
        /Editor << /Text (literal \( /StyleRun \)) >>
        /StyleRun << /RunLengthArray [ 3 3 ] /RunArray [
          << /StyleSheet << /StyleSheetData << /Font 0 /FontSize 40 /Tracking 50
              /Leading 50 /FillColor << /Type 1 /Values [ .5 1 .0 .25 ] >> >> >> >>
          << /StyleSheet << /StyleSheetData << /Font 1 /FontSize 15 /Underline true
              /FillColor << /Type 1 /Values [ 1 0 1 0 ] >> >> >> >>
        ] >>
        /ParagraphRun << /RunArray [ << /ParagraphSheet << /Properties << /Justification 1 >> >> >> ] >>
        /Rendered << /Shapes << /Children [ << /Cookie << /Photoshop << /BoxBounds [ 5 10 205 110 ] >> >> >> ] >> >>
      >> /ResourceDict << /FontSet [ << /Name (Example-BoldItalic) >> << /Name (Other) >> ] >> >>"#;
    let mut info = parse_tysh_block(&tysh("A🙂\rЖ", engine)).unwrap();
    assert_eq!(info.text, "A🙂\nЖ");
    assert_eq!(info.font_family, "Example");
    assert_eq!(info.color, [255, 0, 64, 128]);
    assert_eq!(info.box_bounds, Some([5., 10., 205., 110.]));
    let fmt = info.format.as_ref().unwrap();
    assert!(fmt.bold && fmt.italic);
    assert_eq!(fmt.align, TextAlign::Right);
    assert_eq!(fmt.letter_spacing, 2.);
    assert_eq!(fmt.leading, 2.);
    let record = serde_json::from_value(serde_json::json!({
        "name":"Caption", "top":44,"left":33,"bottom":99,"right":110,
        "blend_key":"norm","opacity":255,"visible":true,"clipping":false,
        "section_divider":"normal","has_vector_mask":false,"has_layer_mask":false,"is_smart_object":false
    })).unwrap();
    let (kind, transform) = info.editable(&record, 0.5);
    assert_eq!((transform.x, transform.y), (-20., 22.));
    assert_eq!(transform.rotation, 90.);
    assert_eq!(transform.scale_x, 2.);
    assert_eq!(transform.alpha, 64. / 255.);
    assert!(matches!(
        kind,
        ElementKind::TextBox {
            width: 200.,
            height: 100.,
            word_wrap: true,
            ..
        }
    ));
    let state = TextFieldState::from_kind(&kind).unwrap();
    state.validate().unwrap();
    assert_eq!(state.format_runs.len(), 2);
    assert_eq!(
        (state.format_runs[1].start, state.format_runs[1].end),
        (3, 5)
    );
    assert_eq!(state.format_runs[1].format.font, "Other");
    assert!(state.format_runs[1].format.underline);
    info.adjust_colors(|[r, g, b, a]| [255 - r, 255 - g, 255 - b, a]);
    let format = info.format.unwrap();
    assert_eq!(format.color, 0x00ffbf);
    assert_eq!(
        format.field_options().unwrap().format_runs[1].format.color,
        0xff00ff
    );
}

#[test]
fn tysh_safely_handles_truncated_descriptors_and_malformed_engine_data() {
    let block = tysh("Привет", b"<< /EngineDict << /Editor (unterminated");
    for end in 0..block.len() {
        assert!(parse_tysh_block(&block[..end]).is_none());
    }
    let plain = parse_tysh_block(&block).unwrap();
    assert_eq!(plain.text, "Привет");
    assert!(plain.format.is_none());
    let mut invalid = block;
    invalid[2..10].copy_from_slice(&f64::NAN.to_be_bytes());
    assert!(parse_tysh_block(&invalid).is_none());
    let deep = tysh("ok", &vec![b'['; 1024]);
    assert!(parse_tysh_block(&deep).unwrap().format.is_none());
}

#[test]
fn real_photoshop_banners_keep_editable_type_and_mixed_colors_when_available() {
    let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../examples/old flash files/banners");
    for (name, count) in [
        ("_banners/psd/banner_240x400_out.psd", 3),
        ("_banners/psd/banner_240x400_gx2.psd", 13),
        ("autoshow_banners/psd/240x400.psd", 4),
        ("autoshow_banners/psd/300x100.psd", 3),
        ("autoshow_banners/psd/234x200.psd", 4),
    ] {
        let path = root.join(name);
        if !path.is_file() {
            continue;
        }
        let bytes = std::fs::read(path).unwrap();
        let options = PsdImportOptions {
            layer_mapping: PsdLayerMapping::TimelineLayers,
            ..Default::default()
        };
        let (project, _) = import_psd_bytes(&bytes, name, &options).unwrap();
        let fields = project
            .symbol(&project.root)
            .unwrap()
            .timeline
            .layers
            .iter()
            .flat_map(|layer| &layer.keyframes)
            .flat_map(|frame| &frame.elements)
            .filter(|el| el.kind.is_text());
        let mut found = 0;
        let mut mixed = false;
        for element in fields {
            assert!(
                matches!(element.kind, ElementKind::TextBox { .. }),
                "{name} {}",
                element.name
            );
            let state = TextFieldState::from_kind(&element.kind).unwrap();
            state.validate().unwrap();
            assert_eq!(state.typographic_case, "uppercase");
            if name.ends_with("out.psd") && state.text == "Новый GX 460" {
                mixed = true;
                assert!((element.transform.scale_x - 0.7208).abs() < 1e-4);
                assert_eq!(state.format.font, "FuturaLightC");
                assert_eq!(state.format.size, 30.);
                assert_eq!(state.format.align, TextAlign::Center);
                assert_eq!(state.format_runs.len(), 2);
                assert_eq!(state.format_runs[0].format.color, 0x709a94);
                assert_eq!(state.format_runs[1].format.color, 0xffffff);
                assert_eq!(state.format_runs[1].start, 5);
            }
            found += 1;
        }
        assert_eq!(found, count, "{name}");
        if name.ends_with("out.psd") {
            assert!(mixed, "mixed color type layer missing");
        }
    }
}
