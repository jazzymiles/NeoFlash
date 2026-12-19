//! Bounded pure-Rust Deflate/ZIP, Gzip, TAR.GZ, and TAR.XZ safety inspectors & extractors.

use super::*;

pub(super) struct Crc32Hasher {
    pub(super) state: u32,
}

impl Crc32Hasher {
    pub(super) const fn new() -> Self {
        Self { state: 0xFFFF_FFFF }
    }

    pub(super) fn update(&mut self, bytes: &[u8]) {
        let mut crc = self.state;
        for &b in bytes {
            let idx = ((crc as u8) ^ b) as usize;
            crc = (crc >> 8) ^ CRC32_TABLE[idx];
        }
        self.state = crc;
    }

    pub(super) const fn finalize(self) -> u32 {
        !self.state
    }
}

#[allow(dead_code)]
pub(super) fn crc32_ieee(bytes: &[u8]) -> u32 {
    let mut hasher = Crc32Hasher::new();
    hasher.update(bytes);
    hasher.finalize()
}

// ---------------------------------------------------------------------------
// Streaming RFC 1951 raw DEFLATE reader (constant 32 KiB window, >256 MiB safe)
// ---------------------------------------------------------------------------

pub(super) const DEFLATE_LEN_BASE: [u16; 29] = [
    3, 4, 5, 6, 7, 8, 9, 10, 11, 13, 15, 17, 19, 23, 27, 31, 35, 43, 51, 59, 67, 83, 99, 115, 131,
    163, 195, 227, 258,
];
pub(super) const DEFLATE_LEN_EXTRA: [u8; 29] = [
    0, 0, 0, 0, 0, 0, 0, 0, 1, 1, 1, 1, 2, 2, 2, 2, 3, 3, 3, 3, 4, 4, 4, 4, 5, 5, 5, 5, 0,
];
pub(super) const DEFLATE_DIST_BASE: [u16; 30] = [
    1, 2, 3, 4, 5, 7, 9, 13, 17, 25, 33, 49, 65, 97, 129, 193, 257, 385, 513, 769, 1025, 1537,
    2049, 3073, 4097, 6145, 8193, 12289, 16385, 24577,
];
pub(super) const DEFLATE_DIST_EXTRA: [u8; 30] = [
    0, 0, 0, 0, 1, 1, 2, 2, 3, 3, 4, 4, 5, 5, 6, 6, 7, 7, 8, 8, 9, 9, 10, 10, 11, 11, 12, 12, 13,
    13,
];
pub(super) const DEFLATE_CL_ORDER: [usize; 19] = [
    16, 17, 18, 0, 8, 7, 9, 6, 10, 5, 11, 4, 12, 3, 13, 2, 14, 1, 15,
];

#[derive(Clone)]
pub(super) struct HuffmanTable {
    pub(super) fast: [u16; 512],
    pub(super) counts: [u16; 16],
    pub(super) symbols: [u16; 288],
}

impl HuffmanTable {
    pub(super) fn build(lengths: &[u8]) -> std::io::Result<Self> {
        let mut counts = [0u16; 16];
        for &len in lengths {
            if len > 15 {
                return Err(std::io::Error::new(
                    std::io::ErrorKind::InvalidData,
                    "DEFLATE Huffman code length exceeds 15 bits",
                ));
            }
            if len > 0 {
                counts[len as usize] += 1;
            }
        }
        let mut left = 1i32;
        for &cnt in &counts[1..=15] {
            left = (left << 1) - i32::from(cnt);
            if left < 0 {
                return Err(std::io::Error::new(
                    std::io::ErrorKind::InvalidData,
                    "Oversubscribed DEFLATE Huffman tree",
                ));
            }
        }
        let mut offsets = [0u16; 16];
        let mut next_code = [0u16; 16];
        let mut sum = 0u16;
        let mut code = 0u16;
        for bits in 1..=15 {
            offsets[bits] = sum;
            sum += counts[bits];
            code = (code + counts[bits - 1]) << 1;
            next_code[bits] = code;
        }
        let mut symbols = [0u16; 288];
        let mut fast = [0u16; 512];
        for (sym, &len) in lengths.iter().enumerate() {
            if len == 0 {
                continue;
            }
            let len_usize = len as usize;
            let idx = offsets[len_usize] as usize;
            offsets[len_usize] += 1;
            symbols[idx] = sym as u16;

            let canonical = next_code[len_usize];
            next_code[len_usize] += 1;
            if len <= 9 {
                let rev = canonical.reverse_bits() >> (16 - len);
                let entry = ((len as u16) << 10) | (sym as u16);
                let step = 1usize << len;
                let mut slot = rev as usize;
                while slot < 512 {
                    fast[slot] = entry;
                    slot += step;
                }
            }
        }
        Ok(Self {
            fast,
            counts,
            symbols,
        })
    }

    pub(super) fn fixed_lit_len() -> Self {
        let mut lengths = [0u8; 288];
        lengths[0..=143].fill(8);
        lengths[144..=255].fill(9);
        lengths[256..=279].fill(7);
        lengths[280..=287].fill(8);
        Self::build(&lengths).expect("valid RFC 1951 fixed literal/length tree")
    }

    pub(super) fn fixed_dist() -> Self {
        let lengths = [5u8; 32];
        Self::build(&lengths).expect("valid RFC 1951 fixed distance tree")
    }
}

pub(super) enum DeflateBlockState {
    NeedHeader,
    Stored {
        remaining: usize,
    },
    Compressed {
        lit_len: Box<HuffmanTable>,
        dist: Box<HuffmanTable>,
        match_dist: usize,
        match_rem: usize,
    },
    Finished,
}

pub(crate) struct DeflateStreamDecoder<R> {
    inner: R,
    in_buf: Box<[u8; 8192]>,
    in_pos: usize,
    in_len: usize,
    in_eof: bool,
    bit_buf: u64,
    bit_count: u8,
    final_block: bool,
    state: DeflateBlockState,
    window: Box<[u8; 32768]>,
    win_pos: usize,
    total_out: u64,
}

impl<R: std::io::Read> DeflateStreamDecoder<R> {
    pub(crate) fn new(inner: R) -> Self {
        Self {
            inner,
            in_buf: Box::new([0u8; 8192]),
            in_pos: 0,
            in_len: 0,
            in_eof: false,
            bit_buf: 0,
            bit_count: 0,
            final_block: false,
            state: DeflateBlockState::NeedHeader,
            window: Box::new([0u8; 32768]),
            win_pos: 0,
            total_out: 0,
        }
    }

    pub(super) fn pull_byte(&mut self) -> std::io::Result<Option<u8>> {
        if self.in_pos >= self.in_len {
            if self.in_eof {
                return Ok(None);
            }
            self.in_pos = 0;
            self.in_len = self.inner.read(&mut self.in_buf[..])?;
            if self.in_len == 0 {
                self.in_eof = true;
                return Ok(None);
            }
        }
        let b = self.in_buf[self.in_pos];
        self.in_pos += 1;
        Ok(Some(b))
    }

    pub(super) fn fill_bits(&mut self, min_bits: u8) -> std::io::Result<()> {
        while self.bit_count < min_bits {
            let Some(b) = self.pull_byte()? else {
                break;
            };
            self.bit_buf |= u64::from(b) << self.bit_count;
            self.bit_count += 8;
        }
        Ok(())
    }

    pub(super) fn read_bits(&mut self, n: u8) -> std::io::Result<u32> {
        if n == 0 {
            return Ok(0);
        }
        self.fill_bits(n)?;
        if self.bit_count < n {
            return Err(std::io::Error::new(
                std::io::ErrorKind::UnexpectedEof,
                "Truncated DEFLATE bitstream",
            ));
        }
        let val = (self.bit_buf & ((1u64 << n) - 1)) as u32;
        self.bit_buf >>= n;
        self.bit_count -= n;
        Ok(val)
    }

    pub(super) fn align_to_byte(&mut self) {
        let drop_bits = self.bit_count & 7;
        self.bit_buf >>= drop_bits;
        self.bit_count -= drop_bits;
    }

    pub(super) fn read_aligned_byte(&mut self) -> std::io::Result<u8> {
        if self.bit_count >= 8 {
            let b = (self.bit_buf & 0xFF) as u8;
            self.bit_buf >>= 8;
            self.bit_count -= 8;
            return Ok(b);
        }
        self.pull_byte()?.ok_or_else(|| {
            std::io::Error::new(
                std::io::ErrorKind::UnexpectedEof,
                "Truncated DEFLATE stored block",
            )
        })
    }

    pub(super) fn decode_symbol(&mut self, table: &HuffmanTable) -> std::io::Result<u16> {
        self.fill_bits(15)?;
        if self.bit_count >= 9 {
            let entry = table.fast[(self.bit_buf & 0x1FF) as usize];
            if entry != 0 {
                let len = (entry >> 10) as u8;
                self.bit_buf >>= len;
                self.bit_count -= len;
                return Ok(entry & 0x3FF);
            }
        }
        let mut code: i32 = 0;
        let mut first: i32 = 0;
        let mut index: usize = 0;
        for len in 1..=15usize {
            if self.bit_count == 0 {
                return Err(std::io::Error::new(
                    std::io::ErrorKind::UnexpectedEof,
                    "Unexpected EOF decoding DEFLATE Huffman symbol",
                ));
            }
            code |= (self.bit_buf & 1) as i32;
            self.bit_buf >>= 1;
            self.bit_count -= 1;
            let count = i32::from(table.counts[len]);
            if code - count < first {
                return Ok(table.symbols[index + (code - first) as usize]);
            }
            index += count as usize;
            first = (first + count) << 1;
            code <<= 1;
        }
        Err(std::io::Error::new(
            std::io::ErrorKind::InvalidData,
            "Invalid DEFLATE Huffman code",
        ))
    }

    pub(super) fn parse_dynamic_tables(&mut self) -> std::io::Result<(HuffmanTable, HuffmanTable)> {
        let hlit = self.read_bits(5)? as usize + 257;
        let hdist = self.read_bits(5)? as usize + 1;
        let hclen = self.read_bits(4)? as usize + 4;
        if hlit > 286 || hdist > 30 {
            return Err(std::io::Error::new(
                std::io::ErrorKind::InvalidData,
                "Invalid DEFLATE dynamic table counts",
            ));
        }
        let mut cl_lengths = [0u8; 19];
        for i in 0..hclen {
            cl_lengths[DEFLATE_CL_ORDER[i]] = self.read_bits(3)? as u8;
        }
        let cl_table = HuffmanTable::build(&cl_lengths)?;

        let total = hlit + hdist;
        let mut lengths = [0u8; 318];
        let mut idx = 0usize;
        while idx < total {
            let sym = self.decode_symbol(&cl_table)?;
            match sym {
                0..=15 => {
                    lengths[idx] = sym as u8;
                    idx += 1;
                }
                16 => {
                    if idx == 0 {
                        return Err(std::io::Error::new(
                            std::io::ErrorKind::InvalidData,
                            "DEFLATE repeat code 16 at start of code lengths",
                        ));
                    }
                    let prev = lengths[idx - 1];
                    let repeat = self.read_bits(2)? as usize + 3;
                    if idx + repeat > total {
                        return Err(std::io::Error::new(
                            std::io::ErrorKind::InvalidData,
                            "DEFLATE code length repeat 16 overflows table",
                        ));
                    }
                    lengths[idx..idx + repeat].fill(prev);
                    idx += repeat;
                }
                17 => {
                    let repeat = self.read_bits(3)? as usize + 3;
                    if idx + repeat > total {
                        return Err(std::io::Error::new(
                            std::io::ErrorKind::InvalidData,
                            "DEFLATE code length repeat 17 overflows table",
                        ));
                    }
                    lengths[idx..idx + repeat].fill(0);
                    idx += repeat;
                }
                18 => {
                    let repeat = self.read_bits(7)? as usize + 11;
                    if idx + repeat > total {
                        return Err(std::io::Error::new(
                            std::io::ErrorKind::InvalidData,
                            "DEFLATE code length repeat 18 overflows table",
                        ));
                    }
                    lengths[idx..idx + repeat].fill(0);
                    idx += repeat;
                }
                _ => {
                    return Err(std::io::Error::new(
                        std::io::ErrorKind::InvalidData,
                        "Invalid DEFLATE code-length symbol",
                    ));
                }
            }
        }
        if lengths[256] == 0 {
            return Err(std::io::Error::new(
                std::io::ErrorKind::InvalidData,
                "DEFLATE dynamic block lacks end-of-block symbol 256",
            ));
        }
        let lit_len = HuffmanTable::build(&lengths[..hlit])?;
        let dist = HuffmanTable::build(&lengths[hlit..total])?;
        Ok((lit_len, dist))
    }

    #[inline]
    pub(super) fn emit_byte(&mut self, b: u8, out: &mut [u8], written: &mut usize) {
        self.window[self.win_pos] = b;
        self.win_pos = (self.win_pos + 1) & 0x7FFF;
        self.total_out += 1;
        out[*written] = b;
        *written += 1;
    }
}

impl<R: std::io::Read> std::io::Read for DeflateStreamDecoder<R> {
    fn read(&mut self, out: &mut [u8]) -> std::io::Result<usize> {
        if out.is_empty() {
            return Ok(0);
        }
        let mut written = 0usize;
        while written < out.len() {
            match &mut self.state {
                DeflateBlockState::Finished => break,
                DeflateBlockState::NeedHeader => {
                    if self.final_block {
                        self.state = DeflateBlockState::Finished;
                        break;
                    }
                    let bfinal = self.read_bits(1)?;
                    let btype = self.read_bits(2)?;
                    self.final_block = bfinal == 1;
                    match btype {
                        0 => {
                            self.align_to_byte();
                            let lo = u16::from(self.read_aligned_byte()?);
                            let hi = u16::from(self.read_aligned_byte()?);
                            let len = lo | (hi << 8);
                            let nlo = u16::from(self.read_aligned_byte()?);
                            let nhi = u16::from(self.read_aligned_byte()?);
                            let nlen = nlo | (nhi << 8);
                            if len != !nlen {
                                return Err(std::io::Error::new(
                                    std::io::ErrorKind::InvalidData,
                                    "DEFLATE stored block LEN/NLEN complement mismatch",
                                ));
                            }
                            self.state = DeflateBlockState::Stored {
                                remaining: len as usize,
                            };
                        }
                        1 => {
                            self.state = DeflateBlockState::Compressed {
                                lit_len: Box::new(HuffmanTable::fixed_lit_len()),
                                dist: Box::new(HuffmanTable::fixed_dist()),
                                match_dist: 0,
                                match_rem: 0,
                            };
                        }
                        2 => {
                            let (ll, d) = self.parse_dynamic_tables()?;
                            self.state = DeflateBlockState::Compressed {
                                lit_len: Box::new(ll),
                                dist: Box::new(d),
                                match_dist: 0,
                                match_rem: 0,
                            };
                        }
                        _ => {
                            return Err(std::io::Error::new(
                                std::io::ErrorKind::InvalidData,
                                "Reserved DEFLATE block type 3",
                            ));
                        }
                    }
                }
                DeflateBlockState::Stored { remaining } => {
                    if *remaining == 0 {
                        self.state = DeflateBlockState::NeedHeader;
                        continue;
                    }
                    let mut rem = *remaining;
                    while rem > 0 && written < out.len() {
                        let b = self.read_aligned_byte()?;
                        self.emit_byte(b, out, &mut written);
                        rem -= 1;
                    }
                    if rem == 0 {
                        self.state = DeflateBlockState::NeedHeader;
                    } else {
                        self.state = DeflateBlockState::Stored { remaining: rem };
                    }
                }
                DeflateBlockState::Compressed { .. } => {
                    let DeflateBlockState::Compressed {
                        lit_len,
                        dist,
                        mut match_dist,
                        mut match_rem,
                    } = std::mem::replace(&mut self.state, DeflateBlockState::NeedHeader)
                    else {
                        unreachable!()
                    };
                    let mut block_done = false;
                    while written < out.len() {
                        if match_rem > 0 {
                            let src_idx = self.win_pos.wrapping_sub(match_dist) & 0x7FFF;
                            let b = self.window[src_idx];
                            self.emit_byte(b, out, &mut written);
                            match_rem -= 1;
                            continue;
                        }
                        let sym = self.decode_symbol(&lit_len)?;
                        if sym < 256 {
                            self.emit_byte(sym as u8, out, &mut written);
                        } else if sym == 256 {
                            block_done = true;
                            break;
                        } else if sym <= 285 {
                            let l_idx = (sym - 257) as usize;
                            let length = usize::from(DEFLATE_LEN_BASE[l_idx])
                                + self.read_bits(DEFLATE_LEN_EXTRA[l_idx])? as usize;
                            let d_sym = self.decode_symbol(&dist)? as usize;
                            if d_sym >= 30 {
                                return Err(std::io::Error::new(
                                    std::io::ErrorKind::InvalidData,
                                    "Illegal DEFLATE distance symbol >= 30",
                                ));
                            }
                            let distance = usize::from(DEFLATE_DIST_BASE[d_sym])
                                + self.read_bits(DEFLATE_DIST_EXTRA[d_sym])? as usize;
                            if distance as u64 > self.total_out {
                                return Err(std::io::Error::new(
                                    std::io::ErrorKind::InvalidData,
                                    "DEFLATE distance references before start of stream",
                                ));
                            }
                            match_dist = distance;
                            match_rem = length;
                        } else {
                            return Err(std::io::Error::new(
                                std::io::ErrorKind::InvalidData,
                                "Illegal DEFLATE literal/length symbol >= 286",
                            ));
                        }
                    }
                    if !block_done {
                        self.state = DeflateBlockState::Compressed {
                            lit_len,
                            dist,
                            match_dist,
                            match_rem,
                        };
                    }
                }
            }
        }
        Ok(written)
    }
}

pub(super) fn validate_archive_entry_rel_path(raw_name: &str) -> Result<(PathBuf, bool), String> {
    if raw_name.is_empty() {
        return Err("Update archive contains an entry with an empty path.".to_owned());
    }
    if raw_name.starts_with('/') || raw_name.starts_with('\\') {
        return Err(format!(
            "Unsafe absolute path '{raw_name}' rejected in update archive."
        ));
    }
    if raw_name.bytes().any(|b| b < 0x20 || b == 0x7f) {
        return Err(format!(
            "Unsafe control characters in archive path '{raw_name}'."
        ));
    }
    let is_dir = raw_name.ends_with('/') || raw_name.ends_with('\\');
    let trimmed = raw_name.trim_end_matches(['/', '\\']);
    if trimmed.is_empty() {
        return Err(format!(
            "Unsafe root path '{raw_name}' rejected in update archive."
        ));
    }
    let mut rel = PathBuf::new();
    for seg in trimmed.split(['/', '\\']) {
        if seg.is_empty() || seg == "." || seg == ".." || seg.contains(':') {
            return Err(format!(
                "Unsafe path traversal or drive component in archive entry '{raw_name}'."
            ));
        }
        rel.push(seg);
    }
    Ok((rel, is_dir))
}

#[derive(Debug)]
pub(crate) struct ZipEntryRecord {
    pub rel_path: PathBuf,
    pub is_dir: bool,
    pub is_symlink: bool,
    pub method: u16,
    pub crc32: u32,
    pub compressed_size: u64,
    pub uncompressed_size: u64,
    pub local_header_offset: u64,
    #[cfg_attr(not(unix), allow(dead_code))]
    pub unix_mode: u32,
}

pub(super) fn validate_zip_extra_fields(extra: &[u8], context: &str) -> Result<bool, String> {
    let mut pos = 0usize;
    let mut saw_zip64 = false;
    while pos < extra.len() {
        if pos + 4 > extra.len() {
            return Err(format!("Truncated ZIP extra field header in {context}."));
        }
        let tag = u16::from_le_bytes([extra[pos], extra[pos + 1]]);
        let len = u16::from_le_bytes([extra[pos + 2], extra[pos + 3]]) as usize;
        pos += 4;
        if pos + len > extra.len() {
            return Err(format!(
                "Out-of-bounds ZIP extra field payload in {context}."
            ));
        }
        // Reject Info-ZIP Unicode Path (0x7075) and Info-ZIP Unicode Comment (0x6375) overrides so
        // system extractors such as `/usr/bin/ditto` can never interpret a different entry path
        // than `inspect_zip_safety`.
        if tag == 0x7075 || tag == 0x6375 {
            return Err(format!(
                "Rejected ZIP archive containing Info-ZIP Unicode override extra tag 0x{tag:04x} in {context}."
            ));
        }
        if tag == 0x0001 {
            saw_zip64 = true;
        }
        pos += len;
    }
    Ok(saw_zip64)
}

pub(super) fn verify_zip_data_descriptor(
    gap: &[u8],
    expected_crc: u32,
    expected_comp: u64,
    expected_uncomp: u64,
) -> Result<(), String> {
    let body = if gap.starts_with(b"PK\x07\x08") {
        &gap[4..]
    } else {
        gap
    };
    match body.len() {
        12 => {
            let crc = u32::from_le_bytes(body[0..4].try_into().unwrap());
            let comp = u32::from_le_bytes(body[4..8].try_into().unwrap()) as u64;
            let uncomp = u32::from_le_bytes(body[8..12].try_into().unwrap()) as u64;
            if crc != expected_crc
                || comp != (expected_comp & 0xFFFF_FFFF)
                || uncomp != (expected_uncomp & 0xFFFF_FFFF)
            {
                return Err("ZIP data descriptor CRC/size mismatch.".to_owned());
            }
            Ok(())
        }
        20 => {
            let crc = u32::from_le_bytes(body[0..4].try_into().unwrap());
            let comp = u64::from_le_bytes(body[4..12].try_into().unwrap());
            let uncomp = u64::from_le_bytes(body[12..20].try_into().unwrap());
            if crc != expected_crc || comp != expected_comp || uncomp != expected_uncomp {
                return Err("ZIP64 data descriptor CRC/size mismatch.".to_owned());
            }
            Ok(())
        }
        _ => Err(format!(
            "Invalid or unexpected {}-byte gap after streaming ZIP entry.",
            gap.len()
        )),
    }
}

pub(super) const MAX_ZIP_CENTRAL_DIR_BYTES: u64 = 64 * 1024 * 1024;

#[cfg(test)]
pub(crate) fn inspect_zip_safety(
    bytes: &[u8],
    allow_macos_bundle_symlinks: bool,
) -> Result<Vec<ZipEntryRecord>, String> {
    let mut cursor = std::io::Cursor::new(bytes);
    inspect_zip_safety_reader(&mut cursor, allow_macos_bundle_symlinks)
}

pub(crate) fn inspect_zip_safety_file(
    archive_path: &Path,
    allow_macos_bundle_symlinks: bool,
) -> Result<Vec<ZipEntryRecord>, String> {
    let mut file = std::fs::File::open(archive_path).map_err(|e| {
        format!(
            "Could not open ZIP archive '{}': {e}",
            archive_path.display()
        )
    })?;
    inspect_zip_safety_reader(&mut file, allow_macos_bundle_symlinks)
}

pub(super) fn read_exact_at<R: std::io::Read + std::io::Seek>(
    reader: &mut R,
    offset: u64,
    buf: &mut [u8],
    context: &str,
) -> Result<(), String> {
    use std::io::SeekFrom;
    reader
        .seek(SeekFrom::Start(offset))
        .map_err(|e| format!("Failed seeking to {context}: {e}"))?;
    reader
        .read_exact(buf)
        .map_err(|e| format!("Failed reading {context}: {e}"))
}

pub(super) fn scan_zip_gap_for_lfh<R: std::io::Read + std::io::Seek>(
    reader: &mut R,
    start: u64,
    end: u64,
) -> Result<bool, String> {
    use std::io::SeekFrom;
    if end <= start {
        return Ok(false);
    }
    reader
        .seek(SeekFrom::Start(start))
        .map_err(|e| format!("Failed seeking ZIP gap: {e}"))?;
    let mut rem = end - start;
    let mut prev_tail = [0u8; 3];
    let mut prev_len = 0usize;
    let mut buf = [0u8; 16 * 1024];
    while rem > 0 {
        let want = (rem as usize).min(buf.len());
        let n = reader
            .read(&mut buf[..want])
            .map_err(|e| format!("Failed reading ZIP gap: {e}"))?;
        if n == 0 {
            return Err("Truncated ZIP archive while scanning entry gap.".to_owned());
        }
        rem -= n as u64;
        if prev_len > 0 {
            let mut stitch = [0u8; 6];
            stitch[..prev_len].copy_from_slice(&prev_tail[..prev_len]);
            let copy_n = n.min(3);
            stitch[prev_len..prev_len + copy_n].copy_from_slice(&buf[..copy_n]);
            if stitch[..prev_len + copy_n]
                .windows(4)
                .any(|w| w == b"PK\x03\x04")
            {
                return Ok(true);
            }
        }
        if buf[..n].windows(4).any(|w| w == b"PK\x03\x04") {
            return Ok(true);
        }
        if n >= 3 {
            prev_tail.copy_from_slice(&buf[n - 3..n]);
            prev_len = 3;
        } else {
            let mut combined = [0u8; 6];
            combined[..prev_len].copy_from_slice(&prev_tail[..prev_len]);
            combined[prev_len..prev_len + n].copy_from_slice(&buf[..n]);
            let tot = prev_len + n;
            let keep = tot.min(3);
            prev_tail[..keep].copy_from_slice(&combined[tot - keep..tot]);
            prev_len = keep;
        }
    }
    Ok(false)
}

pub(crate) fn inspect_zip_safety_reader<R: std::io::Read + std::io::Seek>(
    reader: &mut R,
    allow_macos_bundle_symlinks: bool,
) -> Result<Vec<ZipEntryRecord>, String> {
    use std::io::SeekFrom;
    let total_len = reader
        .seek(SeekFrom::End(0))
        .map_err(|e| format!("Could not determine ZIP archive size: {e}"))?;
    if total_len < 22 {
        return Err("Archive is too small to be a valid ZIP file.".to_owned());
    }
    let tail_len = total_len.min(22 + 65_535 + 20) as usize;
    let tail_base = total_len - tail_len as u64;
    let mut tail = vec![0u8; tail_len];
    read_exact_at(reader, tail_base, &mut tail, "ZIP EOCD tail")?;

    let search_start = tail.len().saturating_sub(22 + 65_535);
    let mut eocd_rel = None;
    for pos in (search_start..=tail.len() - 22).rev() {
        if &tail[pos..pos + 4] == b"PK\x05\x06" {
            let comment_len = u16::from_le_bytes([tail[pos + 20], tail[pos + 21]]) as usize;
            if pos + 22 + comment_len == tail.len() {
                eocd_rel = Some(pos);
                break;
            }
        }
    }
    let eocd_pos = eocd_rel
        .ok_or_else(|| "Invalid ZIP archive: End of Central Directory not found.".to_owned())?;
    let eocd = tail_base + eocd_pos as u64;
    let mut total_entries = u16::from_le_bytes([tail[eocd_pos + 10], tail[eocd_pos + 11]]) as u64;
    let mut cd_size = u32::from_le_bytes([
        tail[eocd_pos + 12],
        tail[eocd_pos + 13],
        tail[eocd_pos + 14],
        tail[eocd_pos + 15],
    ]) as u64;
    let mut cd_offset = u32::from_le_bytes([
        tail[eocd_pos + 16],
        tail[eocd_pos + 17],
        tail[eocd_pos + 18],
        tail[eocd_pos + 19],
    ]) as u64;
    let mut expected_after_cd = eocd;

    if (total_entries == 0xFFFF || cd_size == 0xFFFF_FFFF || cd_offset == 0xFFFF_FFFF) && eocd >= 20
    {
        let mut loc_buf = [0u8; 20];
        read_exact_at(reader, eocd - 20, &mut loc_buf, "ZIP64 EOCD locator")?;
        if &loc_buf[0..4] == b"PK\x06\x07" {
            let z64_eocd = u64::from_le_bytes(loc_buf[8..16].try_into().unwrap());
            if z64_eocd.checked_add(56).is_none_or(|end| end > total_len) {
                return Err("Corrupt ZIP64 End of Central Directory record.".to_owned());
            }
            let mut z64_hdr = [0u8; 56];
            read_exact_at(reader, z64_eocd, &mut z64_hdr, "ZIP64 EOCD record")?;
            if &z64_hdr[0..4] != b"PK\x06\x06" {
                return Err("Corrupt ZIP64 End of Central Directory record.".to_owned());
            }
            total_entries = u64::from_le_bytes(z64_hdr[32..40].try_into().unwrap());
            cd_size = u64::from_le_bytes(z64_hdr[40..48].try_into().unwrap());
            cd_offset = u64::from_le_bytes(z64_hdr[48..56].try_into().unwrap());
            expected_after_cd = z64_eocd;
        }
    }

    if total_entries > MAX_ARCHIVE_ENTRIES as u64 {
        return Err(format!(
            "Update ZIP contains {total_entries} entries, exceeding safety limit ({MAX_ARCHIVE_ENTRIES})."
        ));
    }
    if cd_size > MAX_ZIP_CENTRAL_DIR_BYTES {
        return Err(format!(
            "Update ZIP Central Directory ({cd_size} bytes) exceeds safety limit."
        ));
    }
    let cd_end = cd_offset
        .checked_add(cd_size)
        .ok_or_else(|| "Invalid ZIP central directory bounds.".to_owned())?;
    if cd_end > total_len {
        return Err("Truncated ZIP central directory.".to_owned());
    }
    if cd_end != expected_after_cd {
        return Err(
            "Rejected ZIP archive with unreferenced bytes between Central Directory and EOCD."
                .to_owned(),
        );
    }

    let mut cd_bytes = vec![0u8; cd_size as usize];
    read_exact_at(reader, cd_offset, &mut cd_bytes, "ZIP Central Directory")?;

    let mut records = Vec::with_capacity(total_entries as usize);
    let mut lfh_spans: Vec<(u64, u64, u16, u32, u64, u64)> =
        Vec::with_capacity(total_entries as usize);
    let mut cursor = 0usize;
    let end_usize = cd_bytes.len();
    let mut cumulative_uncompressed: u64 = 0;
    let mut lfh_var_scratch: Vec<u8> = Vec::new();

    for _ in 0..total_entries {
        if cursor + 46 > end_usize || &cd_bytes[cursor..cursor + 4] != b"PK\x01\x02" {
            return Err("Corrupt ZIP central directory entry header.".to_owned());
        }
        let version_made_by = u16::from_le_bytes([cd_bytes[cursor + 4], cd_bytes[cursor + 5]]);
        let creator_os = version_made_by >> 8;
        let flags = u16::from_le_bytes([cd_bytes[cursor + 8], cd_bytes[cursor + 9]]);
        if (flags & 0x0001) != 0 {
            return Err("Encrypted ZIP entries are not allowed in NeoFlash updates.".to_owned());
        }
        let method = u16::from_le_bytes([cd_bytes[cursor + 10], cd_bytes[cursor + 11]]);
        if method != 0 && method != 8 {
            return Err(format!(
                "Unsupported ZIP compression method {method} (expected Stored=0 or Deflate=8)."
            ));
        }
        let crc32 = u32::from_le_bytes(cd_bytes[cursor + 16..cursor + 20].try_into().unwrap());
        let comp_32 = u32::from_le_bytes(cd_bytes[cursor + 20..cursor + 24].try_into().unwrap());
        let uncomp_32 = u32::from_le_bytes(cd_bytes[cursor + 24..cursor + 28].try_into().unwrap());
        let name_len = u16::from_le_bytes([cd_bytes[cursor + 28], cd_bytes[cursor + 29]]) as usize;
        let extra_len = u16::from_le_bytes([cd_bytes[cursor + 30], cd_bytes[cursor + 31]]) as usize;
        let comment_len =
            u16::from_le_bytes([cd_bytes[cursor + 32], cd_bytes[cursor + 33]]) as usize;
        let disk_start = u16::from_le_bytes([cd_bytes[cursor + 34], cd_bytes[cursor + 35]]);
        let external_attr =
            u32::from_le_bytes(cd_bytes[cursor + 38..cursor + 42].try_into().unwrap());
        let lfh_32 = u32::from_le_bytes(cd_bytes[cursor + 42..cursor + 46].try_into().unwrap());

        let name_start = cursor + 46;
        let extra_start = name_start
            .checked_add(name_len)
            .ok_or_else(|| "ZIP entry header overflow.".to_owned())?;
        let comment_start = extra_start
            .checked_add(extra_len)
            .ok_or_else(|| "ZIP entry extra overflow.".to_owned())?;
        let next_cursor = comment_start
            .checked_add(comment_len)
            .ok_or_else(|| "ZIP entry comment overflow.".to_owned())?;
        if next_cursor > end_usize {
            return Err("Truncated ZIP central directory entry.".to_owned());
        }

        let cd_name_bytes = &cd_bytes[name_start..extra_start];
        let raw_name = std::str::from_utf8(cd_name_bytes)
            .map_err(|_| "ZIP entry filename is not valid UTF-8.".to_owned())?;
        let (rel_path, name_is_dir) = validate_archive_entry_rel_path(raw_name)?;
        let cd_extra = &cd_bytes[extra_start..comment_start];
        let _ = validate_zip_extra_fields(cd_extra, "Central Directory")?;

        let mut uncompressed_size = u64::from(uncomp_32);
        let mut compressed_size = u64::from(comp_32);
        let mut local_header_offset = u64::from(lfh_32);

        if uncomp_32 == 0xFFFF_FFFF
            || comp_32 == 0xFFFF_FFFF
            || lfh_32 == 0xFFFF_FFFF
            || disk_start == 0xFFFF
        {
            parse_zip64_extra(
                cd_extra,
                uncomp_32 == 0xFFFF_FFFF,
                comp_32 == 0xFFFF_FFFF,
                lfh_32 == 0xFFFF_FFFF,
                &mut uncompressed_size,
                &mut compressed_size,
                &mut local_header_offset,
            )?;
        }

        // Cross-check the corresponding Local File Header (`PK\x03\x04`) against the Central
        // Directory record by seeking directly in the file (`B-21`).
        if local_header_offset
            .checked_add(30)
            .is_none_or(|end| end > cd_offset)
        {
            return Err(format!(
                "Corrupt or out-of-bounds ZIP Local File Header for '{}'.",
                rel_path.display()
            ));
        }
        let mut lfh_hdr = [0u8; 30];
        read_exact_at(
            reader,
            local_header_offset,
            &mut lfh_hdr,
            "ZIP Local File Header",
        )?;
        if &lfh_hdr[0..4] != b"PK\x03\x04" {
            return Err(format!(
                "Corrupt or out-of-bounds ZIP Local File Header for '{}'.",
                rel_path.display()
            ));
        }
        let lfh_flags = u16::from_le_bytes([lfh_hdr[6], lfh_hdr[7]]);
        let lfh_method = u16::from_le_bytes([lfh_hdr[8], lfh_hdr[9]]);
        if (lfh_flags & 0x0001) != 0 || lfh_method != method {
            return Err(format!(
                "Rejected ZIP entry '{}': Local File Header flags/method mismatch.",
                rel_path.display()
            ));
        }
        let lfh_name_len = u16::from_le_bytes([lfh_hdr[26], lfh_hdr[27]]) as usize;
        let lfh_extra_len = u16::from_le_bytes([lfh_hdr[28], lfh_hdr[29]]) as usize;
        let lfh_var_len = lfh_name_len + lfh_extra_len;
        let data_start = local_header_offset
            .checked_add(30 + lfh_var_len as u64)
            .ok_or_else(|| "ZIP LFH header overflow.".to_owned())?;
        let data_end = data_start
            .checked_add(compressed_size)
            .ok_or_else(|| "ZIP payload end overflow.".to_owned())?;
        if data_end > cd_offset {
            return Err(format!(
                "ZIP entry '{}' payload overlaps Central Directory.",
                rel_path.display()
            ));
        }
        lfh_var_scratch.resize(lfh_var_len, 0);
        if lfh_var_len > 0 {
            read_exact_at(
                reader,
                local_header_offset + 30,
                &mut lfh_var_scratch,
                "ZIP Local File Header variable fields",
            )?;
        }
        if &lfh_var_scratch[..lfh_name_len] != cd_name_bytes {
            return Err(format!(
                "Rejected ZIP archive: Local File Header filename does not match Central Directory filename for '{}'.",
                rel_path.display()
            ));
        }
        let _ = validate_zip_extra_fields(&lfh_var_scratch[lfh_name_len..], "Local File Header")?;
        lfh_spans.push((
            local_header_offset,
            data_end,
            lfh_flags,
            crc32,
            compressed_size,
            uncompressed_size,
        ));

        if uncompressed_size > MAX_ARCHIVE_ENTRY_BYTES as u64 {
            return Err(format!(
                "ZIP entry '{}' uncompressed size ({uncompressed_size} bytes) exceeds safety limit.",
                rel_path.display()
            ));
        }
        cumulative_uncompressed = cumulative_uncompressed
            .checked_add(uncompressed_size)
            .ok_or_else(|| "ZIP total uncompressed size overflow.".to_owned())?;
        if cumulative_uncompressed > MAX_ARCHIVE_TOTAL_BYTES {
            return Err(format!(
                "ZIP total uncompressed size ({cumulative_uncompressed} bytes) exceeds safety limit."
            ));
        }

        let unix_mode = if creator_os == 3 {
            external_attr >> 16
        } else {
            0
        };
        let unix_ftype = unix_mode & 0o170000;
        let dos_reparse = (creator_os == 0 || creator_os == 10) && (external_attr & 0x0400) != 0;
        let is_symlink = unix_ftype == 0o120000 || dos_reparse;
        let is_dir = name_is_dir || unix_ftype == 0o040000;

        if unix_ftype != 0
            && unix_ftype != 0o100000
            && unix_ftype != 0o040000
            && unix_ftype != 0o120000
        {
            return Err(format!(
                "ZIP entry '{}' has forbidden special file mode 0o{unix_mode:o}.",
                rel_path.display()
            ));
        }

        if is_symlink {
            if !allow_macos_bundle_symlinks {
                return Err(format!(
                    "ZIP entry '{}' is a symlink, which is forbidden in portable update archives.",
                    rel_path.display()
                ));
            }
            if uncompressed_size > 4096 {
                return Err(format!(
                    "ZIP symlink '{}' target exceeds 4096 bytes.",
                    rel_path.display()
                ));
            }
            let mut target_bytes = Vec::with_capacity(uncompressed_size as usize);
            stream_zip_entry_payload_reader(
                reader,
                total_len,
                ZipPayloadSlice {
                    method,
                    expected_crc32: crc32,
                    compressed_size,
                    uncompressed_size,
                    local_header_offset,
                    rel_path: &rel_path,
                },
                &mut target_bytes,
            )?;
            let target_str = std::str::from_utf8(&target_bytes).map_err(|_| {
                format!(
                    "Symlink '{}' target is not valid UTF-8.",
                    rel_path.display()
                )
            })?;
            verify_zip_bundle_symlink_target(&rel_path, target_str)?;
        }

        records.push(ZipEntryRecord {
            rel_path,
            is_dir,
            is_symlink,
            method,
            crc32,
            compressed_size,
            uncompressed_size,
            local_header_offset,
            unix_mode,
        });
        cursor = next_cursor;
    }

    if cursor != end_usize {
        return Err("Unparsed trailing bytes inside ZIP Central Directory.".to_owned());
    }

    // Reject duplicate normalized paths (case-insensitively across macOS APFS / Windows NTFS)
    // and forbid any entry from traversing through a symlink directory inside the same archive.
    {
        let mut seen_paths_lower = std::collections::BTreeSet::new();
        let mut symlink_prefixes_lower = Vec::new();
        for rec in &records {
            let norm_lower = rec
                .rel_path
                .to_string_lossy()
                .replace('\\', "/")
                .trim_end_matches('/')
                .to_ascii_lowercase();
            if !seen_paths_lower.insert(norm_lower.clone()) {
                return Err(format!(
                    "Rejected ZIP archive with duplicate entry path '{}'.",
                    rec.rel_path.display()
                ));
            }
            if rec.is_symlink {
                symlink_prefixes_lower.push((format!("{norm_lower}/"), rec.rel_path.clone()));
            }
        }
        for (sym_prefix, sym_display) in &symlink_prefixes_lower {
            for rec in &records {
                let norm_lower = rec
                    .rel_path
                    .to_string_lossy()
                    .replace('\\', "/")
                    .to_ascii_lowercase();
                if norm_lower.starts_with(sym_prefix) {
                    return Err(format!(
                        "Rejected ZIP archive entry '{}' traversing through symlink directory '{}'.",
                        rec.rel_path.display(),
                        sym_display.display()
                    ));
                }
            }
        }
    }

    // Verify sorted Local File Headers start at offset 0 and span contiguously to `cd_offset`
    // with zero unreferenced `PK\x03\x04` records.
    if lfh_spans.is_empty() {
        if cd_offset != 0 {
            return Err("Rejected empty ZIP archive with unreferenced leading bytes.".to_owned());
        }
    } else {
        lfh_spans.sort_unstable_by_key(|s| s.0);
        if lfh_spans[0].0 != 0 {
            return Err(
                "Rejected ZIP archive with unreferenced leading data before first Local File Header."
                    .to_owned(),
            );
        }
        for idx in 0..lfh_spans.len() {
            let (_lfh_off, data_end, lfh_flags, crc32, comp_sz, uncomp_sz) = lfh_spans[idx];
            let next_off = if idx + 1 < lfh_spans.len() {
                lfh_spans[idx + 1].0
            } else {
                cd_offset
            };
            if next_off < data_end {
                return Err(
                    "Rejected ZIP archive with overlapping Local File Header entries.".to_owned(),
                );
            }
            let gap_len = next_off - data_end;
            if gap_len > 0 {
                if scan_zip_gap_for_lfh(reader, data_end, next_off)? {
                    return Err(
                        "Rejected ZIP archive containing an unreferenced Local File Header."
                            .to_owned(),
                    );
                }
                if (lfh_flags & 0x0008) != 0 {
                    if gap_len > 24 {
                        return Err(format!(
                            "Invalid or unexpected {gap_len}-byte gap after streaming ZIP entry."
                        ));
                    }
                    let mut gap_buf = [0u8; 24];
                    read_exact_at(
                        reader,
                        data_end,
                        &mut gap_buf[..gap_len as usize],
                        "ZIP data descriptor",
                    )?;
                    verify_zip_data_descriptor(
                        &gap_buf[..gap_len as usize],
                        crc32,
                        comp_sz,
                        uncomp_sz,
                    )?;
                } else {
                    return Err(
                        "Rejected ZIP archive with unreferenced gap bytes between Local File Headers."
                            .to_owned(),
                    );
                }
            } else if (lfh_flags & 0x0008) != 0 {
                return Err(
                    "Invalid or unexpected 0-byte gap after streaming ZIP entry.".to_owned(),
                );
            }
        }
    }

    Ok(records)
}

pub(super) fn parse_zip64_extra(
    extra: &[u8],
    need_uncomp: bool,
    need_comp: bool,
    need_lfh: bool,
    uncompressed_size: &mut u64,
    compressed_size: &mut u64,
    local_header_offset: &mut u64,
) -> Result<(), String> {
    let mut pos = 0usize;
    while pos + 4 <= extra.len() {
        let tag = u16::from_le_bytes([extra[pos], extra[pos + 1]]);
        let len = u16::from_le_bytes([extra[pos + 2], extra[pos + 3]]) as usize;
        pos += 4;
        if pos + len > extra.len() {
            return Err("Truncated extra field in ZIP central directory.".to_owned());
        }
        if tag == 0x0001 {
            let field = &extra[pos..pos + len];
            let mut fpos = 0usize;
            if need_uncomp {
                if fpos + 8 > field.len() {
                    return Err("Truncated ZIP64 uncompressed size.".to_owned());
                }
                *uncompressed_size = u64::from_le_bytes(field[fpos..fpos + 8].try_into().unwrap());
                fpos += 8;
            }
            if need_comp {
                if fpos + 8 > field.len() {
                    return Err("Truncated ZIP64 compressed size.".to_owned());
                }
                *compressed_size = u64::from_le_bytes(field[fpos..fpos + 8].try_into().unwrap());
                fpos += 8;
            }
            if need_lfh {
                if fpos + 8 > field.len() {
                    return Err("Truncated ZIP64 local header offset.".to_owned());
                }
                *local_header_offset =
                    u64::from_le_bytes(field[fpos..fpos + 8].try_into().unwrap());
            }
            return Ok(());
        }
        pos += len;
    }
    Err("Missing required ZIP64 extra field.".to_owned())
}

pub(super) fn verify_zip_bundle_symlink_target(
    entry_rel: &Path,
    target_raw: &str,
) -> Result<(), String> {
    if target_raw.is_empty() || target_raw.starts_with('/') || target_raw.starts_with('\\') {
        return Err(format!(
            "Rejected symlink '{}' pointing to absolute or empty target '{target_raw}'.",
            entry_rel.display()
        ));
    }
    let mut comps = entry_rel.components();
    let Some(std::path::Component::Normal(first)) = comps.next() else {
        return Err(format!(
            "Unsafe symlink location '{}'.",
            entry_rel.display()
        ));
    };
    if first != "NeoFlash.app" {
        return Err(format!(
            "Rejected symlink '{}' outside NeoFlash.app.",
            entry_rel.display()
        ));
    }
    // Depth inside NeoFlash.app excluding the symlink filename itself.
    let mut parts: Vec<String> = comps
        .filter_map(|c| match c {
            std::path::Component::Normal(s) => Some(s.to_string_lossy().into_owned()),
            _ => None,
        })
        .collect();
    if parts.pop().is_none() {
        return Err("NeoFlash.app itself cannot be a symlink.".to_owned());
    }
    for seg in target_raw.split('/') {
        if seg.is_empty() || seg == "." {
            continue;
        }
        if seg == ".." {
            if parts.pop().is_none() {
                return Err(format!(
                    "Rejected symlink '{}' escaping NeoFlash.app via '{target_raw}'.",
                    entry_rel.display()
                ));
            }
        } else {
            parts.push(seg.to_owned());
        }
    }
    Ok(())
}

#[derive(Clone, Copy)]
pub(super) struct ZipPayloadSlice<'a> {
    pub(super) method: u16,
    pub(super) expected_crc32: u32,
    pub(super) compressed_size: u64,
    pub(super) uncompressed_size: u64,
    pub(super) local_header_offset: u64,
    pub(super) rel_path: &'a Path,
}

pub(super) fn stream_zip_entry_payload_reader<
    R: std::io::Read + std::io::Seek,
    W: std::io::Write,
>(
    archive: &mut R,
    archive_len: u64,
    spec: ZipPayloadSlice<'_>,
    writer: &mut W,
) -> Result<(), String> {
    use std::io::{Read as _, SeekFrom};

    let ZipPayloadSlice {
        method,
        expected_crc32,
        compressed_size,
        uncompressed_size,
        local_header_offset,
        rel_path,
    } = spec;

    if uncompressed_size > MAX_ARCHIVE_ENTRY_BYTES as u64 {
        return Err(format!(
            "ZIP entry '{}' uncompressed size ({uncompressed_size} bytes) exceeds safety limit.",
            rel_path.display()
        ));
    }
    if local_header_offset
        .checked_add(30)
        .is_none_or(|end| end > archive_len)
    {
        return Err(format!(
            "Corrupt ZIP local file header for '{}'.",
            rel_path.display()
        ));
    }
    let mut lfh_hdr = [0u8; 30];
    read_exact_at(
        archive,
        local_header_offset,
        &mut lfh_hdr,
        "ZIP entry local file header",
    )?;
    if &lfh_hdr[0..4] != b"PK\x03\x04" {
        return Err(format!(
            "Corrupt ZIP local file header for '{}'.",
            rel_path.display()
        ));
    }
    let lfh_name_len = u16::from_le_bytes([lfh_hdr[26], lfh_hdr[27]]) as u64;
    let lfh_extra_len = u16::from_le_bytes([lfh_hdr[28], lfh_hdr[29]]) as u64;
    let data_start = local_header_offset
        .checked_add(30)
        .and_then(|v| v.checked_add(lfh_name_len))
        .and_then(|v| v.checked_add(lfh_extra_len))
        .ok_or_else(|| "ZIP local file header overflow.".to_owned())?;
    let data_end = data_start
        .checked_add(compressed_size)
        .ok_or_else(|| "ZIP entry payload overflow.".to_owned())?;
    if data_end > archive_len {
        return Err(format!(
            "Truncated ZIP entry payload for '{}'.",
            rel_path.display()
        ));
    }
    archive
        .seek(SeekFrom::Start(data_start))
        .map_err(|e| format!("Failed seeking ZIP entry '{}': {e}", rel_path.display()))?;

    let mut crc = Crc32Hasher::new();
    let mut written_total: u64 = 0;
    let mut chunk = [0u8; 64 * 1024];

    match method {
        0 => {
            if compressed_size != uncompressed_size {
                return Err(format!(
                    "Stored ZIP entry '{}' length mismatch ({compressed_size} vs {uncompressed_size}).",
                    rel_path.display()
                ));
            }
            let mut rem = compressed_size;
            while rem > 0 {
                let want = (rem as usize).min(chunk.len());
                let n = archive.read(&mut chunk[..want]).map_err(|e| {
                    format!("Failed reading ZIP entry '{}': {e}", rel_path.display())
                })?;
                if n == 0 {
                    return Err(format!(
                        "Truncated ZIP entry payload for '{}'.",
                        rel_path.display()
                    ));
                }
                crc.update(&chunk[..n]);
                writer.write_all(&chunk[..n]).map_err(|e| {
                    format!("Could not write ZIP entry '{}': {e}", rel_path.display())
                })?;
                written_total += n as u64;
                rem -= n as u64;
            }
        }
        8 => {
            if uncompressed_size == 0 && compressed_size <= 2 {
                let mut tiny = [0u8; 2];
                archive
                    .read_exact(&mut tiny[..compressed_size as usize])
                    .map_err(|e| {
                        format!(
                            "Truncated empty DEFLATE entry '{}': {e}",
                            rel_path.display()
                        )
                    })?;
                if compressed_size == 0 || tiny == [0x03, 0x00] {
                    written_total = 0;
                } else {
                    let cap = (MAX_ARCHIVE_ENTRY_BYTES as u64).saturating_add(1);
                    let mut decoder =
                        DeflateStreamDecoder::new(&tiny[..compressed_size as usize]).take(cap);
                    let n = decoder.read(&mut chunk).map_err(|e| {
                        format!(
                            "Deflate decompression failed for ZIP entry '{}': {e}",
                            rel_path.display()
                        )
                    })?;
                    written_total += n as u64;
                }
            } else {
                let cap = (MAX_ARCHIVE_ENTRY_BYTES as u64).saturating_add(1);
                let comp_stream = (&mut *archive).take(compressed_size);
                let mut decoder = DeflateStreamDecoder::new(comp_stream).take(cap);
                loop {
                    let n = decoder.read(&mut chunk).map_err(|e| {
                        format!(
                            "Deflate decompression failed for ZIP entry '{}': {e}",
                            rel_path.display()
                        )
                    })?;
                    if n == 0 {
                        break;
                    }
                    written_total += n as u64;
                    if written_total > MAX_ARCHIVE_ENTRY_BYTES as u64 {
                        return Err(format!(
                            "ZIP entry '{}' decompressed output exceeds {MAX_ARCHIVE_ENTRY_BYTES}-byte limit.",
                            rel_path.display()
                        ));
                    }
                    crc.update(&chunk[..n]);
                    writer.write_all(&chunk[..n]).map_err(|e| {
                        format!("Could not write ZIP entry '{}': {e}", rel_path.display())
                    })?;
                }
            }
        }
        other => {
            return Err(format!("Unsupported ZIP compression method {other}."));
        }
    }

    if written_total != uncompressed_size {
        return Err(format!(
            "ZIP entry '{}' decompressed to {written_total} bytes, expected {uncompressed_size}.",
            rel_path.display()
        ));
    }
    let actual_crc = crc.finalize();
    if actual_crc != expected_crc32 {
        return Err(format!(
            "CRC-32 mismatch for ZIP entry '{}' (expected 0x{expected_crc32:08x}, got 0x{actual_crc:08x}).",
            rel_path.display()
        ));
    }
    Ok(())
}

fn ensure_real_directory_chain(dest_dir: &Path, rel_dir: &Path) -> Result<(), String> {
    if !dest_dir.exists() {
        std::fs::create_dir_all(dest_dir).map_err(|e| {
            format!(
                "Could not create extraction destination '{}': {e}",
                dest_dir.display()
            )
        })?;
    }
    let root_meta = std::fs::symlink_metadata(dest_dir).map_err(|e| {
        format!(
            "Could not inspect extraction destination '{}': {e}",
            dest_dir.display()
        )
    })?;
    if root_meta.file_type().is_symlink() || !root_meta.is_dir() {
        return Err(format!(
            "Refusing archive extraction through symlink destination '{}'.",
            dest_dir.display()
        ));
    }
    let mut cur = dest_dir.to_path_buf();
    for comp in rel_dir.components() {
        let std::path::Component::Normal(seg) = comp else {
            continue;
        };
        cur.push(seg);
        match std::fs::symlink_metadata(&cur) {
            Ok(meta) => {
                if meta.file_type().is_symlink() || !meta.is_dir() {
                    return Err(format!(
                        "Refusing archive extraction through symlink or non-directory '{}'.",
                        cur.display()
                    ));
                }
            }
            Err(err) if err.kind() == std::io::ErrorKind::NotFound => {
                std::fs::create_dir(&cur)
                    .map_err(|e| format!("Could not create directory '{}': {e}", cur.display()))?;
            }
            Err(err) => {
                return Err(format!(
                    "Could not inspect extraction directory '{}': {err}",
                    cur.display()
                ));
            }
        }
    }
    Ok(())
}

pub(crate) fn extract_zip_archive_safely(
    archive_path: &Path,
    dest_dir: &Path,
    allow_macos_bundle_symlinks: bool,
) -> Result<(), String> {
    use std::io::{Seek as _, SeekFrom};

    let mut file = std::fs::File::open(archive_path).map_err(|e| {
        format!(
            "Could not open ZIP archive '{}': {e}",
            archive_path.display()
        )
    })?;
    let archive_len = file.seek(SeekFrom::End(0)).map_err(|e| {
        format!(
            "Could not inspect ZIP archive '{}': {e}",
            archive_path.display()
        )
    })?;
    let records = inspect_zip_safety_reader(&mut file, allow_macos_bundle_symlinks)?;
    for entry in &records {
        let out_path = dest_dir.join(&entry.rel_path);
        if entry.is_dir {
            ensure_real_directory_chain(dest_dir, &entry.rel_path)?;
            continue;
        }
        if let Some(rel_parent) = entry.rel_path.parent() {
            ensure_real_directory_chain(dest_dir, rel_parent)?;
        } else {
            ensure_real_directory_chain(dest_dir, Path::new(""))?;
        }
        let payload_spec = ZipPayloadSlice {
            method: entry.method,
            expected_crc32: entry.crc32,
            compressed_size: entry.compressed_size,
            uncompressed_size: entry.uncompressed_size,
            local_header_offset: entry.local_header_offset,
            rel_path: &entry.rel_path,
        };
        if entry.is_symlink {
            #[cfg(unix)]
            {
                let mut target_bytes = Vec::with_capacity(entry.uncompressed_size as usize);
                stream_zip_entry_payload_reader(
                    &mut file,
                    archive_len,
                    payload_spec,
                    &mut target_bytes,
                )?;
                let target_str = std::str::from_utf8(&target_bytes)
                    .map_err(|_| "Invalid symlink UTF-8.".to_owned())?;
                std::os::unix::fs::symlink(target_str, &out_path).map_err(|e| {
                    format!(
                        "Could not create staged symlink '{}': {e}",
                        out_path.display()
                    )
                })?;
                continue;
            }
            #[cfg(not(unix))]
            {
                return Err(format!(
                    "Symlink entry '{}' is not supported on this platform.",
                    out_path.display()
                ));
            }
        }
        if std::fs::symlink_metadata(&out_path).is_ok_and(|meta| meta.file_type().is_symlink()) {
            return Err(format!(
                "Refusing to overwrite symlink destination '{}'.",
                out_path.display()
            ));
        }
        let mut out_file = std::fs::File::create(&out_path).map_err(|e| {
            format!(
                "Could not create extracted file '{}': {e}",
                out_path.display()
            )
        })?;
        stream_zip_entry_payload_reader(&mut file, archive_len, payload_spec, &mut out_file)?;
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            let is_exec = (entry.unix_mode & 0o111) != 0
                || entry
                    .rel_path
                    .extension()
                    .and_then(|s| s.to_str())
                    .is_some_and(|ext| ext.eq_ignore_ascii_case("exe"));
            let mode = if is_exec { 0o755 } else { 0o644 };
            let _ = std::fs::set_permissions(&out_path, std::fs::Permissions::from_mode(mode));
        }
    }
    Ok(())
}

pub(super) fn skip_gzip_cstr<R: std::io::Read>(
    reader: &mut R,
    max_bytes: usize,
    field_name: &str,
) -> Result<(), String> {
    let mut byte = [0u8; 1];
    for _ in 0..max_bytes {
        reader
            .read_exact(&mut byte)
            .map_err(|_| format!("Unterminated GZIP {field_name} header."))?;
        if byte[0] == 0 {
            return Ok(());
        }
    }
    Err(format!(
        "GZIP {field_name} header exceeds {max_bytes}-byte limit."
    ))
}

pub(super) fn parse_gzip_header_from_reader<R: std::io::Read>(
    reader: &mut R,
) -> Result<(), String> {
    let mut hdr = [0u8; 10];
    reader
        .read_exact(&mut hdr)
        .map_err(|_| "Archive is not a valid GZIP stream (missing 1f 8b magic).".to_owned())?;
    if hdr[0] != 0x1f || hdr[1] != 0x8b {
        return Err("Archive is not a valid GZIP stream (missing 1f 8b magic).".to_owned());
    }
    if hdr[2] != 8 {
        return Err(format!("Unsupported GZIP compression method {}.", hdr[2]));
    }
    let flags = hdr[3];
    if (flags & 0b1110_0000) != 0 {
        return Err("Unsupported reserved GZIP header flags.".to_owned());
    }
    if (flags & 0x04) != 0 {
        let mut xlen_buf = [0u8; 2];
        reader
            .read_exact(&mut xlen_buf)
            .map_err(|_| "Truncated GZIP FEXTRA header.".to_owned())?;
        let xlen = u16::from_le_bytes(xlen_buf) as u64;
        discard_exact(reader, xlen).map_err(|_| "Truncated GZIP FEXTRA payload.".to_owned())?;
    }
    if (flags & 0x08) != 0 {
        skip_gzip_cstr(reader, 4096, "FNAME")?;
    }
    if (flags & 0x10) != 0 {
        skip_gzip_cstr(reader, 16384, "FCOMMENT")?;
    }
    if (flags & 0x02) != 0 {
        let mut fhcrc = [0u8; 2];
        reader
            .read_exact(&mut fhcrc)
            .map_err(|_| "Truncated GZIP FHCRC header.".to_owned())?;
    }
    Ok(())
}

pub(super) struct GzipVerifiedReader<R> {
    pub(super) decoder: std::io::Take<DeflateStreamDecoder<std::io::Take<R>>>,
    pub(super) max_uncompressed: u64,
    pub(super) crc: Crc32Hasher,
    pub(super) total_out: u64,
    pub(super) expected_crc: u32,
    pub(super) expected_isize: u32,
    pub(super) verified_eof: bool,
}

impl<R: std::io::Read + std::io::Seek> GzipVerifiedReader<R> {
    pub(super) fn from_seekable(mut source: R, max_uncompressed: u64) -> Result<Self, String> {
        use std::io::{Read as _, SeekFrom};
        let total_len = source
            .seek(SeekFrom::End(0))
            .map_err(|e| format!("Could not determine GZIP size: {e}"))?;
        if total_len < 18 {
            return Err("Archive is not a valid GZIP stream (missing 1f 8b magic).".to_owned());
        }
        let mut trailer = [0u8; 8];
        source
            .seek(SeekFrom::Start(total_len - 8))
            .map_err(|e| format!("Could not seek GZIP trailer: {e}"))?;
        source
            .read_exact(&mut trailer)
            .map_err(|_| "Truncated GZIP trailer.".to_owned())?;
        let expected_crc = u32::from_le_bytes(trailer[0..4].try_into().unwrap());
        let expected_isize = u32::from_le_bytes(trailer[4..8].try_into().unwrap());

        source
            .seek(SeekFrom::Start(0))
            .map_err(|e| format!("Could not seek GZIP header: {e}"))?;
        parse_gzip_header_from_reader(&mut source)?;
        let header_end = source
            .stream_position()
            .map_err(|e| format!("Could not determine GZIP payload offset: {e}"))?;
        if header_end + 8 > total_len {
            return Err("Truncated GZIP payload or trailer.".to_owned());
        }
        let deflate_len = (total_len - 8) - header_end;
        let deflate_stream = source.take(deflate_len);
        let decoder =
            DeflateStreamDecoder::new(deflate_stream).take(max_uncompressed.saturating_add(1));
        Ok(Self {
            decoder,
            max_uncompressed,
            crc: Crc32Hasher::new(),
            total_out: 0,
            expected_crc,
            expected_isize,
            verified_eof: false,
        })
    }
}

impl<R: std::io::Read> GzipVerifiedReader<R> {
    pub(super) fn finish_and_verify(&mut self) -> Result<u64, String> {
        use std::io::Read as _;
        let mut drain = [0u8; 16 * 1024];
        while !self.verified_eof {
            let n = self
                .read(&mut drain)
                .map_err(|e| format!("GZIP stream verification failed: {e}"))?;
            if n == 0 {
                break;
            }
        }
        Ok(self.total_out)
    }
}

impl<R: std::io::Read> std::io::Read for GzipVerifiedReader<R> {
    fn read(&mut self, buf: &mut [u8]) -> std::io::Result<usize> {
        if self.verified_eof || buf.is_empty() {
            return Ok(0);
        }
        let n = self.decoder.read(buf)?;
        if n == 0 {
            let actual_crc = self.crc.state ^ 0xFFFF_FFFF;
            if actual_crc != self.expected_crc {
                return Err(std::io::Error::new(
                    std::io::ErrorKind::InvalidData,
                    format!(
                        "GZIP CRC-32 mismatch (expected 0x{:08x}, got 0x{actual_crc:08x}).",
                        self.expected_crc
                    ),
                ));
            }
            if (self.total_out as u32) != self.expected_isize {
                return Err(std::io::Error::new(
                    std::io::ErrorKind::InvalidData,
                    format!(
                        "GZIP uncompressed size mismatch (ISIZE expected {}, got {}).",
                        self.expected_isize, self.total_out as u32
                    ),
                ));
            }
            self.verified_eof = true;
            return Ok(0);
        }
        self.total_out += n as u64;
        if self.total_out > self.max_uncompressed {
            return Err(std::io::Error::new(
                std::io::ErrorKind::InvalidData,
                format!(
                    "GZIP uncompressed output exceeds {}-byte safety limit.",
                    self.max_uncompressed
                ),
            ));
        }
        self.crc.update(&buf[..n]);
        Ok(n)
    }
}

/// Stream-decompress a GZIP buffer into `sink`, enforcing `max_uncompressed` (up to >1.5 GiB)
/// and verifying CRC-32 + ISIZE without buffering the full uncompressed payload in memory.
#[allow(dead_code)]
pub(crate) fn decompress_gzip_stream_bounded<W: std::io::Write>(
    gz: &[u8],
    max_uncompressed: u64,
    mut sink: W,
) -> Result<u64, String> {
    use std::io::Read as _;
    let mut reader = GzipVerifiedReader::from_seekable(std::io::Cursor::new(gz), max_uncompressed)?;
    let mut buf = [0u8; 64 * 1024];
    loop {
        let n = reader
            .read(&mut buf)
            .map_err(|e| format!("GZIP DEFLATE decompression failed: {e}"))?;
        if n == 0 {
            break;
        }
        sink.write_all(&buf[..n])
            .map_err(|e| format!("Failed writing decompressed GZIP stream: {e}"))?;
    }
    reader.finish_and_verify()
}

pub(crate) fn extract_tar_gz_safely(archive_path: &Path, dest_dir: &Path) -> Result<(), String> {
    let file = std::fs::File::open(archive_path).map_err(|e| {
        format!(
            "Could not open .tar.gz archive '{}': {e}",
            archive_path.display()
        )
    })?;
    let buffered = std::io::BufReader::with_capacity(64 * 1024, file);
    let mut reader = GzipVerifiedReader::from_seekable(buffered, MAX_ARCHIVE_TOTAL_BYTES)?;
    extract_tar_reader_safely(&mut reader, dest_dir)?;
    reader.finish_and_verify()?;
    Ok(())
}

pub(crate) fn extract_tar_xz_safely(archive_path: &Path, dest_dir: &Path) -> Result<(), String> {
    use std::io::Read as _;
    use std::process::{Command, Stdio};

    let mut magic_file = std::fs::File::open(archive_path).map_err(|e| {
        format!(
            "Could not open .tar.xz archive '{}': {e}",
            archive_path.display()
        )
    })?;
    let mut magic = [0u8; 6];
    magic_file
        .read_exact(&mut magic)
        .map_err(|_| "Archive is not a valid XZ stream (truncated magic).".to_owned())?;
    if magic != [0xfd, b'7', b'z', b'X', b'Z', 0x00] {
        return Err(
            "Archive is not a valid XZ stream (missing fd 37 7a 58 5a 00 magic).".to_owned(),
        );
    }
    drop(magic_file);

    let stream_file = std::fs::File::open(archive_path).map_err(|e| {
        format!(
            "Could not open .tar.xz archive '{}': {e}",
            archive_path.display()
        )
    })?;
    let mut child = Command::new("xz")
        .args(["-dc", "--single-stream"])
        .stdin(Stdio::from(stream_file))
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .map_err(|e| format!("Could not invoke 'xz' to stream .tar.xz archive: {e}"))?;

    let mut stdout = child
        .stdout
        .take()
        .ok_or_else(|| "Missing stdout pipe from xz decoder.".to_owned())?;
    let stderr_handle = child.stderr.take().map(|mut err_pipe| {
        std::thread::spawn(move || {
            let mut msg = String::new();
            let _ = (&mut err_pipe).take(8192).read_to_string(&mut msg);
            msg
        })
    });

    let tar_res = extract_tar_reader_safely(&mut stdout, dest_dir);
    // Drain any remaining TAR zero trailer blocks so `xz` exits cleanly without SIGPIPE.
    if tar_res.is_ok() {
        let mut tail_cap = (&mut stdout).take(64 * 1024);
        let _ = std::io::copy(&mut tail_cap, &mut std::io::sink());
    } else {
        let _ = child.kill();
    }
    drop(stdout);

    let status = child
        .wait()
        .map_err(|e| format!("Failed waiting for xz decoder: {e}"))?;
    let stderr_msg = stderr_handle
        .and_then(|h| h.join().ok())
        .unwrap_or_default();
    tar_res?;
    if !status.success() {
        return Err(format!(
            "XZ stream verification failed: {}",
            stderr_msg.trim()
        ));
    }
    Ok(())
}

pub(super) fn read_exact_or_eof<R: std::io::Read>(
    reader: &mut R,
    buf: &mut [u8],
) -> Result<bool, String> {
    let mut pos = 0usize;
    while pos < buf.len() {
        let n = reader
            .read(&mut buf[pos..])
            .map_err(|e| format!("TAR stream read failed: {e}"))?;
        if n == 0 {
            if pos == 0 {
                return Ok(false);
            }
            return Err("Invalid TAR stream: truncated 512-byte block.".to_owned());
        }
        pos += n;
    }
    Ok(true)
}

pub(super) fn discard_exact<R: std::io::Read>(
    reader: &mut R,
    mut remaining: u64,
) -> Result<(), String> {
    let mut scratch = [0u8; 8192];
    while remaining > 0 {
        let want = (remaining as usize).min(scratch.len());
        let n = reader
            .read(&mut scratch[..want])
            .map_err(|e| format!("TAR stream read failed: {e}"))?;
        if n == 0 {
            return Err("Truncated TAR entry padding.".to_owned());
        }
        remaining -= n as u64;
    }
    Ok(())
}

pub(super) fn extract_tar_reader_safely<R: std::io::Read>(
    reader: &mut R,
    dest_dir: &Path,
) -> Result<(), String> {
    let mut entries_seen = 0usize;
    let mut pending_long_path: Option<String> = None;
    let mut cumulative_payload: u64 = 0;
    let mut block = [0u8; 512];

    while read_exact_or_eof(reader, &mut block)? {
        if block.iter().all(|&b| b == 0) {
            break;
        }
        entries_seen += 1;
        if entries_seen > MAX_ARCHIVE_ENTRIES {
            return Err("TAR archive exceeds maximum allowed entry count.".to_owned());
        }

        verify_tar_header_checksum(&block)?;
        #[cfg_attr(not(unix), allow(unused_variables))]
        let mode = parse_tar_octal(&block[100..108])? as u32;
        let size = parse_tar_octal(&block[124..136])?;
        let typeflag = block[156];

        if size > MAX_ARCHIVE_ENTRY_BYTES as u64 {
            return Err(format!(
                "TAR entry size ({size} bytes) exceeds {MAX_ARCHIVE_ENTRY_BYTES}-byte limit."
            ));
        }
        cumulative_payload = cumulative_payload
            .checked_add(size)
            .ok_or_else(|| "TAR cumulative payload overflow.".to_owned())?;
        if cumulative_payload > MAX_ARCHIVE_TOTAL_BYTES {
            return Err(format!(
                "TAR cumulative payload ({cumulative_payload} bytes) exceeds safety limit."
            ));
        }
        let pad_bytes = (512 - (size % 512)) % 512;

        match typeflag {
            b'L' => {
                if size > 16 * 1024 {
                    return Err("GNU LongLink path exceeds 16 KiB limit.".to_owned());
                }
                let mut payload = vec![0u8; size as usize];
                reader
                    .read_exact(&mut payload)
                    .map_err(|e| format!("Truncated GNU LongLink TAR payload: {e}"))?;
                discard_exact(reader, pad_bytes)?;
                let raw = std::str::from_utf8(&payload)
                    .map_err(|_| "GNU LongLink path is not valid UTF-8.".to_owned())?
                    .trim_end_matches('\0')
                    .to_owned();
                pending_long_path = Some(raw);
                continue;
            }
            b'x' => {
                if size > 64 * 1024 {
                    return Err("PAX extended header exceeds 64 KiB limit.".to_owned());
                }
                let mut payload = vec![0u8; size as usize];
                reader
                    .read_exact(&mut payload)
                    .map_err(|e| format!("Truncated PAX TAR header: {e}"))?;
                discard_exact(reader, pad_bytes)?;
                if let Some(pax_path) = parse_pax_path(&payload)? {
                    pending_long_path = Some(pax_path);
                }
                continue;
            }
            b'g' => {
                discard_exact(reader, size + pad_bytes)?;
                continue;
            }
            b'1' | b'2' | b'K' => {
                return Err(
                    "TAR archive contains a forbidden symlink or hardlink entry.".to_owned(),
                );
            }
            b'3' | b'4' | b'6' => {
                return Err("TAR archive contains a forbidden device or FIFO node.".to_owned());
            }
            b'0' | 0 | b'5' => {}
            other => {
                return Err(format!("Unsupported TAR entry typeflag 0x{other:02x}."));
            }
        }

        let raw_path = if let Some(override_path) = pending_long_path.take() {
            override_path
        } else {
            parse_ustar_path(&block)?
        };
        let trimmed_root = raw_path.trim_end_matches('/');
        if trimmed_root == "." || trimmed_root.is_empty() {
            discard_exact(reader, size + pad_bytes)?;
            continue;
        }
        let clean_raw = raw_path.strip_prefix("./").unwrap_or(&raw_path);
        let (rel_path, path_is_dir) = validate_archive_entry_rel_path(clean_raw)?;
        let is_dir = typeflag == b'5' || path_is_dir;
        let out_path = dest_dir.join(&rel_path);

        if is_dir {
            discard_exact(reader, size + pad_bytes)?;
            ensure_real_directory_chain(dest_dir, &rel_path)?;
        } else {
            if let Some(rel_parent) = rel_path.parent() {
                ensure_real_directory_chain(dest_dir, rel_parent)?;
            } else {
                ensure_real_directory_chain(dest_dir, Path::new(""))?;
            }
            if std::fs::symlink_metadata(&out_path).is_ok_and(|meta| meta.file_type().is_symlink())
            {
                return Err(format!(
                    "Refusing to overwrite symlink destination '{}'.",
                    out_path.display()
                ));
            }
            let mut out_file = std::fs::File::create(&out_path)
                .map_err(|e| format!("Could not create TAR file '{}': {e}", out_path.display()))?;
            let mut rem = size;
            let mut chunk = [0u8; 64 * 1024];
            while rem > 0 {
                let want = (rem as usize).min(chunk.len());
                let n = reader
                    .read(&mut chunk[..want])
                    .map_err(|e| format!("Truncated TAR entry payload: {e}"))?;
                if n == 0 {
                    return Err("Truncated TAR entry payload.".to_owned());
                }
                use std::io::Write as _;
                out_file.write_all(&chunk[..n]).map_err(|e| {
                    format!("Could not write TAR file '{}': {e}", out_path.display())
                })?;
                rem -= n as u64;
            }
            discard_exact(reader, pad_bytes)?;
            #[cfg(unix)]
            {
                use std::os::unix::fs::PermissionsExt;
                let file_mode = if (mode & 0o111) != 0 { 0o755 } else { 0o644 };
                let _ =
                    std::fs::set_permissions(&out_path, std::fs::Permissions::from_mode(file_mode));
            }
        }
    }
    Ok(())
}

pub(super) fn verify_tar_header_checksum(block: &[u8]) -> Result<(), String> {
    let expected = parse_tar_octal(&block[148..156])? as u32;
    let mut unsigned_sum: u32 = 0;
    for (idx, &b) in block.iter().enumerate() {
        unsigned_sum += if (148..156).contains(&idx) {
            32
        } else {
            u32::from(b)
        };
    }
    if unsigned_sum != expected {
        return Err(format!(
            "Corrupt TAR header checksum (expected {expected}, got {unsigned_sum})."
        ));
    }
    Ok(())
}

pub(super) fn parse_tar_octal(field: &[u8]) -> Result<u64, String> {
    let trimmed_nul = match field.iter().position(|&b| b == 0) {
        Some(pos) => &field[..pos],
        None => field,
    };
    let s = std::str::from_utf8(trimmed_nul)
        .map_err(|_| "Invalid non-ASCII TAR numeric field.".to_owned())?
        .trim();
    if s.is_empty() {
        return Ok(0);
    }
    u64::from_str_radix(s, 8).map_err(|_| format!("Invalid octal TAR field '{s}'."))
}

pub(super) fn parse_ustar_path(block: &[u8]) -> Result<String, String> {
    let name_end = block[0..100].iter().position(|&b| b == 0).unwrap_or(100);
    let name = std::str::from_utf8(&block[0..name_end])
        .map_err(|_| "TAR entry name is not valid UTF-8.".to_owned())?;
    let is_ustar = &block[257..262] == b"ustar";
    if is_ustar {
        let prefix_end = block[345..500].iter().position(|&b| b == 0).unwrap_or(155);
        if prefix_end > 0 {
            let prefix = std::str::from_utf8(&block[345..345 + prefix_end])
                .map_err(|_| "TAR USTAR prefix is not valid UTF-8.".to_owned())?;
            return Ok(format!("{prefix}/{name}"));
        }
    }
    Ok(name.to_owned())
}

pub(super) fn parse_pax_path(payload: &[u8]) -> Result<Option<String>, String> {
    let text = std::str::from_utf8(payload)
        .map_err(|_| "PAX extended header is not valid UTF-8.".to_owned())?;
    let mut rest = text;
    while !rest.is_empty() {
        let Some((len_str, _)) = rest.split_once(' ') else {
            break;
        };
        let rec_len: usize = len_str
            .parse()
            .map_err(|_| "Malformed PAX record length.".to_owned())?;
        if rec_len <= len_str.len() + 1 || rec_len > rest.len() {
            return Err("Out-of-bounds PAX extended header record.".to_owned());
        }
        let body = &rest[len_str.len() + 1..rec_len];
        let body = body.strip_suffix('\n').unwrap_or(body);
        if let Some(val) = body.strip_prefix("path=") {
            return Ok(Some(val.to_owned()));
        }
        rest = &rest[rec_len..];
    }
    Ok(None)
}
