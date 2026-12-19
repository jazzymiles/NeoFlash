//! Layer and mask rectangles deliberately have different document origins and sizes.

use neoflash_core::{ElementKind, Layer, LayerRole, Project};
use neoflash_import::{PsdImportOptions, import_psd_bytes};

#[derive(Clone, Copy, PartialEq)]
enum Kind {
    Paint,
    Empty,
    Invert,
    Folder,
    HiddenFolder,
    End,
}

fn document(version: u16) -> Vec<u8> {
    use Kind::*;
    // Bottom to top. Each mask specifies the default outside, flags and two samples.
    let layers = [
        ("Offset", Paint, Some((0, 0, [128, 255]))),
        ("Disabled", Paint, Some((0, 2, [0, 0]))),
        ("Inverted", Paint, Some((0, 4, [255, 0]))),
        ("Target", Paint, None),
        ("Local", Invert, Some((0, 0, [255, 128]))),
        ("End", End, None),
        ("Child", Paint, Some((255, 0, [128, 255]))),
        ("End", End, None),
        ("Variant", Paint, None),
        ("Hidden", HiddenFolder, None),
        ("Blank", Empty, None),
        ("Group", Folder, Some((255, 0, [128, 0]))),
    ];
    let length = |out: &mut Vec<u8>, size: usize| {
        if version == 2 {
            out.extend((size as u64).to_be_bytes());
        } else {
            out.extend((size as u32).to_be_bytes());
        }
    };
    let mut records = (layers.len() as i16).to_be_bytes().to_vec();
    let mut planes = Vec::new();
    for (name, kind, mask) in layers {
        let bounds = if kind == Paint {
            [2_i32, 1, 4, 5]
        } else {
            [0; 4]
        };
        records.extend(bounds.into_iter().flat_map(i32::to_be_bytes));
        let channels = if kind == Paint { 4_u16 } else { 0 };
        records.extend((channels + u16::from(mask.is_some())).to_be_bytes());
        let mut channel = |id: i16, values: &[u8]| {
            records.extend(id.to_be_bytes());
            length(&mut records, 2 + values.len());
            planes.extend([0, 0]); // raw
            planes.extend_from_slice(values);
        };
        if kind == Paint {
            for (id, value) in [(-1, 200), (0, 20), (1, 80), (2, 150)] {
                channel(id, &[value; 8]);
            }
        }
        let mut extra = Vec::new();
        if let Some((outside, flags, samples)) = mask {
            channel(-2, &samples);
            extra.extend(20_u32.to_be_bytes());
            extra.extend([3_i32, 2, 4, 4].into_iter().flat_map(i32::to_be_bytes));
            extra.extend([outside, flags, 0, 0]);
        } else {
            extra.extend([0; 4]);
        }
        extra.extend([0; 4]); // no blending ranges
        extra.push(name.len() as u8);
        extra.extend(name.as_bytes());
        extra.resize(extra.len().next_multiple_of(4), 0);
        match kind {
            Folder | HiddenFolder | End => {
                extra.extend(b"8BIMlsct");
                extra.extend(4_u32.to_be_bytes());
                let section = if kind == End {
                    3_u32
                } else if kind == HiddenFolder {
                    2
                } else {
                    1
                };
                extra.extend(section.to_be_bytes());
            }
            Invert => extra.extend(b"8BIMnvrt\0\0\0\0"),
            _ => {}
        }
        records.extend(b"8BIMnorm");
        records.extend([
            255,
            u8::from(kind == Invert),
            u8::from(kind == HiddenFolder) * 2,
            0,
        ]);
        records.extend((extra.len() as u32).to_be_bytes());
        records.extend(extra);
    }
    records.extend(planes);
    let mut section = Vec::new();
    length(&mut section, records.len());
    section.extend(records);
    section.extend([0; 4]); // global mask
    let mut out = b"8BPS".to_vec();
    out.extend(version.to_be_bytes());
    out.extend([0; 6]);
    out.extend(3_u16.to_be_bytes());
    out.extend(8_u32.to_be_bytes()); // height
    out.extend(8_u32.to_be_bytes()); // width
    out.extend(8_u16.to_be_bytes());
    out.extend(3_u16.to_be_bytes()); // RGB
    out.extend([0; 8]); // no color mode data or resources
    length(&mut out, section.len());
    out.extend(section);
    out.extend([0; 2]);
    out.extend([77; 8 * 8 * 3]); // a valid saved composite must not replace the layers
    out
}

fn layers(project: &Project) -> &[Layer] {
    &project.symbol(&project.root).unwrap().timeline.layers
}

fn pixels(project: &Project, name: &str) -> Vec<[u8; 4]> {
    let layer = layers(project).iter().find(|l| l.name == name).unwrap();
    let element = &layer.keyframes[0].elements[0];
    assert_eq!((element.transform.x, element.transform.y), (1., 2.));
    let ElementKind::Bitmap { resource_id, .. } = &element.kind else {
        panic!("expected cached pixels on {name}");
    };
    let resource = project
        .resources
        .iter()
        .find(|r| r.id == *resource_id)
        .unwrap();
    let image = resource.decode_image().unwrap();
    assert_eq!((image.width, image.height), (4, 2));
    image.rgba.as_chunks::<4>().0.to_vec()
}

#[test]
fn psd_and_psb_masks_use_document_coordinates_and_preserve_local_color() {
    for version in [1, 2] {
        let (p, report) =
            import_psd_bytes(&document(version), "masks", &PsdImportOptions::default()).unwrap();
        assert!(
            !report
                .diagnostics
                .iter()
                .any(|d| d.code == "psd-merged-appearance")
        );
        let alpha = |name| {
            pixels(&p, name)
                .into_iter()
                .map(|px| px[3])
                .collect::<Vec<_>>()
        };
        assert_eq!(alpha("Offset"), [0, 0, 0, 0, 0, 100, 200, 0]);
        assert_eq!(alpha("Disabled"), [200; 8]);
        assert_eq!(alpha("Inverted"), [200, 200, 200, 200, 200, 0, 200, 200]);
        // The child's half mask and its parent's half mask both affect the same pixel.
        assert_eq!(alpha("Child"), [200, 200, 200, 200, 200, 50, 0, 200]);
        let mut expected = [[20, 80, 150, 200]; 8];
        expected[5] = [235, 175, 105, 200];
        expected[6] = [128, 128, 127, 200];
        assert_eq!(pixels(&p, "Target"), expected);
        assert_eq!(pixels(&p, "Disabled")[5], [20, 80, 150, 200]);
    }
}

#[test]
fn hidden_group_is_preserved_or_skipped_with_its_descendants() {
    let bytes = document(1);
    for import_hidden_layers in [true, false] {
        let options = PsdImportOptions {
            import_hidden_layers,
            ..Default::default()
        };
        let (p, _) = import_psd_bytes(&bytes, "groups.psd", &options).unwrap();
        let layers = layers(&p);
        let find = |name: &str| layers.iter().find(|l| l.name == name);
        let group = find("Group").unwrap();
        assert_eq!(group.properties.role, LayerRole::Folder);
        assert!(group.visible && group.properties.parent.is_none());
        for name in ["Child", "Blank"] {
            assert_eq!(
                find(name).unwrap().properties.parent.as_ref(),
                Some(&group.id)
            );
        }
        assert!(find("Blank").unwrap().keyframes[0].elements.is_empty());
        assert_eq!(find("Hidden").is_some(), import_hidden_layers);
        assert_eq!(find("Variant").is_some(), import_hidden_layers);
        if import_hidden_layers {
            let hidden = find("Hidden").unwrap();
            let child = find("Variant").unwrap();
            assert!(hidden.properties.collapsed && !hidden.visible);
            assert_eq!(hidden.properties.parent.as_ref(), Some(&group.id));
            assert_eq!(child.properties.parent.as_ref(), Some(&hidden.id));
            assert!(child.visible);
            assert_eq!(pixels(&p, "Variant")[5][3], 100);
        }
    }
}
