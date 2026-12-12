use super::*;
use neoflash_core::{AuthoredTextFieldOptions, TextFormatRun};

fn database() -> fontdb::Database {
    let mut db = fontdb::Database::new();
    db.load_font_data(crate::fonts::fallback_font("Inter", false).to_vec());
    let base = db.faces().next().unwrap().clone();
    db.remove_face(base.id);
    for (name, ps, weight, style) in [
        (".Hidden", "..Hidden-Regular", 400, fontdb::Style::Normal),
        (
            "Test Serif",
            "TestSerif-Regular",
            400,
            fontdb::Style::Normal,
        ),
        (
            "Test Serif",
            "TestSerif-BoldItalic",
            700,
            fontdb::Style::Italic,
        ),
        ("Arial", "ArialMT", 400, fontdb::Style::Normal),
    ] {
        let mut face = base.clone();
        face.id = fontdb::ID::dummy();
        face.families = vec![(name.to_owned(), base.families[0].1)];
        face.post_script_name = ps.to_owned();
        face.weight = fontdb::Weight(weight);
        face.style = style;
        db.push_face_info(face);
    }
    db
}

#[test]
fn swf_font_resolution_distinguishes_postscript_matches_and_fallbacks() {
    let mut fonts = SwfOutlineFonts {
        system: Some(database()),
        ..Default::default()
    };
    let project = Project::blank();
    let mut resolve = |name: &str, bold, italic| {
        resolve_swf_font3_sfnt_bytes(&project, name, bold, italic, &['A', 'Ж'], &mut fonts)
            .unwrap()
            .substitution
    };
    assert_eq!(resolve("TestSerif-BoldItalic", true, true), None);
    assert_eq!(resolve("Test Serif", false, false), None);
    assert_eq!(
        resolve("TestSerifBlackTT-Italic", true, true).as_deref(),
        Some("TestSerif-BoldItalic")
    );
    assert_eq!(resolve("Missing", false, false).as_deref(), Some("ArialMT"));
    assert_eq!(
        resolve("Test Serif", true, false).as_deref(),
        Some("TestSerif-Regular")
    );
    assert!(
        resolve_swf_font3_sfnt_bytes(&project, "Test Serif", false, false, &['中'], &mut fonts)
            .is_err()
    );
    fonts
        .system_outline("Test Serif", false, false, "A", |_| Ok(Vec::new()))
        .unwrap();
    assert!(fonts.substitutions.is_empty());
}

#[test]
fn swf_font_style_hints_apply_to_rich_runs_without_mutating_authored_text() {
    let bold = TextFormat {
        font: "Example-Semibold".into(),
        ..Default::default()
    };
    let italic = TextFormat {
        font: "ExampleBlackTT-Italic".into(),
        ..Default::default()
    };
    let mut format = bold.clone();
    format.set_field_options(Some(AuthoredTextFieldOptions {
        format_runs: vec![
            TextFormatRun {
                start: 0,
                end: 1,
                format: bold,
            },
            TextFormatRun {
                start: 1,
                end: 2,
                format: italic,
            },
        ],
        ..Default::default()
    }));
    let element = Element {
        kind: ElementKind::TextBox {
            text: "AB".into(),
            format,
            width: 240.,
            height: 38.,
            word_wrap: false,
            multiline: false,
        },
        ..Default::default()
    };
    let plan = TextPlan::new(&element);
    let faces = plan.faces();
    assert!(faces.contains(&("Example-Semibold".to_owned(), true, false)));
    assert!(faces.contains(&("ExampleBlackTT-Italic".to_owned(), true, true)));
    assert!(plan.initial_text().contains("<b><i>B</i></b>"));
    let original = TextFieldState::from_kind(&element.kind).unwrap();
    assert!(!original.format_runs[1].format.italic);
}

#[test]
fn swf_font_preflight_reports_actual_substitution_and_retains_authored_name() {
    let mut project = Project::blank();
    let face = "TestUnknownFamily-Italic";
    project.symbols[0].timeline.layers[0].keyframes[0]
        .elements
        .push(Element {
            id: "test-italic".into(),
            kind: ElementKind::Text {
                text: "AB".into(),
                font_family: face.to_owned(),
                font_size: 18.,
                color: [0, 0, 0, 255],
            },
            ..Default::default()
        });
    let options = SwfPublishOptions {
        compression: SwfCompression::UncompressedFws,
        outline_text: false,
        ..Default::default()
    };
    let (bytes, report) = publish_swf_bytes(&project, &options).unwrap();
    let issue = report
        .items
        .iter()
        .find(|i| i.code == "swf_font_substituted")
        .unwrap();
    assert!(issue.message.contains(face));
    assert_eq!(issue.disposition, FlaCompatibilityStatus::Approximated);
    assert!(
        !report
            .items
            .iter()
            .any(|i| i.code == "swf_outline_font_substituted")
    );
    let name_pos = bytes
        .windows(face.len())
        .position(|s| s == face.as_bytes())
        .unwrap();
    assert_eq!(bytes[name_pos - 3] & 3, 2);
    assert_eq!(
        u16::from_le_bytes(bytes[name_pos + face.len()..][..2].try_into().unwrap()),
        3
    );
}
