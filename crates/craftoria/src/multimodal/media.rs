use crate::core::config::MultimodalConfig;
use crate::core::error::{CraftoriaError, Result};
use crate::multimodal::codec::{decode_base64, encode_base64};
use crate::workspace::sha256_hex;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ImageFormat {
    Png,
    Jpeg,
    Webp,
}

impl ImageFormat {
    pub fn mime_type(&self) -> &'static str {
        match self {
            Self::Png => "image/png",
            Self::Jpeg => "image/jpeg",
            Self::Webp => "image/webp",
        }
    }

    pub fn extension(&self) -> &'static str {
        match self {
            Self::Png => "png",
            Self::Jpeg => "jpg",
            Self::Webp => "webp",
        }
    }
}

#[derive(Debug, Clone)]
pub struct ValidatedImage {
    pub bytes: Vec<u8>,
    pub format: ImageFormat,
    pub mime_type: &'static str,
    pub width: u32,
    pub height: u32,
    pub sha256: String,
    pub data_uri: String,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum AudioFormat {
    Wav,
    Ogg,
    Mp3,
    M4a,
}

impl AudioFormat {
    pub fn mime_type(&self) -> &'static str {
        match self {
            Self::Wav => "audio/wav",
            Self::Ogg => "audio/ogg",
            Self::Mp3 => "audio/mpeg",
            Self::M4a => "audio/mp4",
        }
    }

    pub fn extension(&self) -> &'static str {
        match self {
            Self::Wav => "wav",
            Self::Ogg => "ogg",
            Self::Mp3 => "mp3",
            Self::M4a => "m4a",
        }
    }

    pub fn from_extension_or_mime(raw: &str) -> Option<Self> {
        let lower = raw.trim().to_ascii_lowercase();
        let base = lower.split(';').next().unwrap_or("").trim();
        match base {
            "wav" | "audio/wav" | "audio/x-wav" | "audio/wave" => Some(Self::Wav),
            "ogg" | "audio/ogg" | "application/ogg" | "audio/opus" => Some(Self::Ogg),
            "mp3" | "audio/mpeg" | "audio/mp3" => Some(Self::Mp3),
            "m4a" | "mp4" | "audio/mp4" | "audio/m4a" | "audio/x-m4a" => Some(Self::M4a),
            _ => None,
        }
    }
}

#[derive(Debug, Clone)]
pub struct ValidatedAudio {
    pub bytes: Vec<u8>,
    pub format: AudioFormat,
    pub mime_type: &'static str,
    pub duration_secs: Option<u64>,
    pub sha256: String,
    pub data_uri: String,
}

/// Decode a `data:<mime>;base64,<payload>` URI cleanly, rejecting malformed schemes or oversized payloads.
pub fn parse_data_uri(raw: &str, max_decoded_bytes: usize) -> Result<(Option<String>, Vec<u8>)> {
    let rest = raw.trim().strip_prefix("data:").ok_or_else(|| {
        CraftoriaError::bad_request("INVALID_DATA_URI", "expected a data:<mime>;base64,... URI")
    })?;
    let (header, b64_payload) = rest.split_once(',').ok_or_else(|| {
        CraftoriaError::bad_request("INVALID_DATA_URI", "data URI missing comma separator")
    })?;
    if !header
        .split(';')
        .any(|p| p.trim().eq_ignore_ascii_case("base64"))
    {
        return Err(CraftoriaError::bad_request(
            "INVALID_DATA_URI",
            "data URI must use base64 encoding",
        ));
    }

    // Fast upper-bound rejection before allocating decoded vector.
    let estimated_bytes = (b64_payload.len().saturating_mul(3)) / 4;
    if estimated_bytes > max_decoded_bytes.saturating_add(4) {
        return Err(CraftoriaError::PayloadTooLarge(format!(
            "media payload exceeds max limit ({max_decoded_bytes} bytes)"
        )));
    }

    let declared_mime = header
        .split(';')
        .next()
        .map(str::trim)
        .filter(|s| !s.is_empty() && !s.eq_ignore_ascii_case("base64"))
        .map(str::to_string);
    let bytes = decode_base64(b64_payload)?;
    if bytes.len() > max_decoded_bytes {
        return Err(CraftoriaError::PayloadTooLarge(format!(
            "decoded media payload ({} bytes) exceeds max limit ({max_decoded_bytes} bytes)",
            bytes.len()
        )));
    }
    Ok((declared_mime, bytes))
}

/// Decode either a `data:...;base64,...` URI or raw base64 string into bytes under `max_decoded_bytes`.
pub fn decode_inline_media(
    raw: &str,
    declared_mime: Option<&str>,
    max_decoded_bytes: usize,
) -> Result<(Option<String>, Vec<u8>)> {
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return Err(CraftoriaError::bad_request(
            "EMPTY_MEDIA",
            "media payload cannot be empty",
        ));
    }
    if trimmed.starts_with("data:") {
        let (uri_mime, bytes) = parse_data_uri(trimmed, max_decoded_bytes)?;
        let mime = declared_mime
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(str::to_string)
            .or(uri_mime);
        return Ok((mime, bytes));
    }
    let estimated = (trimmed.len().saturating_mul(3)) / 4;
    if estimated > max_decoded_bytes.saturating_add(4) {
        return Err(CraftoriaError::PayloadTooLarge(format!(
            "media payload exceeds max limit ({max_decoded_bytes} bytes)"
        )));
    }
    let bytes = decode_base64(trimmed)?;
    if bytes.len() > max_decoded_bytes {
        return Err(CraftoriaError::PayloadTooLarge(format!(
            "decoded media payload ({} bytes) exceeds max limit ({max_decoded_bytes} bytes)",
            bytes.len()
        )));
    }
    Ok((
        declared_mime
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(str::to_string),
        bytes,
    ))
}

/// Validate image magic bytes, size limit, declared MIME, and dimensions (`FR-J1-001`, `I6`).
pub fn validate_image_bytes(
    bytes: Vec<u8>,
    declared_mime: Option<&str>,
    cfg: &MultimodalConfig,
) -> Result<ValidatedImage> {
    if bytes.is_empty() {
        return Err(CraftoriaError::bad_request(
            "INVALID_IMAGE",
            "image payload is empty",
        ));
    }
    if bytes.len() > cfg.max_image_bytes {
        return Err(CraftoriaError::PayloadTooLarge(format!(
            "image size ({} bytes) exceeds max limit ({} bytes)",
            bytes.len(),
            cfg.max_image_bytes
        )));
    }

    let (format, width, height) = sniff_image_format_and_dims(&bytes)?;
    if width == 0
        || height == 0
        || width > cfg.max_image_dimension
        || height > cfg.max_image_dimension
    {
        return Err(CraftoriaError::bad_request(
            "INVALID_IMAGE_DIMENSIONS",
            format!(
                "image dimensions {width}x{height} are outside allowed range 1..={}",
                cfg.max_image_dimension
            ),
        ));
    }

    let actual_mime = format.mime_type();
    if let Some(decl) = declared_mime.map(str::trim).filter(|s| !s.is_empty()) {
        let norm_decl = normalize_image_mime(decl);
        if norm_decl != actual_mime {
            return Err(CraftoriaError::bad_request(
                "MIME_MISMATCH",
                format!(
                    "declared MIME type '{decl}' does not match detected image format '{actual_mime}'"
                ),
            ));
        }
    }

    let sha256 = sha256_hex(&bytes);
    let data_uri = format!("data:{actual_mime};base64,{}", encode_base64(&bytes));

    Ok(ValidatedImage {
        bytes,
        format,
        mime_type: actual_mime,
        width,
        height,
        sha256,
        data_uri,
    })
}

fn normalize_image_mime(raw: &str) -> String {
    let lower = raw
        .split(';')
        .next()
        .unwrap_or("")
        .trim()
        .to_ascii_lowercase();
    match lower.as_str() {
        "image/jpg" | "image/pjpeg" => "image/jpeg".to_string(),
        other => other.to_string(),
    }
}

fn sniff_image_format_and_dims(bytes: &[u8]) -> Result<(ImageFormat, u32, u32)> {
    // PNG: 8-byte signature + IHDR width/height
    if bytes.starts_with(b"\x89PNG\r\n\x1a\n") {
        if bytes.len() < 24 || &bytes[12..16] != b"IHDR" {
            return Err(CraftoriaError::bad_request(
                "INVALID_IMAGE",
                "corrupted PNG header (missing IHDR)",
            ));
        }
        let width = u32::from_be_bytes([bytes[16], bytes[17], bytes[18], bytes[19]]);
        let height = u32::from_be_bytes([bytes[20], bytes[21], bytes[22], bytes[23]]);
        return Ok((ImageFormat::Png, width, height));
    }

    // JPEG: SOI (0xFF 0xD8 0xFF) -> scan markers up to SOF
    if bytes.starts_with(b"\xff\xd8\xff") {
        let (width, height) = parse_jpeg_dimensions(bytes)?;
        return Ok((ImageFormat::Jpeg, width, height));
    }

    // WEBP: RIFF....WEBP + VP8/VP8L/VP8X chunk
    if bytes.len() >= 30 && &bytes[0..4] == b"RIFF" && &bytes[8..12] == b"WEBP" {
        let (width, height) = parse_webp_dimensions(bytes)?;
        return Ok((ImageFormat::Webp, width, height));
    }

    Err(CraftoriaError::bad_request(
        "UNSUPPORTED_IMAGE_FORMAT",
        "unsupported or invalid image format (supported: PNG, JPEG, WEBP)",
    ))
}

fn parse_jpeg_dimensions(bytes: &[u8]) -> Result<(u32, u32)> {
    let mut i = 2usize;
    while i + 3 < bytes.len() {
        if bytes[i] != 0xff {
            break;
        }
        while i < bytes.len() && bytes[i] == 0xff {
            i += 1;
        }
        if i >= bytes.len() {
            break;
        }
        let marker = bytes[i];
        i += 1;
        // Standalone markers (RST0..7, SOI, EOI, TEM) have no length field.
        if marker == 0x00 || marker == 0x01 || (0xd0..=0xd9).contains(&marker) {
            if marker == 0xd9 {
                break;
            }
            continue;
        }
        if i + 2 > bytes.len() {
            break;
        }
        let seg_len = u16::from_be_bytes([bytes[i], bytes[i + 1]]) as usize;
        if seg_len < 2 || i + seg_len > bytes.len() {
            break;
        }
        let is_sof = matches!(
            marker,
            0xc0..=0xc3 | 0xc5..=0xc7 | 0xc9..=0xcb | 0xcd..=0xcf
        );
        if is_sof {
            if seg_len < 7 || i + 7 > bytes.len() {
                return Err(CraftoriaError::bad_request(
                    "INVALID_IMAGE",
                    "corrupted JPEG frame header",
                ));
            }
            let height = u16::from_be_bytes([bytes[i + 3], bytes[i + 4]]) as u32;
            let width = u16::from_be_bytes([bytes[i + 5], bytes[i + 6]]) as u32;
            return Ok((width, height));
        }
        i += seg_len;
    }
    Err(CraftoriaError::bad_request(
        "INVALID_IMAGE",
        "corrupted JPEG image (missing start-of-frame marker)",
    ))
}

fn parse_webp_dimensions(bytes: &[u8]) -> Result<(u32, u32)> {
    let chunk = &bytes[12..16];
    match chunk {
        b"VP8 " if bytes.len() >= 30 => {
            if &bytes[23..26] != b"\x9d\x01\x2a" {
                return Err(CraftoriaError::bad_request(
                    "INVALID_IMAGE",
                    "corrupted WEBP VP8 header",
                ));
            }
            let w = (u16::from_le_bytes([bytes[26], bytes[27]]) & 0x3fff) as u32;
            let h = (u16::from_le_bytes([bytes[28], bytes[29]]) & 0x3fff) as u32;
            Ok((w, h))
        }
        b"VP8L" if bytes.len() >= 25 => {
            if bytes[20] != 0x2f {
                return Err(CraftoriaError::bad_request(
                    "INVALID_IMAGE",
                    "corrupted WEBP VP8L signature",
                ));
            }
            let b = u32::from_le_bytes([bytes[21], bytes[22], bytes[23], bytes[24]]);
            let w = (b & 0x3fff) + 1;
            let h = ((b >> 14) & 0x3fff) + 1;
            Ok((w, h))
        }
        b"VP8X" if bytes.len() >= 30 => {
            let w = 1 + (bytes[24] as u32 | ((bytes[25] as u32) << 8) | ((bytes[26] as u32) << 16));
            let h = 1 + (bytes[27] as u32 | ((bytes[28] as u32) << 8) | ((bytes[29] as u32) << 16));
            Ok((w, h))
        }
        _ => Err(CraftoriaError::bad_request(
            "INVALID_IMAGE",
            "corrupted or truncated WEBP header",
        )),
    }
}

/// Validate audio magic bytes, size limit, declared MIME/duration bounds (`FR-J4-001`).
pub fn validate_audio_bytes(
    bytes: Vec<u8>,
    declared_mime: Option<&str>,
    duration_hint_secs: Option<u64>,
    cfg: &MultimodalConfig,
) -> Result<ValidatedAudio> {
    if bytes.is_empty() {
        return Err(CraftoriaError::bad_request(
            "INVALID_AUDIO",
            "audio payload cannot be empty",
        ));
    }
    if bytes.len() > cfg.max_audio_bytes {
        return Err(CraftoriaError::PayloadTooLarge(format!(
            "audio size ({} bytes) exceeds max limit ({} bytes)",
            bytes.len(),
            cfg.max_audio_bytes
        )));
    }

    let (format, header_duration) = sniff_audio_format_and_duration(&bytes)?;
    let duration_secs = header_duration.or(duration_hint_secs);
    if let Some(dur) = duration_secs
        && dur > cfg.max_audio_duration_secs
    {
        return Err(CraftoriaError::PayloadTooLarge(format!(
            "audio duration ({dur}s) exceeds max limit ({}s)",
            cfg.max_audio_duration_secs
        )));
    }

    if let Some(decl) = declared_mime.map(str::trim).filter(|s| !s.is_empty()) {
        let Some(decl_fmt) = AudioFormat::from_extension_or_mime(decl) else {
            return Err(CraftoriaError::bad_request(
                "UNSUPPORTED_AUDIO_FORMAT",
                format!("unsupported audio MIME type '{decl}' (supported: WAV, OGG, MP3, M4A)"),
            ));
        };
        if decl_fmt != format {
            return Err(CraftoriaError::bad_request(
                "MIME_MISMATCH",
                format!(
                    "declared MIME type '{decl}' does not match detected audio format '{}'",
                    format.mime_type()
                ),
            ));
        }
    }

    let actual_mime = format.mime_type();
    let sha256 = sha256_hex(&bytes);
    let data_uri = format!("data:{actual_mime};base64,{}", encode_base64(&bytes));

    Ok(ValidatedAudio {
        bytes,
        format,
        mime_type: actual_mime,
        duration_secs,
        sha256,
        data_uri,
    })
}

fn sniff_audio_format_and_duration(bytes: &[u8]) -> Result<(AudioFormat, Option<u64>)> {
    // WAV: RIFF....WAVE
    if bytes.len() >= 12 && &bytes[0..4] == b"RIFF" && &bytes[8..12] == b"WAVE" {
        let duration = parse_wav_duration_secs(bytes);
        return Ok((AudioFormat::Wav, duration));
    }

    // OGG: OggS container
    if bytes.len() >= 27 && &bytes[0..4] == b"OggS" {
        return Ok((AudioFormat::Ogg, None));
    }

    // MP3: ID3 tag or MPEG-1/2 Layer III frame sync (0xFFE0 mask, non-zero layer)
    if (bytes.len() >= 10 && &bytes[0..3] == b"ID3")
        || (bytes.len() >= 4
            && bytes[0] == 0xff
            && (bytes[1] & 0xe0) == 0xe0
            && (bytes[1] & 0x06) == 0x02)
    {
        return Ok((AudioFormat::Mp3, None));
    }

    // M4A / MP4 ISO BMFF container: offset 4..8 == "ftyp"
    if bytes.len() >= 12 && &bytes[4..8] == b"ftyp" {
        let brand = &bytes[8..12];
        if brand.starts_with(b"M4A")
            || brand.starts_with(b"mp4")
            || brand == b"isom"
            || brand == b"iso2"
        {
            return Ok((AudioFormat::M4a, None));
        }
    }

    Err(CraftoriaError::bad_request(
        "UNSUPPORTED_AUDIO_FORMAT",
        "unsupported or invalid audio codec/container (supported: WAV, OGG, MP3, M4A)",
    ))
}

fn parse_wav_duration_secs(bytes: &[u8]) -> Option<u64> {
    let mut pos = 12usize;
    let mut byte_rate: Option<u32> = None;
    let mut data_bytes: Option<u32> = None;

    while pos + 8 <= bytes.len() {
        let chunk_id = &bytes[pos..pos + 4];
        let chunk_size = u32::from_le_bytes([
            bytes[pos + 4],
            bytes[pos + 5],
            bytes[pos + 6],
            bytes[pos + 7],
        ]) as usize;
        pos += 8;

        if chunk_id == b"fmt " && chunk_size >= 16 && pos + 16 <= bytes.len() {
            byte_rate = Some(u32::from_le_bytes([
                bytes[pos + 8],
                bytes[pos + 9],
                bytes[pos + 10],
                bytes[pos + 11],
            ]));
        } else if chunk_id == b"data" {
            data_bytes = Some(chunk_size.min(bytes.len().saturating_sub(pos)) as u32);
        }

        let padded = chunk_size + (chunk_size % 2);
        pos = pos.saturating_add(padded);
    }

    match (byte_rate, data_bytes) {
        (Some(br), Some(db)) if br > 0 => Some(((db as u64).div_ceil(br as u64)).max(1)),
        _ => None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    pub(crate) fn minimal_png(width: u32, height: u32) -> Vec<u8> {
        let mut out = Vec::new();
        out.extend_from_slice(b"\x89PNG\r\n\x1a\n");
        out.extend_from_slice(&13u32.to_be_bytes());
        out.extend_from_slice(b"IHDR");
        out.extend_from_slice(&width.to_be_bytes());
        out.extend_from_slice(&height.to_be_bytes());
        out.extend_from_slice(&[8, 6, 0, 0, 0]); // bit depth 8, RGBA
        out.extend_from_slice(&[0u8; 4]); // placeholder CRC
        out
    }

    pub(crate) fn minimal_wav(byte_rate: u32, payload_bytes: usize) -> Vec<u8> {
        let mut out = Vec::new();
        let total = 36 + payload_bytes as u32;
        out.extend_from_slice(b"RIFF");
        out.extend_from_slice(&total.to_le_bytes());
        out.extend_from_slice(b"WAVE");
        out.extend_from_slice(b"fmt ");
        out.extend_from_slice(&16u32.to_le_bytes());
        out.extend_from_slice(&1u16.to_le_bytes()); // PCM
        out.extend_from_slice(&1u16.to_le_bytes()); // mono
        out.extend_from_slice(&byte_rate.to_le_bytes());
        out.extend_from_slice(&byte_rate.to_le_bytes());
        out.extend_from_slice(&1u16.to_le_bytes());
        out.extend_from_slice(&8u16.to_le_bytes());
        out.extend_from_slice(b"data");
        out.extend_from_slice(&(payload_bytes as u32).to_le_bytes());
        out.resize(44 + payload_bytes, 0x80);
        out
    }

    #[test]
    fn image_validation_checks_magic_dims_mime_and_size() {
        let cfg = MultimodalConfig::default();
        let png = minimal_png(320, 240);
        let validated = validate_image_bytes(png.clone(), Some("image/png"), &cfg).unwrap();
        assert_eq!(validated.width, 320);
        assert_eq!(validated.height, 240);
        assert!(validated.data_uri.starts_with("data:image/png;base64,"));

        // MIME mismatch rejected
        let mismatch = validate_image_bytes(png.clone(), Some("image/jpeg"), &cfg).unwrap_err();
        assert_eq!(mismatch.error_code(), "MIME_MISMATCH");

        // Oversized rejected with 413
        let mut tiny_cfg = cfg.clone();
        tiny_cfg.max_image_bytes = 16;
        let too_big = validate_image_bytes(png, None, &tiny_cfg).unwrap_err();
        assert_eq!(too_big.error_code(), "PAYLOAD_TOO_LARGE");

        // Non-image rejected cleanly
        let bad = validate_image_bytes(b"<html>not png</html>".to_vec(), None, &cfg).unwrap_err();
        assert_eq!(bad.error_code(), "UNSUPPORTED_IMAGE_FORMAT");
    }

    #[test]
    fn audio_validation_checks_codecs_empty_duration_and_limits() {
        let cfg = MultimodalConfig::default();
        let wav = minimal_wav(8000, 16000);
        let ok = validate_audio_bytes(wav.clone(), Some("audio/wav"), None, &cfg).unwrap();
        assert_eq!(ok.duration_secs, Some(2));
        assert_eq!(ok.format, AudioFormat::Wav);

        // Empty audio -> 400
        let empty = validate_audio_bytes(Vec::new(), None, None, &cfg).unwrap_err();
        assert_eq!(empty.error_code(), "INVALID_AUDIO");

        // Duration limit -> 413
        let mut short_cfg = cfg.clone();
        short_cfg.max_audio_duration_secs = 1;
        let long_err = validate_audio_bytes(wav, None, None, &short_cfg).unwrap_err();
        assert_eq!(long_err.error_code(), "PAYLOAD_TOO_LARGE");

        // Corrupt codec -> 400
        let bad =
            validate_audio_bytes(b"#!/bin/sh\nrm -rf /".to_vec(), None, None, &cfg).unwrap_err();
        assert_eq!(bad.error_code(), "UNSUPPORTED_AUDIO_FORMAT");
    }
}
