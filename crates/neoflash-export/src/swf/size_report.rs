//! Count emitted SWF records before compression. The compressor handles the
//! whole body, so only the container total has a meaningful compressed size.
use super::ExportError;
use std::collections::BTreeMap;
use std::fmt::Write;
use std::fs;
use std::path::{Path, PathBuf};

const TITLE: &str = "NeoFlash SWF size report\n";
const DIGEST: &str = "Report SHA-256  ";

fn category(code: u16) -> &'static str {
    match code {
        2 | 22 | 32 | 46 | 83 | 84 => "Vector shapes",
        6 | 8 | 20 | 21 | 35 | 36 | 90 => "Images",
        10 | 13 | 48 | 62 | 73 | 75 | 88 | 91 => "Fonts",
        11 | 33 | 37 | 74 => "Text",
        14 | 15 | 17..=19 | 45 | 89 => "Audio",
        60 | 61 => "Video",
        12 | 59 | 72 | 82 => "Scripts",
        7 | 23 | 34 => "Buttons",
        0 | 1 | 4 | 5 | 26 | 28 | 39 | 43 | 70 | 86 | 94 => "Timeline",
        9 | 24 | 41 | 56..=58 | 64 | 65 | 69 | 71 | 76 | 77 => "Movie settings and linkage",
        _ => "Other",
    }
}

pub(super) fn render(
    movie: &[u8],
    body: &[u8],
    header_len: usize,
    frames: u16,
) -> Result<String, ExportError> {
    let (container, compression, prefix) = match movie.get(..3) {
        Some(b"FWS") => ("FWS", "none", 8),
        Some(b"CWS") => ("CWS", "zlib", 8),
        Some(b"ZWS") => ("ZWS", "LZMA", 17),
        _ => return Err(ExportError::Options("Unrecognized SWF container.".into())),
    };
    let invalid = || ExportError::Options("Cannot measure a truncated SWF tag.".into());
    let mut tags = body.get(header_len..).ok_or_else(invalid)?;
    let tag_bytes = tags.len();
    let mut totals: BTreeMap<&str, (usize, usize)> = BTreeMap::new();
    while !tags.is_empty() {
        let header = u16::from_le_bytes(*tags.first_chunk().ok_or_else(invalid)?);
        let code = header >> 6;
        let (prefix_len, len) = if header & 63 == 63 {
            (
                6,
                u32::from_le_bytes(*tags[2..].first_chunk().ok_or_else(invalid)?) as usize,
            )
        } else {
            (2, usize::from(header & 63))
        };
        let payload = tags
            .get(prefix_len..)
            .and_then(|b| b.get(..len))
            .ok_or_else(invalid)?;
        // A sprite embeds another complete tag sequence. Count only its ID
        // and frame count here, then continue through its tags (including End).
        let own_len = if code == 39 {
            payload.get(..4).ok_or_else(invalid)?.len()
        } else {
            len
        };
        let size = prefix_len + own_len;
        let (count, bytes) = totals.entry(category(code)).or_default();
        *count += 1;
        *bytes += size;
        tags = &tags[size..];
    }
    let mut text = format!(
        "{TITLE}\nContainer  {container} ({compression})\nSWF version  {}\nRoot frames  {frames}\n\n\
         File bytes  {}\nContainer header bytes  {prefix}\nStored body bytes  {}\n\
         Uncompressed file bytes  {}\nUncompressed body bytes  {}\n\
         Frame header bytes  {header_len}\nTag bytes  {tag_bytes}\n\n\
         Category\tTags\tUncompressed bytes including tag headers\n",
        movie[3],
        movie.len(),
        movie.len() - prefix,
        body.len() + 8,
        body.len(),
    );
    for (name, (count, bytes)) in totals {
        writeln!(text, "{name}\t{count}\t{bytes}").expect("write to string");
    }
    let checksum = crate::sha256_hex(text.as_bytes());
    writeln!(text, "\n{DIGEST}{checksum}").expect("write to string");
    Ok(text)
}

fn generated_report(data: &[u8]) -> bool {
    let Ok(text) = std::str::from_utf8(data) else {
        return false;
    };
    text.starts_with(TITLE)
        && text
            .rsplit_once(&format!("\n{DIGEST}"))
            .is_some_and(|(body, hash)| {
                hash.strip_suffix('\n') == Some(crate::sha256_hex(body.as_bytes()).as_str())
            })
}

/// Replacing a prior, unedited generated report is safe. A hand-written
/// sibling, an edited report or a symlink must survive a failed publication.
pub(super) fn destination(movie: &Path) -> Result<PathBuf, ExportError> {
    let mut path = movie.as_os_str().to_owned();
    path.push(".size.txt");
    let path = PathBuf::from(path);
    match fs::symlink_metadata(&path) {
        Ok(meta) if meta.is_file() && meta.len() <= 4096 && generated_report(&fs::read(&path)?) => {
        }
        Ok(_) => {
            return Err(ExportError::Options(format!(
                "Refusing to overwrite an unrelated or edited size report at '{}'. Choose a different SWF destination or disable the report.",
                path.display()
            )));
        }
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => {}
        Err(e) => return Err(e.into()),
    }
    Ok(path)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::swf::{
        Project, SwfBitWriter, SwfCompression, SwfPublishOptions, publish_swf_bytes,
        publish_swf_to_path, wrap_swf_container,
    };

    #[test]
    fn report_measures_actual_file_and_updates_only_its_own_sibling() {
        let dir = tempfile::tempdir().unwrap();
        let swf = dir.path().join("demo.swf");
        let text = dir.path().join("demo.swf.size.txt");
        let mut project = Project::blank();
        project.symbols[0].timeline.frame_count = 7;
        let mut options = SwfPublishOptions::default();
        publish_swf_to_path(&project, &swf, &options).unwrap();
        assert!(!text.exists());
        options.movie.generate_size_report = true;
        let bytes = publish_swf_bytes(&project, &options).unwrap().0;
        assert_eq!(fs::read(&swf).unwrap(), bytes);
        assert!(!text.exists());
        for (compression, prefix) in [
            (SwfCompression::DeflateCws, 8),
            (SwfCompression::UncompressedFws, 8),
            (SwfCompression::LzmaZws, 17),
        ] {
            options.compression = compression;
            options.swf_version_override = (prefix == 17).then_some(13);
            publish_swf_to_path(&project, &swf, &options).unwrap();
            let bytes = fs::read(&swf).unwrap();
            let report = fs::read_to_string(&text).unwrap();
            let field = |key: &str| {
                report
                    .lines()
                    .find_map(|line| line.strip_prefix(key))
                    .unwrap()
                    .trim()
                    .parse::<usize>()
                    .unwrap()
            };
            assert!(generated_report(report.as_bytes()));
            assert_eq!(field("Root frames"), 7);
            assert_eq!(field("File bytes"), bytes.len());
            assert_eq!(field("Stored body bytes"), bytes.len() - prefix);
            let declared = u32::from_le_bytes(bytes[4..8].try_into().unwrap()) as usize;
            assert_eq!(field("Uncompressed file bytes"), declared);
            let measured: usize = report
                .lines()
                .filter_map(|line| line.split('\t').nth(2)?.parse::<usize>().ok())
                .sum();
            assert_eq!(measured, field("Tag bytes"));
            assert_eq!(measured + field("Frame header bytes") + 8, declared);
        }
        let prior = fs::read(&swf).unwrap();
        project.symbols[0].timeline.frame_count = 8;
        let edited = fs::read_to_string(&text).unwrap() + "user notes";
        fs::write(&text, &edited).unwrap();
        assert!(publish_swf_to_path(&project, &swf, &options).is_err());
        assert_eq!(fs::read(&swf).unwrap(), prior);
        assert_eq!(fs::read_to_string(&text).unwrap(), edited);
        assert_eq!(fs::read_dir(dir.path()).unwrap().count(), 2);
    }

    #[test]
    fn nested_tags_contribute_once_with_their_actual_headers() {
        let mut sprite = SwfBitWriter::new();
        sprite.u16(1);
        sprite.u16(1);
        sprite.write_tag(19, &[0; 80]);
        sprite.write_tag(1, &[]);
        sprite.write_tag(0, &[]);
        let mut root = SwfBitWriter::new();
        root.write_tag(39, &sprite.buf);
        root.write_tag(0, &[]);
        let bytes = wrap_swf_container(&root.buf, 8, SwfCompression::UncompressedFws).unwrap();
        let text = render(&bytes, &root.buf, 0, 1).unwrap();
        assert!(text.contains("Audio\t1\t86\n"));
        assert!(text.contains("Timeline\t4\t16\n"));
        assert!(text.contains("Tag bytes  102\n"));
    }
}
