use crate::core::error::{CraftoriaError, Result};
use crate::core::ids::new_id;

const B64_ALPHABET: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";

/// Encode raw bytes using RFC 4648 standard base64 (`J1`–`J6`).
pub fn encode_base64(input: &[u8]) -> String {
    let mut out = String::with_capacity(input.len().div_ceil(3) * 4);
    for chunk in input.chunks(3) {
        let b0 = chunk[0] as u32;
        let b1 = if chunk.len() > 1 { chunk[1] as u32 } else { 0 };
        let b2 = if chunk.len() > 2 { chunk[2] as u32 } else { 0 };
        let n = (b0 << 16) | (b1 << 8) | b2;
        out.push(B64_ALPHABET[((n >> 18) & 0x3f) as usize] as char);
        out.push(B64_ALPHABET[((n >> 12) & 0x3f) as usize] as char);
        out.push(if chunk.len() > 1 {
            B64_ALPHABET[((n >> 6) & 0x3f) as usize] as char
        } else {
            '='
        });
        out.push(if chunk.len() > 2 {
            B64_ALPHABET[(n & 0x3f) as usize] as char
        } else {
            '='
        });
    }
    out
}

/// Decode standard or URL-safe base64 (ignoring ASCII whitespace) with strict char validation (`J1`, `J4`, `J7`).
pub fn decode_base64(input: &str) -> Result<Vec<u8>> {
    let mut out = Vec::with_capacity((input.len() * 3) / 4);
    let mut buf = [0u8; 4];
    let mut buf_len = 0usize;
    let mut pad_count = 0usize;

    for b in input.bytes() {
        if b.is_ascii_whitespace() {
            continue;
        }
        if b == b'=' {
            buf[buf_len] = 0;
            buf_len += 1;
            pad_count += 1;
        } else {
            if pad_count > 0 {
                return Err(CraftoriaError::bad_request(
                    "INVALID_BASE64",
                    "unexpected data after base64 padding",
                ));
            }
            let val = match b {
                b'A'..=b'Z' => b - b'A',
                b'a'..=b'z' => b - b'a' + 26,
                b'0'..=b'9' => b - b'0' + 52,
                b'+' | b'-' => 62,
                b'/' | b'_' => 63,
                _ => {
                    return Err(CraftoriaError::bad_request(
                        "INVALID_BASE64",
                        "invalid character in base64 payload",
                    ));
                }
            };
            buf[buf_len] = val;
            buf_len += 1;
        }

        if buf_len == 4 {
            out.push((buf[0] << 2) | (buf[1] >> 4));
            if pad_count < 2 {
                out.push((buf[1] << 4) | (buf[2] >> 2));
            }
            if pad_count == 0 {
                out.push((buf[2] << 6) | buf[3]);
            }
            buf_len = 0;
            pad_count = 0;
        }
    }

    if buf_len != 0 {
        return Err(CraftoriaError::bad_request(
            "INVALID_BASE64",
            "truncated base64 payload",
        ));
    }

    Ok(out)
}

/// Build an RFC-7578 `multipart/form-data` payload safely (sanitizing header tokens) for OpenAI STT upload (`J5`).
pub fn build_multipart_body(
    fields: &[(&str, &str)],
    file_part: (&str, &str, &str, &[u8]),
) -> (String, Vec<u8>) {
    let boundary = format!("CraftoriaBoundary{}", new_id().replace('-', ""));
    let mut body = Vec::with_capacity(file_part.3.len() + 512);

    for (k, v) in fields {
        let safe_name = sanitize_header_token(k);
        body.extend_from_slice(format!("--{boundary}\r\n").as_bytes());
        body.extend_from_slice(
            format!("Content-Disposition: form-data; name=\"{safe_name}\"\r\n\r\n").as_bytes(),
        );
        body.extend_from_slice(v.as_bytes());
        body.extend_from_slice(b"\r\n");
    }

    let (field_name, filename, content_type, file_bytes) = file_part;
    let safe_field = sanitize_header_token(field_name);
    let safe_filename = sanitize_header_token(filename);
    let safe_ct = sanitize_header_token(content_type);

    body.extend_from_slice(format!("--{boundary}\r\n").as_bytes());
    body.extend_from_slice(
        format!(
            "Content-Disposition: form-data; name=\"{safe_field}\"; filename=\"{safe_filename}\"\r\n"
        )
        .as_bytes(),
    );
    body.extend_from_slice(format!("Content-Type: {safe_ct}\r\n\r\n").as_bytes());
    body.extend_from_slice(file_bytes);
    body.extend_from_slice(format!("\r\n--{boundary}--\r\n").as_bytes());

    (format!("multipart/form-data; boundary={boundary}"), body)
}

fn sanitize_header_token(raw: &str) -> String {
    raw.chars()
        .filter(|c| !c.is_control() && *c != '"' && *c != '\\')
        .collect()
}

/// Inflate a zlib-wrapped (RFC 1950) or raw RFC 1951 DEFLATE stream with strict output caps (`J7`).
pub fn inflate_bounded(data: &[u8], max_out: usize, zlib_wrapped: bool) -> Result<Vec<u8>> {
    let stream = if zlib_wrapped {
        if data.len() < 6 {
            return Err(CraftoriaError::bad_request(
                "CORRUPT_ARCHIVE",
                "truncated zlib stream",
            ));
        }
        let cmf = data[0];
        let flg = data[1];
        if (cmf & 0x0f) != 8 || (((cmf as u16) * 256 + (flg as u16)) % 31) != 0 {
            return Err(CraftoriaError::bad_request(
                "CORRUPT_ARCHIVE",
                "invalid zlib compression header",
            ));
        }
        let fdict = (flg & 0x20) != 0;
        let offset = if fdict { 6 } else { 2 };
        if data.len() <= offset {
            return Err(CraftoriaError::bad_request(
                "CORRUPT_ARCHIVE",
                "truncated zlib payload",
            ));
        }
        &data[offset..]
    } else {
        data
    };

    let mut reader = BitReader::new(stream);
    let mut out = Vec::new();

    loop {
        let bfinal = reader.read_bits(1)?;
        let btype = reader.read_bits(2)?;
        match btype {
            0 => {
                reader.align_byte();
                let len = reader.read_u16_le()? as usize;
                let nlen = reader.read_u16_le()? as usize;
                if (len ^ 0xffff) != nlen {
                    return Err(CraftoriaError::bad_request(
                        "CORRUPT_ARCHIVE",
                        "corrupt stored deflate block length",
                    ));
                }
                if out.len().saturating_add(len) > max_out {
                    return Err(CraftoriaError::PayloadTooLarge(format!(
                        "decompressed content exceeds limit ({max_out} bytes)"
                    )));
                }
                let raw = reader.read_bytes(len)?;
                out.extend_from_slice(raw);
            }
            1 => {
                let (lit_tree, dist_tree) = fixed_trees()?;
                decode_huffman_block(&mut reader, &lit_tree, &dist_tree, max_out, &mut out)?;
            }
            2 => {
                let (lit_tree, dist_tree) = read_dynamic_trees(&mut reader)?;
                decode_huffman_block(&mut reader, &lit_tree, &dist_tree, max_out, &mut out)?;
            }
            _ => {
                return Err(CraftoriaError::bad_request(
                    "CORRUPT_ARCHIVE",
                    "invalid deflate block type 3",
                ));
            }
        }
        if bfinal == 1 {
            break;
        }
    }

    Ok(out)
}

struct BitReader<'a> {
    data: &'a [u8],
    byte_pos: usize,
    bit_buf: u64,
    bit_count: u8,
}

impl<'a> BitReader<'a> {
    fn new(data: &'a [u8]) -> Self {
        Self {
            data,
            byte_pos: 0,
            bit_buf: 0,
            bit_count: 0,
        }
    }

    fn ensure(&mut self, n: u8) -> Result<()> {
        while self.bit_count < n {
            if self.byte_pos >= self.data.len() {
                return Err(CraftoriaError::bad_request(
                    "CORRUPT_ARCHIVE",
                    "unexpected end of compressed stream",
                ));
            }
            self.bit_buf |= (self.data[self.byte_pos] as u64) << self.bit_count;
            self.byte_pos += 1;
            self.bit_count += 8;
        }
        Ok(())
    }

    fn read_bits(&mut self, n: u8) -> Result<u32> {
        if n == 0 {
            return Ok(0);
        }
        self.ensure(n)?;
        let val = (self.bit_buf & ((1u64 << n) - 1)) as u32;
        self.bit_buf >>= n;
        self.bit_count -= n;
        Ok(val)
    }

    fn align_byte(&mut self) {
        let discard = self.bit_count % 8;
        if discard > 0 {
            self.bit_buf >>= discard;
            self.bit_count -= discard;
        }
    }

    fn read_u16_le(&mut self) -> Result<u16> {
        self.align_byte();
        let bytes = self.read_bytes(2)?;
        Ok(u16::from_le_bytes([bytes[0], bytes[1]]))
    }

    fn read_bytes(&mut self, count: usize) -> Result<&'a [u8]> {
        let buffered_bytes = (self.bit_count / 8) as usize;
        if buffered_bytes > 0 {
            self.byte_pos -= buffered_bytes;
            self.bit_buf = 0;
            self.bit_count = 0;
        }
        let end = self.byte_pos.checked_add(count).ok_or_else(|| {
            CraftoriaError::bad_request("CORRUPT_ARCHIVE", "deflate length overflow")
        })?;
        if end > self.data.len() {
            return Err(CraftoriaError::bad_request(
                "CORRUPT_ARCHIVE",
                "truncated uncompressed block in deflate stream",
            ));
        }
        let slice = &self.data[self.byte_pos..end];
        self.byte_pos = end;
        Ok(slice)
    }
}

struct HuffmanTree {
    counts: [u16; 16],
    symbols: Vec<u16>,
}

impl HuffmanTree {
    fn from_lengths(lengths: &[u8]) -> Result<Self> {
        let mut counts = [0u16; 16];
        for &len in lengths {
            if len as usize > 15 {
                return Err(CraftoriaError::bad_request(
                    "CORRUPT_ARCHIVE",
                    "huffman code length overflow",
                ));
            }
            if len > 0 {
                counts[len as usize] += 1;
            }
        }

        let mut offsets = [0u16; 16];
        let mut total = 0u16;
        for bits in 1..=15 {
            offsets[bits] = total;
            total += counts[bits];
        }

        let mut symbols = vec![0u16; total as usize];
        for (sym, &len) in lengths.iter().enumerate() {
            if len > 0 {
                let idx = offsets[len as usize] as usize;
                offsets[len as usize] += 1;
                symbols[idx] = sym as u16;
            }
        }

        Ok(Self { counts, symbols })
    }

    fn decode(&self, reader: &mut BitReader<'_>) -> Result<u16> {
        let mut code: i32 = 0;
        let mut first: i32 = 0;
        let mut index: i32 = 0;
        for len in 1..=15 {
            code |= reader.read_bits(1)? as i32;
            let count = self.counts[len] as i32;
            if code - count < first {
                return self
                    .symbols
                    .get((index + (code - first)) as usize)
                    .copied()
                    .ok_or_else(|| {
                        CraftoriaError::bad_request("CORRUPT_ARCHIVE", "invalid huffman symbol")
                    });
            }
            index += count;
            first += count;
            first <<= 1;
            code <<= 1;
        }
        Err(CraftoriaError::bad_request(
            "CORRUPT_ARCHIVE",
            "invalid huffman code sequence",
        ))
    }
}

fn fixed_trees() -> Result<(HuffmanTree, HuffmanTree)> {
    let mut lit_lens = vec![0u8; 288];
    for len in &mut lit_lens[0..=143] {
        *len = 8;
    }
    for len in &mut lit_lens[144..=255] {
        *len = 9;
    }
    for len in &mut lit_lens[256..=279] {
        *len = 7;
    }
    for len in &mut lit_lens[280..=287] {
        *len = 8;
    }
    let dist_lens = vec![5u8; 32];
    Ok((
        HuffmanTree::from_lengths(&lit_lens)?,
        HuffmanTree::from_lengths(&dist_lens)?,
    ))
}

fn read_dynamic_trees(reader: &mut BitReader<'_>) -> Result<(HuffmanTree, HuffmanTree)> {
    const CL_ORDER: [usize; 19] = [
        16, 17, 18, 0, 8, 7, 9, 6, 10, 5, 11, 4, 12, 3, 13, 2, 14, 1, 15,
    ];
    let hlit = reader.read_bits(5)? as usize + 257;
    let hdist = reader.read_bits(5)? as usize + 1;
    let hclen = reader.read_bits(4)? as usize + 4;
    if hlit > 286 || hdist > 30 {
        return Err(CraftoriaError::bad_request(
            "CORRUPT_ARCHIVE",
            "invalid dynamic huffman header",
        ));
    }

    let mut cl_lens = [0u8; 19];
    for i in 0..hclen {
        cl_lens[CL_ORDER[i]] = reader.read_bits(3)? as u8;
    }
    let cl_tree = HuffmanTree::from_lengths(&cl_lens)?;

    let total = hlit + hdist;
    let mut lengths = Vec::with_capacity(total);
    while lengths.len() < total {
        let sym = cl_tree.decode(reader)?;
        match sym {
            0..=15 => lengths.push(sym as u8),
            16 => {
                let prev = *lengths.last().ok_or_else(|| {
                    CraftoriaError::bad_request("CORRUPT_ARCHIVE", "invalid repeat code")
                })?;
                let repeat = reader.read_bits(2)? as usize + 3;
                if lengths.len() + repeat > total {
                    return Err(CraftoriaError::bad_request(
                        "CORRUPT_ARCHIVE",
                        "huffman length table overrun",
                    ));
                }
                lengths.resize(lengths.len() + repeat, prev);
            }
            17 => {
                let repeat = reader.read_bits(3)? as usize + 3;
                if lengths.len() + repeat > total {
                    return Err(CraftoriaError::bad_request(
                        "CORRUPT_ARCHIVE",
                        "huffman length table overrun",
                    ));
                }
                lengths.resize(lengths.len() + repeat, 0);
            }
            18 => {
                let repeat = reader.read_bits(7)? as usize + 11;
                if lengths.len() + repeat > total {
                    return Err(CraftoriaError::bad_request(
                        "CORRUPT_ARCHIVE",
                        "huffman length table overrun",
                    ));
                }
                lengths.resize(lengths.len() + repeat, 0);
            }
            _ => unreachable!(),
        }
    }

    Ok((
        HuffmanTree::from_lengths(&lengths[..hlit])?,
        HuffmanTree::from_lengths(&lengths[hlit..])?,
    ))
}

fn decode_huffman_block(
    reader: &mut BitReader<'_>,
    lit_tree: &HuffmanTree,
    dist_tree: &HuffmanTree,
    max_out: usize,
    out: &mut Vec<u8>,
) -> Result<()> {
    const LEN_BASE: [u16; 29] = [
        3, 4, 5, 6, 7, 8, 9, 10, 11, 13, 15, 17, 19, 23, 27, 31, 35, 43, 51, 59, 67, 83, 99, 115,
        131, 163, 195, 227, 258,
    ];
    const LEN_EXTRA: [u8; 29] = [
        0, 0, 0, 0, 0, 0, 0, 0, 1, 1, 1, 1, 2, 2, 2, 2, 3, 3, 3, 3, 4, 4, 4, 4, 5, 5, 5, 5, 0,
    ];
    const DIST_BASE: [u16; 30] = [
        1, 2, 3, 4, 5, 7, 9, 13, 17, 25, 33, 49, 65, 97, 129, 193, 257, 385, 513, 769, 1025, 1537,
        2049, 3073, 4097, 6145, 8193, 12289, 16385, 24577,
    ];
    const DIST_EXTRA: [u8; 30] = [
        0, 0, 0, 0, 1, 1, 2, 2, 3, 3, 4, 4, 5, 5, 6, 6, 7, 7, 8, 8, 9, 9, 10, 10, 11, 11, 12, 12,
        13, 13,
    ];

    loop {
        let sym = lit_tree.decode(reader)?;
        if sym < 256 {
            if out.len() >= max_out {
                return Err(CraftoriaError::PayloadTooLarge(format!(
                    "decompressed content exceeds limit ({max_out} bytes)"
                )));
            }
            out.push(sym as u8);
        } else if sym == 256 {
            break;
        } else {
            let len_idx = (sym as usize).checked_sub(257).ok_or_else(|| {
                CraftoriaError::bad_request("CORRUPT_ARCHIVE", "invalid length symbol")
            })?;
            if len_idx >= LEN_BASE.len() {
                return Err(CraftoriaError::bad_request(
                    "CORRUPT_ARCHIVE",
                    "length symbol out of range",
                ));
            }
            let length =
                LEN_BASE[len_idx] as usize + reader.read_bits(LEN_EXTRA[len_idx])? as usize;
            let dist_sym = dist_tree.decode(reader)? as usize;
            if dist_sym >= DIST_BASE.len() {
                return Err(CraftoriaError::bad_request(
                    "CORRUPT_ARCHIVE",
                    "distance symbol out of range",
                ));
            }
            let dist =
                DIST_BASE[dist_sym] as usize + reader.read_bits(DIST_EXTRA[dist_sym])? as usize;
            if dist == 0 || dist > out.len() {
                return Err(CraftoriaError::bad_request(
                    "CORRUPT_ARCHIVE",
                    "invalid back-reference distance",
                ));
            }
            if out.len().saturating_add(length) > max_out {
                return Err(CraftoriaError::PayloadTooLarge(format!(
                    "decompressed content exceeds limit ({max_out} bytes)"
                )));
            }
            for _ in 0..length {
                let b = out[out.len() - dist];
                out.push(b);
            }
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn base64_and_stored_deflate_roundtrip_and_zip_bomb_guard() {
        let raw = b"\x89PNG\r\n\x1a\nhello";
        let enc = encode_base64(raw);
        assert_eq!(decode_base64(&enc).unwrap(), raw);
        assert!(decode_base64("abc$").is_err());

        // Valid stored zlib block for "Hello"
        let zlib_stored = [
            0x78, 0x01, 0x01, 0x05, 0x00, 0xfa, 0xff, b'H', b'e', b'l', b'l', b'o',
        ];
        assert_eq!(
            inflate_bounded(&zlib_stored, 64, true).unwrap(),
            b"Hello".to_vec()
        );
        // Output limit enforced strictly -> 413 PayloadTooLarge
        let err = inflate_bounded(&zlib_stored, 4, true).unwrap_err();
        assert_eq!(err.error_code(), "PAYLOAD_TOO_LARGE");
    }
}
