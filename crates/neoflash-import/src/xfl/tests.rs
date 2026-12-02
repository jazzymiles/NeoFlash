use super::*;

#[test]
fn marked_xfl_strength_is_direct_and_unmarked_neoflash_export_stays_compatible() {
    let legacy =
        Document::parse(r#"<DOMDocument xmlns="http://ns.adobe.com/xfl/2008/" xflVersion="2.2"/>"#)
            .unwrap();
    let adobe = Document::parse(
            r#"<DOMDocument xmlns="http://ns.adobe.com/xfl/2008/" xflVersion="2.2" creatorInfo="Adobe Flash Professional CS5"/>"#,
        )
        .unwrap();
    let neoflash = Document::parse(
            r#"<DOMDocument xmlns="http://ns.adobe.com/xfl/2008/" xflVersion="2.2" creatorInfo="NeoFlash" versionInfo="NeoFlash XFL export 1"/>"#,
        )
        .unwrap();

    assert!(!uses_direct_filter_strength(legacy.root_element()));
    assert!(uses_direct_filter_strength(adobe.root_element()));
    assert!(uses_direct_filter_strength(neoflash.root_element()));
    assert_eq!(normalize_filter_strength(150.0, false), 1.5);
    assert_eq!(normalize_filter_strength(1.2, true), 1.2);
    assert_eq!(normalize_filter_strength(30_000.0, false), 255.0);
}

#[test]
fn xfl_disabled_instance_filters_remain_in_the_authored_stack() {
    let mut files = BTreeMap::new();
    files.insert(
            "LIBRARY/Child.xml".into(),
            r#"<DOMSymbolItem xmlns="http://ns.adobe.com/xfl/2008/" name="Child">
  <timeline><DOMTimeline name="Child"><layers><DOMLayer name="Layer 1"><frames>
    <DOMFrame index="0"><elements><DOMRectangleObject objectWidth="10" objectHeight="10"/></elements></DOMFrame>
  </frames></DOMLayer></layers></DOMTimeline></timeline>
</DOMSymbolItem>"#
                .into(),
        );
    files.insert(
            "DOMDocument.xml".into(),
            r#"<DOMDocument xmlns="http://ns.adobe.com/xfl/2008/" xflVersion="2.97" creatorInfo="NeoFlash">
  <symbols><Include href="Child.xml"/></symbols>
  <timelines><DOMTimeline name="Scene 1"><layers><DOMLayer name="Artwork"><frames>
    <DOMFrame index="0"><elements>
      <DOMSymbolInstance libraryItemName="Child" name="filtered">
        <filters>
          <BlurFilter blurX="12" blurY="8" quality="3" isEnabled="false"/>
          <AdjustColorFilter brightness="10" contrast="-20" saturation="30" hue="40" isEnabled="false"/>
        </filters>
      </DOMSymbolInstance>
    </elements></DOMFrame>
  </frames></DOMLayer></layers></DOMTimeline></timelines>
</DOMDocument>"#
                .into(),
        );
    let mut report = ImportReport {
        source: "xfl-disabled-filters".into(),
        format: crate::ImportFormat::XflDirectory,
        version: None,
        can_import: false,
        statistics: crate::Statistics::default(),
        diagnostics: vec![],
        binary_fla: None,
        swf: None,
        swc: None,
    };

    let project = convert(&files, &BTreeMap::new(), &mut report).expect("XFL converts");
    project.validate().expect("disabled filters validate");
    let root = project.symbol(&project.root).expect("root symbol");
    let element = &root.timeline.layers[0].keyframes[0].elements[0];
    assert_eq!(element.filters.len(), 2);
    assert!(element.filters.iter().all(|filter| !filter.is_enabled()));
    assert_eq!(element.filters[0].quality_level(), 3);
    assert!(matches!(element.filters[1], FilterSpec::ColorMatrix { .. }));
    assert!(
        !report.diagnostics.iter().any(|diagnostic| {
            diagnostic.code == "xfl_filters_approximated" && diagnostic.message.contains("omitted")
        }),
        "disabled filters are authored state, not omitted content: {:?}",
        report.diagnostics
    );
}

#[test]
fn xfl_morph_hint_parser_bounds_retained_records_and_reports_approximation() {
    let items = (0..=ShapeHint::MAX_HINTS)
        .map(|index| {
            format!(r#"<MorphHint startU="0" startV="0" endU="1" endV="1" key="{index}"/>"#)
        })
        .collect::<String>();
    let xml = format!("<DOMFrame><morphHintsList>{items}</morphHintsList></DOMFrame>");
    let document = Document::parse(&xml).expect("bounded hint fixture parses");

    let (hints, had_unconverted) = parse_xfl_frame_morph_hints(document.root_element());
    assert_eq!(hints.len(), ShapeHint::MAX_HINTS);
    assert!(
        had_unconverted,
        "the excess hint must not be dropped silently"
    );
}

#[test]
fn xfl_morph_hints_list_populates_keyframe_shape_hints() {
    let mut files = BTreeMap::new();
    files.insert(
        "DOMDocument.xml".into(),
        r##"<DOMDocument xmlns="http://ns.adobe.com/xfl/2008/" xflVersion="2.2">
  <timelines>
    <DOMTimeline name="Scene 1">
      <layers>
        <DOMLayer name="Morph">
          <frames>
            <DOMFrame index="0" duration="10" tweenType="shape">
              <MorphShape>
                <morphHintsList>
                  <MorphHint startPoint="#0.00, #0.00" endPoint="#7.D0, #0.00" key="0"/>
                  <MorphHint startPoint="100, 0" endPoint="100, 100" key="1"/>
                </morphHintsList>
              </MorphShape>
              <elements>
                <DOMRectangleObject objectWidth="100" objectHeight="100"/>
              </elements>
            </DOMFrame>
            <DOMFrame index="10" duration="1">
              <elements>
                <DOMRectangleObject objectWidth="100" objectHeight="100"/>
              </elements>
            </DOMFrame>
          </frames>
        </DOMLayer>
      </layers>
    </DOMTimeline>
  </timelines>
</DOMDocument>"##
            .into(),
    );
    let mut report = ImportReport {
        source: "xfl-morph-hints".into(),
        format: crate::ImportFormat::XflDirectory,
        version: Some("2.2".into()),
        can_import: false,
        statistics: crate::Statistics::default(),
        diagnostics: vec![],
        binary_fla: None,
        swf: None,
        swc: None,
    };
    let project = convert(&files, &BTreeMap::new(), &mut report).expect("XFL converts");
    assert!(
        !report
            .diagnostics
            .iter()
            .any(|d| d.severity == crate::Severity::Error),
        "{:?}",
        report.diagnostics
    );
    assert!(
        !report
            .diagnostics
            .iter()
            .any(|d| d.code == "xfl_morph_hints_ignored"),
        "valid morph hints should not emit xfl_morph_hints_ignored: {:?}",
        report.diagnostics
    );
    project.validate().expect("project validates");
    assert_eq!(project.format_version, 7);

    let root = project.symbol(&project.root).unwrap();
    let k0 = &root.timeline.layers[0].keyframes[0];
    assert_eq!(k0.tween_kind, TweenKind::Shape);
    assert_eq!(k0.shape_hints.len(), 2);
    assert_eq!(k0.shape_hints[0].label, 'a');
    assert!((k0.shape_hints[0].start_uv[0] - 0.0).abs() < 1e-4);
    assert!((k0.shape_hints[0].start_uv[1] - 0.0).abs() < 1e-4);
    assert!((k0.shape_hints[0].end_uv[0] - 1.0).abs() < 1e-4);
    assert!((k0.shape_hints[0].end_uv[1] - 0.0).abs() < 1e-4);

    assert_eq!(k0.shape_hints[1].label, 'b');
    assert!((k0.shape_hints[1].start_uv[0] - 1.0).abs() < 1e-4);
    assert!((k0.shape_hints[1].start_uv[1] - 0.0).abs() < 1e-4);
    assert!((k0.shape_hints[1].end_uv[0] - 1.0).abs() < 1e-4);
    assert!((k0.shape_hints[1].end_uv[1] - 1.0).abs() < 1e-4);
}

#[test]
fn io20_multibyte_media_item_names_convert_without_utf8_slice_panic() {
    let mut png = Vec::new();
    image::DynamicImage::ImageRgba8(image::RgbaImage::from_pixel(
        1,
        1,
        image::Rgba([255, 0, 0, 255]),
    ))
    .write_to(&mut std::io::Cursor::new(&mut png), image::ImageFormat::Png)
    .unwrap();

    let mut files = BTreeMap::new();
    files.insert(
        "DOMDocument.xml".into(),
        r#"<DOMDocument xmlns="http://ns.adobe.com/xfl/2008/" xflVersion="2.2">
  <media>
    <DOMBitmapItem name="画像" href="画像.png"/>
    <DOMBitmapItem name="фон" href="фон.png"/>
    <DOMBitmapItem name="あ" href="あ.png"/>
  </media>
  <timelines>
    <DOMTimeline name="Scene 1"><layers><DOMLayer name="L1"><frames><DOMFrame index="0"/></frames></DOMLayer></layers></DOMTimeline>
  </timelines>
</DOMDocument>"#
            .into(),
    );
    let mut media = BTreeMap::new();
    media.insert("LIBRARY/画像.png".into(), png.clone());
    media.insert("LIBRARY/фон.png".into(), png.clone());
    media.insert("LIBRARY/あ.png".into(), png);

    let mut report = ImportReport {
        source: "io20-multibyte".into(),
        format: crate::ImportFormat::XflDirectory,
        version: Some("2.2".into()),
        can_import: false,
        statistics: crate::Statistics::default(),
        diagnostics: vec![],
        binary_fla: None,
        swf: None,
        swc: None,
    };
    let project = convert(&files, &media, &mut report).expect("multibyte media names convert");
    assert_eq!(project.resources.len(), 3);
}

#[test]
fn io21_armature_layer_preserves_authored_end_keyframe_elements_and_warns_on_unmatched_pose() {
    let mut files = BTreeMap::new();
    files.insert(
        "DOMDocument.xml".into(),
        r#"<DOMDocument xmlns="http://ns.adobe.com/xfl/2008/" xflVersion="2.2">
  <timelines>
    <DOMTimeline name="Scene 1">
      <layers>
        <DOMLayer name="Arm" layerType="armature">
          <IKTree>
            <bones>
              <DOMBone id="b0" boneName="UpperArm" target="arm_piece" headX="0" headY="0" rotation="0"/>
            </bones>
          </IKTree>
          <frames>
            <DOMFrame index="0" duration="4" tweenType="IK pose">
              <elements>
                <DOMSymbolInstance libraryItemName="ArmClip" name="arm_piece"/>
                <DOMRectangleObject objectWidth="6" objectHeight="6"/>
              </elements>
            </DOMFrame>
            <DOMFrame index="4" duration="1" name="end_pose">
              <bones>
                <DOMBone id="b0" boneName="UpperArm" rotation="45"/>
                <DOMBone id="b_missing" boneName="GhostBone" rotation="30"/>
              </bones>
              <elements>
                <DOMRectangleObject objectWidth="40" objectHeight="12"/>
                <DOMRectangleObject objectWidth="8" objectHeight="8"/>
              </elements>
            </DOMFrame>
          </frames>
        </DOMLayer>
      </layers>
    </DOMTimeline>
  </timelines>
  <symbols>
    <Include href="ArmClip.xml"/>
  </symbols>
</DOMDocument>"#
            .into(),
    );
    files.insert(
        "LIBRARY/ArmClip.xml".into(),
        r#"<DOMSymbolItem xmlns="http://ns.adobe.com/xfl/2008/" name="ArmClip">
  <timeline><DOMTimeline name="ArmClip"><layers><DOMLayer name="L1"><frames>
    <DOMFrame index="0"><elements><DOMRectangleObject objectWidth="20" objectHeight="10"/></elements></DOMFrame>
  </frames></DOMLayer></layers></DOMTimeline></timeline>
</DOMSymbolItem>"#
            .into(),
    );

    let mut report = ImportReport {
        source: "io21-armature".into(),
        format: crate::ImportFormat::XflDirectory,
        version: Some("2.2".into()),
        can_import: false,
        statistics: crate::Statistics::default(),
        diagnostics: vec![],
        binary_fla: None,
        swf: None,
        swc: None,
    };
    let project = convert(&files, &BTreeMap::new(), &mut report).expect("armature XFL converts");
    let root = project.symbol(&project.root).unwrap();
    let arm_layer = &root.timeline.layers[0];
    let end_kf = arm_layer
        .keyframes
        .iter()
        .find(|k| k.frame == 4)
        .expect("end keyframe at frame 4");
    assert_eq!(
        end_kf.label, "end_pose",
        "authored keyframe metadata preserved"
    );
    assert_eq!(
        end_kf.elements.len(),
        2,
        "both authored end-keyframe elements preserved"
    );
    assert!(
        end_kf.elements.iter().any(|el| matches!(
            el.kind,
            ElementKind::Rectangle { width, .. } if (width - 40.0).abs() < 1e-6
        )),
        "40-unit authored end-keyframe geometry preserved instead of overwritten by frame 0"
    );
    assert!(
        end_kf.elements.iter().any(|el| matches!(
            el.kind,
            ElementKind::Rectangle { width, .. } if (width - 8.0).abs() < 1e-6
        )),
        "8-unit untracked detail shape preserved"
    );
    assert!(
        report
            .diagnostics
            .iter()
            .any(|d| d.code == "xfl_ik_approximated"),
        "unmatched bone pose override must emit xfl_ik_approximated: {:?}",
        report.diagnostics
    );
}

#[test]
fn io26_lazy_line_index_location_matches_roxmltree_and_scales_linearly() {
    // 1. Verify exact 1-based line numbers across \n, \r\n, and standalone \r line endings.
    let mixed_xml = concat!(
        "<DOMDocument xmlns=\"http://ns.adobe.com/xfl/2008/\" xflVersion=\"2.2\">\n",
        "  <timelines>\r\n",
        "    <DOMTimeline name=\"Scene 1\">\r",
        "      <layers>\r\n",
        "        <DOMLayer name=\"L1\">\n",
        "          <frames>\r",
        "            <DOMFrame index=\"0\">\n",
        "              <elements>\r\n",
        "                <UnknownCustomWidget/>\n",
        "              </elements>\n",
        "            </DOMFrame>\n",
        "          </frames>\n",
        "        </DOMLayer>\n",
        "      </layers>\n",
        "    </DOMTimeline>\n",
        "  </timelines>\n",
        "</DOMDocument>"
    );
    let doc = Document::parse(mixed_xml).unwrap();
    let unknown_node = doc
        .descendants()
        .find(|n| n.has_tag_name("UnknownCustomWidget"))
        .unwrap();
    let expected_row = doc.text_pos_at(unknown_node.range().start).row;

    let mut files = BTreeMap::new();
    files.insert("DOMDocument.xml".into(), mixed_xml.into());
    let mut report = ImportReport {
        source: "io26-lines".into(),
        format: crate::ImportFormat::XflDirectory,
        version: Some("2.2".into()),
        can_import: false,
        statistics: crate::Statistics::default(),
        diagnostics: vec![],
        binary_fla: None,
        swf: None,
        swc: None,
    };
    let _ = convert(&files, &BTreeMap::new(), &mut report).unwrap();
    let expected_loc = format!("DOMDocument.xml:{expected_row} <UnknownCustomWidget>");
    assert!(
        report
            .diagnostics
            .iter()
            .any(|d| d.location == expected_loc),
        "expected exact location {expected_loc:?}, got {:?}",
        report.diagnostics
    );

    // 2. Verify 2,500-element XFL converts rapidly in O(N) without O(N^2) text_pos_at scans.
    let mut big = String::with_capacity(250_000);
    big.push_str("<DOMDocument xmlns=\"http://ns.adobe.com/xfl/2008/\" xflVersion=\"2.2\">\n");
    big.push_str("  <timelines><DOMTimeline name=\"Scene 1\"><layers><DOMLayer name=\"Dense\"><frames><DOMFrame index=\"0\"><elements>\n");
    for i in 0..2_500 {
        use std::fmt::Write as _;
        writeln!(
            big,
            "    <DOMRectangleObject objectWidth=\"10\" objectHeight=\"10\"><matrix><Matrix tx=\"{i}\"/></matrix></DOMRectangleObject>"
        )
        .unwrap();
    }
    big.push_str("  </elements></DOMFrame></frames></DOMLayer></layers></DOMTimeline></timelines>\n</DOMDocument>");
    let mut dense_files = BTreeMap::new();
    dense_files.insert("DOMDocument.xml".into(), big);
    let mut dense_report = ImportReport {
        source: "io26-dense".into(),
        format: crate::ImportFormat::XflDirectory,
        version: Some("2.2".into()),
        can_import: false,
        statistics: crate::Statistics::default(),
        diagnostics: vec![],
        binary_fla: None,
        swf: None,
        swc: None,
    };
    let t0 = std::time::Instant::now();
    let dense_proj = convert(&dense_files, &BTreeMap::new(), &mut dense_report).unwrap();
    let elapsed = t0.elapsed();
    assert_eq!(
        dense_proj.symbol(&dense_proj.root).unwrap().timeline.layers[0].keyframes[0]
            .elements
            .len(),
        2_500
    );
    assert!(
        elapsed.as_secs_f64() < 2.0,
        "2,500-element XFL conversion took too long: {elapsed:?}"
    );
}
