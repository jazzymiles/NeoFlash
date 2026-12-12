//! First-tag FileAttributes and optional script execution limits.

use super::{SwfBitWriter, SwfMovieOptions, SwfPublishOptions};

pub(super) fn validate(movie: &SwfMovieOptions) -> Result<(), &'static str> {
    if movie.script_timeout == Some(0) {
        return Err("Set a positive script timeout in seconds or use the player's default.");
    }
    Ok(())
}

pub(super) fn write(out: &mut SwfBitWriter, options: &SwfPublishOptions) {
    let movie = &options.movie;
    // FileAttributes must be the first tag, including in AVM1 movies.
    let flags = u32::from(options.profile.is_avm2()) << 3;
    out.write_tag(69, &flags.to_le_bytes());

    if let Some(timeout) = movie.script_timeout {
        let mut limits = SwfBitWriter::new();
        limits.u16(256); // Flash's default maximum recursion depth
        limits.u16(timeout);
        out.write_tag(65, &limits.buf);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::swf::{
        SwfCompression, SwfPublishProfile,
        dictionary_capacity_tests::collect_uncompressed_swf_tags, play_swf_bytes,
        preflight_swf_publish, publish_swf_bytes,
    };
    use neoflash_core::{Element, Project};

    #[test]
    fn movie_tags_keep_vm_flags_and_defaults_for_all_profiles() {
        let project = Project::blank();
        for (profile, vm) in [
            (SwfPublishProfile::FlashPlayer8Avm1, 0),
            (SwfPublishProfile::FlashPlayer9Avm2, 8),
            (SwfPublishProfile::FlashPlayer10Avm2, 8),
        ] {
            let mut options = SwfPublishOptions {
                compression: SwfCompression::UncompressedFws,
                ..SwfPublishOptions::for_profile(profile)
            };
            let bytes = publish_swf_bytes(&project, &options).unwrap().0;
            let tags = collect_uncompressed_swf_tags(&bytes);
            assert_eq!(tags[0], (69, vec![vm, 0, 0, 0]));
            assert_eq!(tags[1].0, 9);
            assert!(!tags.iter().any(|(code, _)| matches!(code, 24 | 64 | 65)));

            // Unknown fields saved by older editors must neither affect
            // the movie nor reappear in newly written preferences.
            options.movie = serde_json::from_str(
                r#"{
                "use_network": true, "protect": true, "permit_debugging": true,
                "password_hash": "obsolete", "script_timeout": 321
            }"#,
            )
            .unwrap();
            assert_eq!(
                options.movie,
                SwfMovieOptions {
                    script_timeout: Some(321),
                    ..Default::default()
                }
            );
            let bytes = publish_swf_bytes(&project, &options).unwrap().0;
            let tags = collect_uncompressed_swf_tags(&bytes);
            assert_eq!(tags[0], (69, vec![vm, 0, 0, 0]));
            assert_eq!(tags[1], (65, vec![0, 1, 65, 1]));
            assert_eq!(tags[2].0, 9);
            assert!(!tags.iter().any(|(code, _)| matches!(code, 24 | 58 | 64)));
            play_swf_bytes(&bytes, 1).unwrap();
            options.movie.script_timeout = Some(0);
            assert!(!preflight_swf_publish(&project, &options).can_proceed());
        }
    }

    #[test]
    fn top_down_reorders_first_frame_layers_without_changing_depths_or_later_moves() {
        let mut project = Project::blank();
        let timeline = &mut project.symbols[0].timeline;
        timeline.frame_count = 2;
        let mut top = timeline.layers[0].clone();
        top.id = "top".into();
        top.name = "Top".into();
        timeline.layers.push(top);
        for layer in &mut timeline.layers {
            layer.keyframes[0].elements = (0..2)
                .map(|i| Element {
                    id: format!("{}-{i}", layer.id),
                    kind: neoflash_core::ElementKind::Rectangle {
                        width: 10.,
                        height: 8.,
                        fill: [255; 4],
                        stroke: [0; 4],
                        stroke_width: 0.,
                    },
                    cache_as_bitmap: i == 1,
                    ..Default::default()
                })
                .collect();
            let mut end = layer.keyframes[0].clone();
            end.frame = 1;
            for element in &mut end.elements {
                element.transform.x = 5.;
            }
            layer.keyframes.push(end);
        }
        project.upgrade_format_for_features();
        project.validate().unwrap();
        let publish = |top_down| {
            let options = SwfPublishOptions {
                movie: SwfMovieOptions {
                    top_down,
                    ..Default::default()
                },
                compression: SwfCompression::UncompressedFws,
                ..Default::default()
            };
            let bytes = publish_swf_bytes(&project, &options).unwrap().0;
            let depths = collect_uncompressed_swf_tags(&bytes)
                .into_iter()
                .filter_map(|(code, payload)| {
                    let offset = match code {
                        26 => 1,
                        70 => 2,
                        _ => return None,
                    };
                    Some(u16::from_le_bytes([payload[offset], payload[offset + 1]]))
                })
                .collect::<Vec<_>>();
            (depths, play_swf_bytes(&bytes, 2).unwrap().frames_executed)
        };
        let (bottom_up, ordinary) = publish(false);
        let (top_down, reordered) = publish(true);
        assert_eq!(bottom_up, [1, 2, 3, 4, 1, 2, 3, 4]);
        assert_eq!(top_down, [3, 4, 1, 2, 1, 2, 3, 4]);
        assert_eq!(reordered, ordinary);
    }
}
