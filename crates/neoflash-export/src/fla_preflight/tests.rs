use super::*;
use std::sync::atomic::{AtomicU64, Ordering};

fn temp_dir() -> std::path::PathBuf {
    static ID: AtomicU64 = AtomicU64::new(1);
    let path = std::env::temp_dir().join(format!(
        "neoflash-xfl-replace-{}-{}",
        std::process::id(),
        ID.fetch_add(1, Ordering::Relaxed)
    ));
    fs::create_dir_all(&path).expect("create XFL replacement test directory");
    path
}

#[test]
fn long_xfl_contour_continues_across_bounded_edges() {
    let mut commands = vec![PathCommand::MoveTo { x: 1.0, y: 2.0 }];
    for x in 2..15_000 {
        commands.push(PathCommand::LineTo {
            x: x as f64,
            y: 3.0,
        });
    }
    let edges = path_commands_to_xfl_edges(&commands, true);
    assert!(edges.len() > 1);
    assert!(edges.iter().all(|edge| edge.len() <= 65_535));
    for adjacent in edges.windows(2) {
        let last = adjacent[0].rsplit('|').next().unwrap();
        assert!(adjacent[1].starts_with(&format!("!{last}|")));
    }
    assert!(edges.last().unwrap().ends_with("|20 40"));
}

#[test]
fn staged_xfl_install_failure_restores_previous_target_and_cleans_swap_paths() {
    let root = temp_dir();
    let target = root.join("movie.xfl");
    let staged = root.join(".movie.xfl-tmp");
    let backup = root.join(".movie.xfl-backup");
    fs::create_dir_all(&target).unwrap();
    fs::write(target.join("marker.txt"), b"previous document").unwrap();
    fs::create_dir_all(&staged).unwrap();
    fs::write(staged.join("marker.txt"), b"new document").unwrap();

    let mut rename_count = 0usize;
    let error = replace_staged_path_recoverably_with(&staged, &target, &backup, |from, to| {
        rename_count += 1;
        if rename_count == 2 {
            Err(std::io::Error::other("injected staged install failure"))
        } else {
            fs::rename(from, to)
        }
    })
    .expect_err("second rename is injected to fail");

    assert!(
        error
            .to_string()
            .contains("injected staged install failure")
    );
    assert_eq!(rename_count, 3, "target move, failed install, rollback");
    assert_eq!(
        fs::read(target.join("marker.txt")).unwrap(),
        b"previous document"
    );
    assert!(!staged.exists(), "staged directory must be cleaned");
    assert!(!backup.exists(), "rollback must consume backup directory");

    fs::remove_dir_all(root).unwrap();
}

#[test]
fn t551_xfl_export_serializes_gradient_glow_bevel_and_adjust_color_filters() {
    let mut p = Project::blank();
    let sym_id = neoflash_core::new_id("sym-fx");
    let mut child = p.symbols[0].clone();
    child.id = sym_id.clone();
    child.name = "FxClip".into();
    child.kind = neoflash_core::SymbolKind::MovieClip;
    child.timeline.layers[0].id = neoflash_core::new_id("layer");
    p.symbols.push(child);
    let adjust = FilterSpec::ColorMatrix {
        matrix: neoflash_core::adjust_color_matrix(15.0, -10.0, 20.0, 30.0),
    };
    p.symbols[0].timeline.layers[0].keyframes[0].elements = vec![neoflash_core::Element {
        id: neoflash_core::new_id("inst"),
        kind: neoflash_core::ElementKind::Instance {
            symbol_id: sym_id,
            playback: neoflash_core::InstancePlayback::Independent,
        },
        filters: vec![
            FilterSpec::GradientGlow {
                distance: 4.0,
                angle: 45.0,
                colors: vec![0x000000, 0xFF8800],
                alphas: vec![0.0, 1.0],
                ratios: vec![0, 255],
                blur_x: 6.0,
                blur_y: 6.0,
                strength: 1.5,
                quality: 2,
                placement: "outer".into(),
                knockout: false,
            },
            FilterSpec::GradientBevel {
                distance: 3.0,
                angle: 90.0,
                colors: vec![0x000000, 0xFFFFFF],
                alphas: vec![1.0, 1.0],
                ratios: vec![0, 255],
                blur_x: 4.0,
                blur_y: 4.0,
                strength: 1.0,
                quality: 1,
                placement: "inner".into(),
                knockout: true,
            },
            adjust,
        ],
        ..neoflash_core::Element::default()
    }];
    p.upgrade_format_for_features();
    p.validate().unwrap();

    let report = preflight_fla_export(&p, FlaTargetProfile::UncompressedXfl);
    assert!(
        report.can_export(),
        "XFL preflight must accept GradientGlow, GradientBevel and AdjustColor: {:?}",
        report
    );

    let root = temp_dir();
    let xfl_dir = root.join("fx.xfl");
    export_fla_with_profile(
        &p,
        FlaTargetProfile::UncompressedXfl,
        &FlaExportOptions::default(),
        &xfl_dir,
    )
    .unwrap();
    let dom = fs::read_to_string(xfl_dir.join("DOMDocument.xml")).unwrap();
    assert!(dom.contains("<GradientGlowFilter "), "{dom}");
    assert!(dom.contains("<GradientBevelFilter "), "{dom}");
    assert!(dom.contains("<GradientEntry "), "{dom}");
    assert!(dom.contains("<AdjustColorFilter "), "{dom}");
    fs::remove_dir_all(root).unwrap();
}
