//! SWF control tags for the movie's local sandbox, script limits, authoring and debugger access.

use super::{SwfBitWriter, SwfMovieOptions, SwfPublishOptions};
use md5::{Digest, Md5};

const CRYPT_ALPHABET: &[u8; 64] =
    b"./0123456789ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz";

/// Prepare the optional legacy password field shared by Protect and EnableDebugger2.
/// Generate a fresh salt when the user changes the password, then publish the same
/// encoded value on each build. These Flash flags provide no content encryption.
pub fn swf_password_hash(password: &str) -> Result<String, String> {
    if password.is_empty() {
        return Ok(String::new());
    }
    if password.contains('\0') || password.len() > 1024 {
        return Err(
            "SWF passwords must contain at most 1024 UTF-8 bytes and no NUL characters.".into(),
        );
    }
    let mut random = [0u8; 8];
    getrandom::fill(&mut random)
        .map_err(|_| "Could not generate an SWF password salt.".to_owned())?;
    let salt: String = random
        .iter()
        .map(|b| char::from(CRYPT_ALPHABET[usize::from(b & 63)]))
        .collect();
    Ok(md5_crypt(password.as_bytes(), &salt))
}

// SWF File Format Specification, Control Tags / Protect, requires
// Poul-Henning Kamp's FreeBSD MD5-crypt format. The byte permutation and
// little-endian crypt base64 follow the format documented by Passlib 1.7.4.
// Only for interoperability with this obsolete container feature.
fn md5_crypt(password: &[u8], salt: &str) -> String {
    let alternate = Md5::new()
        .chain_update(password)
        .chain_update(salt)
        .chain_update(password)
        .finalize();
    let mut initial = Md5::new()
        .chain_update(password)
        .chain_update(b"$1$")
        .chain_update(salt);
    for chunk in password.chunks(16) {
        initial.update(&alternate[..chunk.len()]);
    }
    let mut length = password.len();
    while length != 0 {
        initial.update([if length & 1 == 0 { password[0] } else { 0 }]);
        length >>= 1;
    }
    let mut digest = initial.finalize();
    for round in 0..1000 {
        let even = round % 2 == 0;
        let mut next = Md5::new();
        next.update(if even { &digest[..] } else { password });
        if round % 3 != 0 {
            next.update(salt);
        }
        if round % 7 != 0 {
            next.update(password);
        }
        next.update(if even { password } else { &digest[..] });
        digest = next.finalize();
    }
    let mut encoded = format!("$1${salt}$");
    let mut bits = 0u16;
    let mut count = 0;
    for index in [12, 6, 0, 13, 7, 1, 14, 8, 2, 15, 9, 3, 5, 10, 4, 11] {
        bits |= u16::from(digest[index]) << count;
        count += 8;
        while count >= 6 {
            encoded.push(char::from(CRYPT_ALPHABET[usize::from(bits & 63)]));
            bits >>= 6;
            count -= 6;
        }
    }
    encoded.push(char::from(CRYPT_ALPHABET[usize::from(bits)]));
    encoded
}

fn valid_password_hash(hash: &str) -> bool {
    let Some((salt, checksum)) = hash.strip_prefix("$1$").and_then(|v| v.split_once('$')) else {
        return false;
    };
    salt.len() <= 8
        && checksum.len() == 22
        && salt
            .bytes()
            .chain(checksum.bytes())
            .all(|b| CRYPT_ALPHABET.contains(&b))
        && CRYPT_ALPHABET[..4].contains(&checksum.as_bytes()[21])
}

pub(super) fn validate(movie: &SwfMovieOptions) -> Result<(), &'static str> {
    if movie.script_timeout == Some(0) {
        return Err("Set a positive script timeout in seconds or use the player's default.");
    }
    if (movie.protect || movie.permit_debugging)
        && let Some(hash) = movie.password_hash.as_deref()
        && !hash.is_empty()
        && !valid_password_hash(hash)
    {
        return Err("The SWF password encoding is invalid. Enter the password again or clear it.");
    }
    Ok(())
}

pub(super) fn write(out: &mut SwfBitWriter, options: &SwfPublishOptions) {
    let movie = &options.movie;
    // FileAttributes must be the first tag, including in AVM1 movies.
    let flags = (u32::from(options.profile.is_avm2()) << 3) | u32::from(movie.use_network);
    out.write_tag(69, &flags.to_le_bytes());

    if let Some(timeout) = movie.script_timeout {
        let mut limits = SwfBitWriter::new();
        limits.u16(256); // Flash's default maximum recursion depth
        limits.u16(timeout);
        out.write_tag(65, &limits.buf);
    }
    if movie.protect || movie.permit_debugging {
        let hash = movie.password_hash.as_deref().unwrap_or_default();
        let mut payload = SwfBitWriter::new();
        // Flash and Ruffle also use this reserved UI16 in password-bearing
        // Protect tags, though Adobe documents it explicitly only for EnableDebugger2.
        payload.u16(0);
        payload.c_string(hash);
        if movie.protect {
            out.write_tag(24, if hash.is_empty() { &[] } else { &payload.buf });
        }
        if movie.permit_debugging {
            out.write_tag(64, &payload.buf);
        }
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
    fn legacy_password_matches_md5_crypt_and_is_only_encoded_on_edit() {
        // Independent openssl passwd -1 -salt nflash22 vectors for ASCII and multi-block UTF-8.
        assert_eq!(
            md5_crypt(b"password", "nflash22"),
            "$1$nflash22$wQwRFtKiX5lmypp2h0XwR."
        );
        assert_eq!(
            md5_crypt("Søund test for SWF".as_bytes(), "nflash22"),
            "$1$nflash22$ldiKHQFvS7QCR.uopGnwk0"
        );
        assert!(swf_password_hash("").unwrap().is_empty());
        assert!(swf_password_hash("bad\0password").is_err());
        assert!(swf_password_hash(&"x".repeat(1025)).is_err());

        let password = "test of movie password";
        let hash = swf_password_hash(password).unwrap();
        assert!(valid_password_hash(&hash));
        assert_eq!(md5_crypt(password.as_bytes(), &hash[3..11]), hash);
        let mut options = SwfPublishOptions {
            compression: SwfCompression::UncompressedFws,
            ..Default::default()
        };
        options.movie.password_hash = Some(hash.clone());
        let project = Project::blank();
        let no_flags = publish_swf_bytes(&project, &options).unwrap().0;
        assert!(!no_flags.windows(hash.len()).any(|w| w == hash.as_bytes()));
        options.movie.permit_debugging = true;
        options.movie.protect = true;
        let (bytes, report) = publish_swf_bytes(&project, &options).unwrap();
        assert_eq!(publish_swf_bytes(&project, &options).unwrap().0, bytes);
        assert!(
            !bytes
                .windows(password.len())
                .any(|w| w == password.as_bytes())
        );
        assert!(!format!("{report:?}").contains(&hash));
        let tags = collect_uncompressed_swf_tags(&bytes);
        let payload = format!("\0\0{hash}\0").into_bytes();
        assert_eq!(tags[1], (24, payload.clone()));
        assert_eq!(tags[2], (64, payload));

        options.movie.password_hash = Some("invalid password field".into());
        let report = preflight_swf_publish(&project, &options);
        assert!(!report.can_proceed());
        assert!(!format!("{report:?}").contains("invalid password field"));
        assert!(publish_swf_bytes(&project, &options).is_err());
    }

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

            options.movie.use_network = true;
            options.movie.script_timeout = Some(321);
            options.movie.protect = true;
            let bytes = publish_swf_bytes(&project, &options).unwrap().0;
            let tags = collect_uncompressed_swf_tags(&bytes);
            assert_eq!(tags[0], (69, vec![vm | 1, 0, 0, 0]));
            assert_eq!(tags[1], (65, vec![0, 1, 65, 1]));
            assert_eq!(tags[2], (24, vec![]));
            assert_eq!(tags[3].0, 9);
            play_swf_bytes(&bytes, 1).unwrap();

            options.movie.protect = false;
            options.movie.permit_debugging = true;
            let bytes = publish_swf_bytes(&project, &options).unwrap().0;
            let tags = collect_uncompressed_swf_tags(&bytes);
            assert_eq!(tags[2], (64, vec![0, 0, 0]));
            assert_eq!(tags[3].0, 9);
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
