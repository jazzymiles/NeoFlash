//! Private transfer format for the display adapter. The ordinary snapshot API
//! always returns a complete, independent JSON document. Here the host can
//! acknowledge one previous frame, avoiding repeated encoding of stable paths.
use neoflash_core::{
    ElementKind, ObjectRef, PathCommand, RuntimeDrawItem, RuntimeDrawKind, RuntimeObject,
    RuntimeSnapshot, path_commands_fingerprint,
};
use serde::Serialize;
use std::collections::HashMap;

const MAX_ROWS: usize = 8192;
const MAX_ROW_BYTES: usize = 24 * 1024 * 1024;

#[derive(Default)]
pub(super) struct Cache {
    serial: u32,
    previous: Option<Frame>,
}

struct Frame {
    objects: Vec<RuntimeObject>,
    draws: Vec<RuntimeDrawItem>,
    sizes: Vec<RowSize>,
}

#[derive(Clone, Copy)]
struct RowSize {
    total: usize,
    geometry: usize,
}

impl Cache {
    pub fn clear(&mut self) {
        self.previous = None;
    }

    pub fn encode(&mut self, mut scene: RuntimeSnapshot, base: u32) -> serde_json::Result<String> {
        // Consume the old base, including on failure. A second reader, reset,
        // or lost packet then gets a full refresh instead of a mismatched diff.
        let mut previous = self.previous.take().filter(|_| base == self.serial);
        let count = scene.objects.len() + scene.draws.len();
        if count > MAX_ROWS {
            return serde_json::to_string(&scene);
        }
        let mut sizes = Vec::with_capacity(count);
        let mut out = Vec::new();
        out.extend_from_slice(br#"{"objects":"#);
        let object_paths = write_rows(
            &mut out,
            &mut sizes,
            &mut scene.objects,
            previous
                .as_mut()
                .map(|f| (&mut f.objects[..], &f.sizes[..])),
        )?;
        out.extend_from_slice(br#","draws":"#);
        let draw_paths = write_rows(
            &mut out,
            &mut sizes,
            &mut scene.draws,
            previous
                .as_mut()
                .map(|f| (&mut f.draws[..], &f.sizes[f.objects.len()..])),
        )?;
        if !object_paths.is_empty() {
            out.extend_from_slice(br#","object_paths":"#);
            serde_json::to_writer(&mut out, &object_paths)?;
        }
        if !draw_paths.is_empty() {
            out.extend_from_slice(br#","draw_paths":"#);
            serde_json::to_writer(&mut out, &draw_paths)?;
        }
        out.extend_from_slice(br#","semantics":"#);
        serde_json::to_writer(&mut out, &scene.semantics)?;
        out.extend_from_slice(br#","clips":"#);
        serde_json::to_writer(&mut out, &scene.clips)?;
        out.extend_from_slice(br#","filter_groups":"#);
        serde_json::to_writer(&mut out, &scene.filter_groups)?;
        if previous.is_some() {
            out.extend_from_slice(br#","base":"#);
            serde_json::to_writer(&mut out, &base)?;
        }
        // Include headroom for a longer numeric representation after a matrix
        // patch. Keep no masks, filters or semantic records between frames.
        if sizes.iter().map(|size| size.total as u64).sum::<u64>() + count as u64 * 192
            <= MAX_ROW_BYTES as u64
        {
            self.serial = self.serial.wrapping_add(1).max(1);
            out.extend_from_slice(br#","token":"#);
            serde_json::to_writer(&mut out, &self.serial)?;
            self.previous = Some(Frame {
                objects: scene.objects,
                draws: scene.draws,
                sizes,
            });
        }
        out.push(b'}');
        Ok(String::from_utf8(out).expect("serde_json produces UTF-8"))
    }
}

trait Row: Serialize + PartialEq {
    fn owner(&self) -> &ObjectRef;
    fn matrix(&mut self) -> &mut [f64; 6];
    fn commands(&mut self) -> Option<&mut Vec<PathCommand>>;
}

fn element_commands(kind: &mut ElementKind) -> Option<&mut Vec<PathCommand>> {
    match kind {
        ElementKind::Path { commands, .. } | ElementKind::PaintedPath { commands, .. } => {
            Some(commands)
        }
        _ => None,
    }
}

impl Row for RuntimeObject {
    fn owner(&self) -> &ObjectRef {
        &self.object_ref
    }
    fn matrix(&mut self) -> &mut [f64; 6] {
        &mut self.display.world
    }
    fn commands(&mut self) -> Option<&mut Vec<PathCommand>> {
        element_commands(self.display.kind.as_mut()?)
    }
}

impl Row for RuntimeDrawItem {
    fn owner(&self) -> &ObjectRef {
        &self.owner_ref
    }
    fn matrix(&mut self) -> &mut [f64; 6] {
        &mut self.item.transform
    }
    fn commands(&mut self) -> Option<&mut Vec<PathCommand>> {
        match &mut self.item.kind {
            RuntimeDrawKind::Element(kind) => element_commands(kind),
            RuntimeDrawKind::GradientPath { commands, .. } => Some(commands),
            _ => None,
        }
    }
}

// This bounded sample only selects a candidate. Every reuse must also pass
// full geometry equality, so a collision costs a miss rather than stale paint.
fn path_key(commands: &[PathCommand]) -> Option<(usize, u64, u64)> {
    let n = commands.len();
    let fingerprint =
        path_commands_fingerprint(&[*commands.first()?, commands[n / 2], commands[n - 1]]);
    Some((n, fingerprint.hash_a, fingerprint.hash_b))
}

/// Null or a prior index reuses a complete row. A six-number matrix (optionally
/// paired with an index) updates only its world transform. An object replaces
/// the row; it may still refer to exact, immutable commands in the old frame.
fn write_rows<T: Row>(
    out: &mut Vec<u8>,
    sizes: &mut Vec<RowSize>,
    rows: &mut [T],
    mut previous: Option<(&mut [T], &[RowSize])>,
) -> serde_json::Result<Vec<[usize; 2]>> {
    let mut by_owner = None;
    let mut by_path = None;
    let mut paths = Vec::new();
    out.push(b'[');
    for (index, row) in rows.iter_mut().enumerate() {
        if index != 0 {
            out.push(b',');
        }
        let start = out.len();
        if let Some((old_rows, old_sizes)) = &mut previous {
            // Stable positions are common. Only index by lifetime if an
            // insertion, deletion or a depth change shifted the rows.
            let source = if old_rows
                .get(index)
                .is_some_and(|old| old.owner() == row.owner())
            {
                Some(index)
            } else {
                by_owner
                    .get_or_insert_with(|| {
                        old_rows
                            .iter()
                            .enumerate()
                            .map(|(i, old)| (old.owner().clone(), i))
                            .collect::<HashMap<_, _>>()
                    })
                    .get(row.owner())
                    .copied()
            };
            if let Some(source) = source {
                let old = &mut old_rows[source];
                let current = *row.matrix();
                let prior = std::mem::replace(old.matrix(), current);
                let same = old == row;
                // One owner may emit several graphics rows.
                *old.matrix() = prior;
                if same {
                    sizes.push(old_sizes[source]);
                    let moved = prior.map(f64::to_bits) != current.map(f64::to_bits);
                    match (index == source, moved) {
                        (true, false) => out.extend_from_slice(b"null"),
                        (true, true) => serde_json::to_writer(&mut *out, &current)?,
                        (false, false) => serde_json::to_writer(&mut *out, &source)?,
                        (false, true) => serde_json::to_writer(&mut *out, &(source, current))?,
                    }
                    continue;
                }
            }

            // A tint, material, clip or lifetime change can leave a large local
            // path untouched. Transfer all current fields except those commands.
            if let Some(commands) = row.commands()
                && let Some(key) = path_key(commands)
            {
                let index_by_path = by_path.get_or_insert_with(|| {
                    old_rows
                        .iter_mut()
                        .enumerate()
                        .filter_map(|(i, old)| Some((path_key(old.commands()?)?, i)))
                        .collect::<HashMap<_, _>>()
                });
                if let Some(&source) = index_by_path.get(&key)
                    && old_rows[source]
                        .commands()
                        .is_some_and(|old| old == commands)
                {
                    let saved = std::mem::take(commands);
                    serde_json::to_writer(&mut *out, &*row)?;
                    *row.commands().expect("path kind is unchanged") = saved;
                    paths.push([index, source]);
                    let geometry = old_sizes[source].geometry;
                    sizes.push(RowSize {
                        total: (out.len() - start).saturating_add(geometry),
                        geometry,
                    });
                    continue;
                }
            }
        }
        serde_json::to_writer(&mut *out, &*row)?;
        let total = out.len() - start;
        // The size of the first full row bounds its commands without a second
        // serialization. Carry this bound unchanged through material edits.
        sizes.push(RowSize {
            total,
            geometry: if row.commands().is_some() { total } else { 0 },
        });
    }
    out.push(b']');
    Ok(paths)
}

#[cfg(test)]
mod tests {
    use super::*;
    use neoflash_core::{Element, ElementKind, Keyframe, PathCommand, Player, Project};
    use serde_json::Value;

    #[test]
    fn parent_motion_reuses_geometry_but_changes_and_lost_bases_refresh_it() {
        let mut project = Project::blank();
        let layer = &mut project.symbols[0].timeline.layers[0];
        layer.keyframes = vec![Keyframe {
            elements: vec![Element {
                id: "shape".into(),
                kind: ElementKind::Path {
                    commands: vec![
                        PathCommand::MoveTo { x: 0., y: 0. },
                        PathCommand::LineTo { x: 90., y: 30. },
                    ],
                    fill: [0; 4],
                    fill_rule: Default::default(),
                    stroke: [0, 0, 0, 255],
                    stroke_width: 1.,
                },
                ..Default::default()
            }],
            ..Default::default()
        }];
        let mut player = Player::new(&project);
        let mut cache = Cache::default();
        let packet = |cache: &mut Cache, scene, token| -> Value {
            serde_json::from_str(&cache.encode(scene, token).unwrap()).unwrap()
        };
        let full = packet(&mut cache, player.runtime_snapshot(&project), 0);
        assert!(full["objects"][1].is_object());
        let same = packet(&mut cache, player.runtime_snapshot(&project), 1);
        assert_eq!(same["objects"], serde_json::json!([null, null]));
        assert_eq!(same["draws"], serde_json::json!([null]));
        assert!(player.set_property(&[], "x", 15.));
        let scene = player.runtime_snapshot(&project);
        let expected = serde_json::to_value(&scene).unwrap();
        let moved = packet(&mut cache, scene, 2);
        assert_eq!(moved["objects"][0], expected["objects"][0]);
        assert_eq!(moved["objects"][1], expected["objects"][1]["world"]);
        assert_eq!(moved["draws"][0], expected["draws"][0]["transform"]);

        let shape = &mut project.symbols[0].timeline.layers[0].keyframes[0].elements[0];
        let ElementKind::Path { commands, .. } = &mut shape.kind else {
            panic!()
        };
        commands[1] = PathCommand::LineTo { x: 45., y: 35. };
        let scene = player.runtime_snapshot(&project);
        let mut expected = serde_json::to_value(&scene).unwrap();
        let changed = packet(&mut cache, scene, 3);
        assert_eq!(changed["objects"][1], expected["objects"][1]);
        assert_eq!(changed["draws"], expected["draws"]);
        let mut stale = packet(&mut cache, player.runtime_snapshot(&project), 1);
        stale.as_object_mut().unwrap().remove("token");
        assert_eq!(stale, expected);
        cache.clear();
        let reset = packet(&mut cache, player.runtime_snapshot(&project), 5);
        expected["token"] = 6.into();
        assert_eq!(reset, expected);

        // A new child shifts object and draw positions while the old actor
        // moves. The new child has a different identity but the same path.
        let mut shifted = player.runtime_snapshot(&project);
        let mut object = shifted.objects[1].clone();
        let mut draw = shifted.draws[0].clone();
        object.object_ref.id = "new".into();
        draw.owner_ref = object.object_ref.clone();
        shifted.objects.insert(1, object);
        shifted.draws.insert(0, draw);
        shifted.draws[1].item.transform[4] = 45.;
        let moved = packet(&mut cache, shifted.clone(), 6);
        assert_eq!(moved["objects"][2], 1);
        assert_eq!(moved["draws"][1][0], 0);
        assert_eq!(moved["draws"][1][1][4], 45.);
        assert_eq!(moved["object_paths"], serde_json::json!([[1, 1]]));
        assert_eq!(moved["draw_paths"], serde_json::json!([[0, 0]]));
        assert_eq!(moved["draws"][0]["kind"]["commands"], serde_json::json!([]));
        assert_eq!(moved["draws"][0]["owner_ref"]["id"], "new");

        // Changes outside the sampled positions must survive a key collision.
        let commands = shifted.draws[0].commands().unwrap();
        commands.extend([PathCommand::Close; 4]);
        let initial = packet(&mut cache, shifted.clone(), 7);
        assert!(initial.get("draw_paths").is_none());
        shifted.draws[0].commands().unwrap()[2] = PathCommand::LineTo { x: 7., y: 1. };
        let changed = packet(&mut cache, shifted, 8);
        assert!(changed.get("draw_paths").is_none());
        assert_eq!(changed["draws"][0]["kind"]["commands"][2]["x"], 7.);
    }
}
