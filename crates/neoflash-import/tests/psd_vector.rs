//! PSD shape layers with both vector descriptors and cached byte planes.

use neoflash_core::{ElementKind, PathCommand};
use neoflash_import::{
    PsdImportOptions, PsdLayerMapping, import_psd_bytes, psd::parse_psd_document,
};

fn length_prefixed(bytes: &[u8]) -> Vec<u8> {
    let mut out = (bytes.len() as u32).to_be_bytes().to_vec();
    out.extend_from_slice(bytes);
    out
}

fn descriptor(class: &str, values: &[(&str, &[u8; 4], Vec<u8>)]) -> Vec<u8> {
    let mut out = vec![0; 4]; // empty Unicode name
    out.extend(length_prefixed(class.as_bytes()));
    out.extend((values.len() as u32).to_be_bytes());
    for (key, kind, value) in values {
        out.extend(length_prefixed(key.as_bytes()));
        out.extend_from_slice(*kind);
        out.extend(value);
    }
    out
}

fn solid([r, g, b]: [u8; 3]) -> Vec<u8> {
    let rgb = descriptor(
        "RGBC",
        &[
            ("Rd  ", b"doub", f64::from(r).to_be_bytes().to_vec()),
            ("Grn ", b"doub", f64::from(g).to_be_bytes().to_vec()),
            ("Bl  ", b"doub", f64::from(b).to_be_bytes().to_vec()),
        ],
    );
    descriptor("solidColorLayer", &[("Clr ", b"Objc", rgb)])
}

fn stroke(fill_enabled: bool) -> Vec<u8> {
    let mut out = 16_u32.to_be_bytes().to_vec();
    let unit = |name: &[u8; 4], value: f64| [name.as_slice(), &value.to_be_bytes()].concat();
    out.extend(descriptor(
        "strokeStyle",
        &[
            ("strokeEnabled", b"bool", vec![1]),
            ("fillEnabled", b"bool", vec![u8::from(fill_enabled)]),
            ("strokeStyleLineWidth", b"UntF", unit(b"#Pnt", 0.75)),
            (
                "strokeStyleResolution",
                b"doub",
                144_f64.to_be_bytes().to_vec(),
            ),
            ("strokeStyleOpacity", b"UntF", unit(b"#Prc", 50.0)),
            ("strokeStyleContent", b"Objc", solid([110, 75, 43])),
        ],
    ));
    out
}

fn mask() -> Vec<u8> {
    let mut out = 3_u32.to_be_bytes().to_vec();
    out.extend([0; 4]); // flags
    out.extend([0, 0, 0, 3, 0, 1]); // closed, 3 knots, combine
    out.extend([0; 20]);
    // Control handles, anchors and outgoing handles in document space (y, x).
    for knot in [[1, 2, 1, 2, 1, 4], [2, 6, 3, 6, 3, 6], [5, 2, 5, 2, 5, 2]] {
        out.extend(2_u16.to_be_bytes());
        for v in knot {
            out.extend((v * (1_i32 << 21)).to_be_bytes()); // signed 8.24 / 8px canvas
        }
    }
    out
}

fn psd(blocks: &[(&[u8; 4], Vec<u8>)]) -> Vec<u8> {
    let mut bytes = b"8BPS\0\x01".to_vec();
    bytes.extend([0; 6]);
    bytes.extend(3_u16.to_be_bytes());
    bytes.extend(8_u32.to_be_bytes());
    bytes.extend(8_u32.to_be_bytes());
    bytes.extend(8_u16.to_be_bytes());
    bytes.extend(3_u16.to_be_bytes());
    bytes.extend([0; 8]); // no color mode data or image resources

    let mut layer = 1_u16.to_be_bytes().to_vec();
    for bound in [1_i32, 2, 5, 6] {
        layer.extend(bound.to_be_bytes());
    }
    layer.extend(4_u16.to_be_bytes());
    for channel in [-1_i16, 0, 1, 2] {
        layer.extend(channel.to_be_bytes());
        layer.extend(18_u32.to_be_bytes());
    }
    layer.extend(b"8BIMnorm");
    layer.extend([204, 0, 0, 0]); // 80% opacity
    let mut extra = vec![0; 8]; // mask and blending ranges
    extra.extend(b"\x03Pen");
    for (key, block) in blocks {
        extra.extend(b"8BIM");
        extra.extend_from_slice(*key);
        extra.extend(length_prefixed(block));
        if !block.len().is_multiple_of(2) {
            extra.push(0);
        }
    }
    layer.extend(length_prefixed(&extra));
    for channel in [255, 17, 18, 19] {
        layer.extend([0; 2]);
        layer.extend([channel; 16]);
    }
    let mut layer_and_mask = length_prefixed(&layer);
    layer_and_mask.extend([0; 4]); // global mask
    bytes.extend(length_prefixed(&layer_and_mask));
    bytes.extend([0; 2]);
    bytes.extend([90; 3 * 8 * 8]); // saved merged RGB
    bytes
}

#[test]
fn editable_bezier_shape_takes_precedence_over_the_layer_cache() {
    let mut fill = 16_u32.to_be_bytes().to_vec();
    fill.extend(solid([34, 151, 208]));
    let bytes = psd(&[(b"SoCo", fill), (b"vmsk", mask())]);
    let (_, records, _) = parse_psd_document(&bytes).unwrap();
    // Raw document callers can still access all the source planes.
    assert_eq!(
        &records[0].rgba_pixels.as_ref().unwrap()[..4],
        &[17, 18, 19, 255]
    );
    for layer_mapping in [PsdLayerMapping::Automatic, PsdLayerMapping::TimelineLayers] {
        let options = PsdImportOptions {
            layer_mapping,
            ..Default::default()
        };
        let (project, report) = import_psd_bytes(&bytes, "shape.psd", &options).unwrap();
        assert!(project.resources.is_empty(), "{:?}", report.diagnostics);
        let root = project.symbol(&project.root).unwrap();
        let element = &root.timeline.layers[0].keyframes[0].elements[0];
        let ElementKind::Path {
            fill,
            commands,
            stroke_width,
            ..
        } = &element.kind
        else {
            panic!("expected an editable path, got {:?}", element.kind);
        };
        assert_eq!(*fill, [34, 151, 208, 255]);
        assert_eq!(*stroke_width, 0.0);
        assert_eq!(element.transform.alpha, 0.8);
        assert_eq!((element.transform.x, element.transform.y), (0.0, 0.0));
        assert_eq!(commands[0], PathCommand::MoveTo { x: 2.0, y: 1.0 });
        assert_eq!(
            commands[1],
            PathCommand::CubicTo {
                cx1: 4.0,
                cy1: 1.0,
                cx2: 6.0,
                cy2: 2.0,
                x: 6.0,
                y: 3.0,
            }
        );
        assert!(matches!(commands.last(), Some(PathCommand::Close)));
    }
}

#[test]
fn vector_stroke_uses_points_resolution_and_independent_fill_switch() {
    for fill_enabled in [true, false] {
        let mut fill = b"SoCo".to_vec();
        fill.extend(16_u32.to_be_bytes());
        fill.extend(solid([200, 80, 90]));
        let bytes = psd(&[
            (b"vstk", stroke(fill_enabled)),
            (b"vsms", mask()),
            (b"vscg", fill),
        ]);
        let (project, report) =
            import_psd_bytes(&bytes, "stroke.psd", &PsdImportOptions::default()).unwrap();
        assert!(project.resources.is_empty(), "{:?}", report.diagnostics);
        let root = project.symbol(&project.root).unwrap();
        let element = &root.timeline.layers[0].keyframes[0].elements[0];
        let ElementKind::Path {
            fill,
            stroke,
            stroke_width,
            ..
        } = &element.kind
        else {
            panic!("expected a stroked path, got {:?}", element.kind);
        };
        assert_eq!(
            *fill,
            if fill_enabled {
                [200, 80, 90, 255]
            } else {
                [0; 4]
            }
        );
        assert_eq!(*stroke, [110, 75, 43, 128]);
        assert_eq!(*stroke_width, 1.5);
    }
}

#[test]
fn unreadable_stroke_keeps_the_layer_pixels() {
    let mut fill = 16_u32.to_be_bytes().to_vec();
    fill.extend(solid([200, 80, 90]));
    let bytes = psd(&[(b"vstk", vec![1]), (b"vsms", mask()), (b"SoCo", fill)]);
    let options = PsdImportOptions {
        layer_mapping: PsdLayerMapping::TimelineLayers,
        ..Default::default()
    };
    let (project, report) = import_psd_bytes(&bytes, "broken.psd", &options).unwrap();
    let root = project.symbol(&project.root).unwrap();
    let element = &root.timeline.layers[0].keyframes[0].elements[0];
    assert!(matches!(&element.kind, ElementKind::Bitmap { .. }));
    assert!(
        report
            .diagnostics
            .iter()
            .any(|d| d.code == "psd-vector-stroke-approximated")
    );
}

#[test]
fn incomplete_contour_keeps_pixels_and_exclusion_uses_even_odd() {
    let mut fill = 16_u32.to_be_bytes().to_vec();
    fill.extend(solid([203, 54, 72]));
    let mut broken = mask();
    broken.truncate(broken.len() - 26); // one of the three knots is missing
    let bytes = psd(&[(b"SoCo", fill.clone()), (b"vmsk", broken)]);
    let (project, report) =
        import_psd_bytes(&bytes, "truncated.psd", &PsdImportOptions::default()).unwrap();
    let root = project.symbol(&project.root).unwrap();
    assert!(matches!(
        root.timeline.layers[0].keyframes[0].elements[0].kind,
        ElementKind::Bitmap { .. }
    ));
    assert!(
        report
            .diagnostics
            .iter()
            .any(|d| d.code == "psd-vector-mask-approximated")
    );

    let mut exclusion = mask();
    let mut second = mask();
    second[12..14].copy_from_slice(&0_i16.to_be_bytes()); // XOR
    exclusion.extend_from_slice(&second[8..]);
    let bytes = psd(&[(b"SoCo", fill), (b"vsms", exclusion)]);
    let (project, _) =
        import_psd_bytes(&bytes, "exclude.psd", &PsdImportOptions::default()).unwrap();
    let root = project.symbol(&project.root).unwrap();
    assert!(matches!(
        root.timeline.layers[0].keyframes[0].elements[0].kind,
        ElementKind::Path {
            fill_rule: neoflash_core::FillRule::EvenOdd,
            ..
        }
    ));
}
