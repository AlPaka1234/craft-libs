//! Header-only JPEG XL probing: codestream dimensions and orientation from bare codestreams or
//! ISOBMFF containers (`jxlc` / `jxlp`) without decoding frame pixels.

const CONTAINER_SIGNATURE: &[u8] = b"\0\0\0\x0cJXL \r\n\x87\n";
const MAX_BOXES: usize = 4096;
/// `SizeHeader` + `ImageMetadata` up through `orientation` takes at most 12 bytes (89 bits).
const HEADER_PREFIX_BYTES: usize = 32;

/// Oriented pixel dimensions and codestream orientation (1–8) parsed from a JPEG XL header.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Header {
    /// Width in pixels after applying `orientation`.
    pub width: u32,
    /// Height in pixels after applying `orientation`.
    pub height: u32,
    /// Codestream orientation (1–8; 5–8 transpose the coded dimensions).
    pub orientation: u16,
}

/// Parse dimensions and codestream orientation from a bare JPEG XL codestream or ISOBMFF
/// container (`jxlc` / `jxlp`) without decoding frame pixels.
pub fn header(bytes: &[u8]) -> Option<Header> {
    if bytes.starts_with(&[0xFF, 0x0A]) {
        return parse_codestream_header(bytes);
    }
    if !bytes.starts_with(CONTAINER_SIGNATURE) {
        return None;
    }
    let mut partial = Vec::new();
    let mut expected_jxlp: u32 = 0;
    let mut saw_jxlp = false;
    for (kind, body) in ContainerBoxes::new(bytes) {
        if kind == b"jxlc" {
            if saw_jxlp {
                return None;
            }
            return parse_codestream_header(body);
        }
        if kind == b"jxlp" {
            let index_bytes = body.get(..4)?;
            let raw_index = u32::from_be_bytes([index_bytes[0], index_bytes[1], index_bytes[2], index_bytes[3]]);
            let is_last = (raw_index & 0x8000_0000) != 0;
            let seq = raw_index & 0x7FFF_FFFF;
            if seq != expected_jxlp {
                return None;
            }
            expected_jxlp = expected_jxlp.checked_add(1)?;
            saw_jxlp = true;
            let chunk = body.get(4..)?;
            let need = HEADER_PREFIX_BYTES.saturating_sub(partial.len());
            partial.extend_from_slice(chunk.get(..need).unwrap_or(chunk));
            if partial.len() >= HEADER_PREFIX_BYTES || is_last {
                return parse_codestream_header(&partial);
            }
        }
    }
    if partial.is_empty() { None } else { parse_codestream_header(&partial) }
}

/// Bounded O(1)-memory iterator over top-level ISOBMFF boxes after the 12-byte JPEG XL signature.
struct ContainerBoxes<'a> {
    bytes: &'a [u8],
    pos: usize,
    seen: usize,
}

impl<'a> ContainerBoxes<'a> {
    fn new(bytes: &'a [u8]) -> Self {
        Self { bytes, pos: CONTAINER_SIGNATURE.len(), seen: 0 }
    }
}

impl<'a> Iterator for ContainerBoxes<'a> {
    type Item = (&'a [u8], &'a [u8]);

    fn next(&mut self) -> Option<Self::Item> {
        if self.seen >= MAX_BOXES || self.pos >= self.bytes.len() {
            return None;
        }
        let head = self.bytes.get(self.pos..self.pos.checked_add(8)?)?;
        let size32 = u32::from_be_bytes([head[0], head[1], head[2], head[3]]);
        let kind = &head[4..8];
        let (header_len, end) = match size32 {
            0 => (8usize, self.bytes.len()),
            1 => {
                let ext = self.bytes.get(self.pos.checked_add(8)?..self.pos.checked_add(16)?)?;
                let size64 = u64::from_be_bytes([ext[0], ext[1], ext[2], ext[3], ext[4], ext[5], ext[6], ext[7]]);
                let size = usize::try_from(size64).ok().filter(|&s| s >= 16)?;
                let end = self.pos.checked_add(size).filter(|&e| e <= self.bytes.len())?;
                (16usize, end)
            }
            2..=7 => return None,
            n => {
                let end = self.pos.checked_add(n as usize).filter(|&e| e <= self.bytes.len())?;
                (8usize, end)
            }
        };
        if end <= self.pos {
            return None;
        }
        let body = self.bytes.get(self.pos.checked_add(header_len)?..end)?;
        self.pos = end;
        self.seen += 1;
        Some((kind, body))
    }
}

/// Parse ISO/IEC 18181-1 `SizeHeader` and `ImageMetadata.orientation` (LSB-first bitstream).
fn parse_codestream_header(bytes: &[u8]) -> Option<Header> {
    if !bytes.starts_with(&[0xFF, 0x0A]) {
        return None;
    }
    let mut r = BitReader::new(bytes.get(2..)?);
    let div8 = r.bit()?;
    let raw_h = if div8 { r.bits(5)?.checked_add(1)?.checked_mul(8)? } else { read_dim(&mut r)? };
    let ratio = r.bits(3)?;
    let raw_w =
        if ratio == 0 { if div8 { r.bits(5)?.checked_add(1)?.checked_mul(8)? } else { read_dim(&mut r)? } } else { ratio_width(ratio, raw_h)? };
    if raw_w == 0 || raw_h == 0 {
        return None;
    }
    let all_default = r.bit()?;
    let orientation = if all_default {
        1u16
    } else if r.bit()? {
        u16::try_from(r.bits(3)?.checked_add(1)?).ok()?
    } else {
        1u16
    };
    let (width, height) = if (5..=8).contains(&orientation) { (raw_h, raw_w) } else { (raw_w, raw_h) };
    Some(Header { width, height, orientation })
}

fn read_dim(r: &mut BitReader<'_>) -> Option<u32> {
    let bits = match r.bits(2)? {
        0 => 9,
        1 => 13,
        2 => 18,
        _ => 30,
    };
    r.bits(bits)?.checked_add(1)
}

fn ratio_width(ratio: u32, height: u32) -> Option<u32> {
    let h = u64::from(height);
    let w = match ratio {
        1 => h,
        2 => h.checked_mul(12)? / 10,
        3 => h.checked_mul(4)? / 3,
        4 => h.checked_mul(3)? / 2,
        5 => h.checked_mul(16)? / 9,
        6 => h.checked_mul(5)? / 4,
        7 => h.checked_mul(2)?,
        _ => return None,
    };
    u32::try_from(w).ok().filter(|&v| v > 0)
}

/// LSB-first bitstream reader over a slice (up to 32 bits per read).
struct BitReader<'a> {
    bytes: &'a [u8],
    bit_pos: usize,
}

impl<'a> BitReader<'a> {
    fn new(bytes: &'a [u8]) -> Self {
        Self { bytes, bit_pos: 0 }
    }

    fn bit(&mut self) -> Option<bool> {
        Some(self.bits(1)? != 0)
    }

    fn bits(&mut self, count: usize) -> Option<u32> {
        if count > 32 {
            return None;
        }
        let mut out = 0u32;
        for i in 0..count {
            let byte = *self.bytes.get(self.bit_pos / 8)?;
            let bit = u32::from((byte >> (self.bit_pos % 8)) & 1);
            out |= bit << i;
            self.bit_pos = self.bit_pos.checked_add(1)?;
        }
        Some(out)
    }
}

#[cfg(test)]
#[allow(clippy::unwrap_used)]
mod tests {
    use super::*;
    use proptest::prelude::*;

    fn push_bits(bits: &mut Vec<u8>, mut v: u32, n: usize) {
        for _ in 0..n {
            bits.push((v & 1) as u8);
            v >>= 1;
        }
    }

    fn pack_codestream(bits: &[u8]) -> Vec<u8> {
        let mut out = vec![0xFF, 0x0A];
        for chunk in bits.chunks(8) {
            let mut byte = 0u8;
            for (i, &b) in chunk.iter().enumerate() {
                byte |= b << i;
            }
            out.push(byte);
        }
        out
    }

    fn push_dim(bits: &mut Vec<u8>, dim: u32) {
        let v = dim - 1;
        if v < (1 << 9) {
            push_bits(bits, 0, 2);
            push_bits(bits, v, 9);
        } else if v < (1 << 13) {
            push_bits(bits, 1, 2);
            push_bits(bits, v, 13);
        } else if v < (1 << 18) {
            push_bits(bits, 2, 2);
            push_bits(bits, v, 18);
        } else {
            push_bits(bits, 3, 2);
            push_bits(bits, v, 30);
        }
    }

    fn codestream(w: u32, h: u32, orientation: u16) -> Vec<u8> {
        let mut bits = Vec::new();
        push_bits(&mut bits, 0, 1); // div8 = false
        push_dim(&mut bits, h);
        push_bits(&mut bits, 0, 3); // ratio = 0
        push_dim(&mut bits, w);
        if orientation == 1 {
            push_bits(&mut bits, 1, 1); // all_default = true
        } else {
            push_bits(&mut bits, 0, 1); // all_default = false
            push_bits(&mut bits, 1, 1); // extra_fields = true
            push_bits(&mut bits, u32::from(orientation - 1), 3);
        }
        pack_codestream(&bits)
    }

    fn bx(kind: &[u8; 4], payload: &[u8]) -> Vec<u8> {
        let mut out = u32::try_from(8 + payload.len()).unwrap().to_be_bytes().to_vec();
        out.extend_from_slice(kind);
        out.extend_from_slice(payload);
        out
    }

    fn container(boxes: &[Vec<u8>]) -> Vec<u8> {
        let mut out = CONTAINER_SIGNATURE.to_vec();
        for b in boxes {
            out.extend_from_slice(b);
        }
        out
    }

    #[test]
    fn div8_and_preset_ratios() {
        // div8 = true, explicit width: 256×160
        let mut bits = Vec::new();
        push_bits(&mut bits, 1, 1);
        push_bits(&mut bits, 160 / 8 - 1, 5);
        push_bits(&mut bits, 0, 3);
        push_bits(&mut bits, 256 / 8 - 1, 5);
        push_bits(&mut bits, 1, 1);
        assert_eq!(header(&pack_codestream(&bits)), Some(Header { width: 256, height: 160, orientation: 1 }));

        // div8 = true with every preset ratio 1..=7
        for (ratio, want_w) in [(1, 120), (2, 144), (3, 160), (4, 180), (5, 213), (6, 150), (7, 240)] {
            let mut bits = Vec::new();
            push_bits(&mut bits, 1, 1);
            push_bits(&mut bits, 120 / 8 - 1, 5);
            push_bits(&mut bits, ratio, 3);
            push_bits(&mut bits, 1, 1);
            assert_eq!(header(&pack_codestream(&bits)), Some(Header { width: want_w, height: 120, orientation: 1 }), "ratio {ratio}");
        }
    }

    #[test]
    fn dimension_selectors_and_orientations() {
        // 9-bit (144×72), 13-bit (1000×800), 18-bit (20000×12000), 30-bit (300000×270000)
        for (w, h) in [(144, 72), (1000, 800), (20_000, 12_000), (300_000, 270_000)] {
            assert_eq!(header(&codestream(w, h, 1)), Some(Header { width: w, height: h, orientation: 1 }));
        }

        // extra_fields = false implies orientation 1
        let mut bits = Vec::new();
        push_bits(&mut bits, 0, 1);
        push_dim(&mut bits, 40);
        push_bits(&mut bits, 0, 3);
        push_dim(&mut bits, 80);
        push_bits(&mut bits, 0, 1); // all_default = false
        push_bits(&mut bits, 0, 1); // extra_fields = false
        assert_eq!(header(&pack_codestream(&bits)), Some(Header { width: 80, height: 40, orientation: 1 }));

        // Orientations 1..=4 preserve (w, h); 5..=8 transpose to (h, w).
        for o in 1..=8 {
            let want = if (5..=8).contains(&o) { (72, 144) } else { (144, 72) };
            assert_eq!(header(&codestream(144, 72, o)), Some(Header { width: want.0, height: want.1, orientation: o }), "o={o}");
        }
    }

    #[test]
    fn container_boxes_jxlc_jxlp_extended_and_bounds() {
        let cs = codestream(20_000, 12_000, 6);
        let want = Some(Header { width: 12_000, height: 20_000, orientation: 6 });
        assert_eq!(header(&container(&[bx(b"ftyp", b"jxl \0\0\0\0jxl "), bx(b"jxlc", &cs)])), want);

        // Multi-box jxlp split mid-header with last-bit on final part.
        let p0 = [0u32.to_be_bytes().as_slice(), &cs[..4]].concat();
        let p1 = [(1u32 | 0x8000_0000).to_be_bytes().as_slice(), &cs[4..]].concat();
        assert_eq!(header(&container(&[bx(b"ftyp", b"jxl \0\0\0\0jxl "), bx(b"jxlp", &p0), bx(b"jxlp", &p1)])), want);

        // 64-bit extended box size (size32 == 1).
        let mut ext = 1u32.to_be_bytes().to_vec();
        ext.extend_from_slice(b"jxlc");
        ext.extend_from_slice(&(16u64 + cs.len() as u64).to_be_bytes());
        ext.extend_from_slice(&cs);
        assert_eq!(header(&container(&[ext])), want);

        // size32 == 0 runs to EOF.
        let mut eof = 0u32.to_be_bytes().to_vec();
        eof.extend_from_slice(b"jxlc");
        eof.extend_from_slice(&cs);
        assert_eq!(header(&container(&[eof])), want);

        // Out-of-order jxlp index rejected.
        let bad_seq = [(2u32 | 0x8000_0000).to_be_bytes().as_slice(), &cs[4..]].concat();
        assert_eq!(header(&container(&[bx(b"jxlp", &p0), bx(b"jxlp", &bad_seq)])), None);

        // Mixing jxlp followed by jxlc rejected.
        assert_eq!(header(&container(&[bx(b"jxlp", &p0), bx(b"jxlc", &cs)])), None);

        // Invalid box sizes 2..=7 and truncated box rejected.
        for bad_size in 2u32..=7 {
            let mut b = bad_size.to_be_bytes().to_vec();
            b.extend_from_slice(b"free");
            assert_eq!(header(&container(&[b, bx(b"jxlc", &cs)])), None);
        }
        let mut trunc = bx(b"jxlc", &cs);
        trunc.pop();
        assert_eq!(header(&container(&[trunc])), None);

        // MAX_BOXES boundary: codestream as box #MAX_BOXES succeeds; one later fails.
        let mut at_limit = vec![bx(b"free", b""); MAX_BOXES - 1];
        at_limit.push(bx(b"jxlc", &cs));
        assert_eq!(header(&container(&at_limit)), want);

        let mut past_limit = vec![bx(b"free", b""); MAX_BOXES];
        past_limit.push(bx(b"jxlc", &cs));
        assert_eq!(header(&container(&past_limit)), None);
    }

    proptest! {
        #![proptest_config(ProptestConfig::with_cases(96))]

        #[test]
        fn bare_codestream_never_panics(tail in proptest::collection::vec(any::<u8>(), 0..256)) {
            let mut bytes = Vec::with_capacity(tail.len() + 2);
            bytes.extend_from_slice(&[0xFF, 0x0A]);
            bytes.extend_from_slice(&tail);
            let _ = header(&bytes);
        }

        #[test]
        fn container_boxes_never_panics(
            boxes in proptest::collection::vec(
                (prop::sample::select(vec![*b"ftyp", *b"jxlc", *b"jxlp", *b"Exif", *b"xml ", *b"brob", *b"free"]),
                 proptest::collection::vec(any::<u8>(), 0..96)),
                0..8
            )
        ) {
            let mut bytes = CONTAINER_SIGNATURE.to_vec();
            for (kind, payload) in &boxes {
                let size = u32::try_from(8 + payload.len()).unwrap_or(u32::MAX);
                bytes.extend_from_slice(&size.to_be_bytes());
                bytes.extend_from_slice(kind);
                bytes.extend_from_slice(payload);
            }
            let _ = header(&bytes);
        }

        #[test]
        fn mutated_or_truncated_header_never_panics(
            mutations in proptest::collection::vec((0usize..64, any::<u8>()), 1..8),
            truncate_at in proptest::option::of(0usize..64),
        ) {
            let mut bytes = container(&[bx(b"ftyp", b"jxl \0\0\0\0jxl "), bx(b"jxlc", &codestream(320, 240, 6))]);
            for (idx, val) in mutations {
                let pos = idx % bytes.len();
                bytes[pos] ^= val;
            }
            if let Some(len) = truncate_at {
                bytes.truncate(len.min(bytes.len()));
            }
            let _ = header(&bytes);
        }
    }
}
