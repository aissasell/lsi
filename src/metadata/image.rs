use std::io::{BufReader, Read, Seek, SeekFrom};
use std::path::Path;

const MAX_HEADER_SCAN_BYTES: u64 = 256 * 1024;
const MAX_EXIF_PAYLOAD_BYTES: usize = 512 * 1024;

/// Lightweight image container/header properties decoded without allocating pixel buffers.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ImageHeaderInfo {
    pub width: u32,
    pub height: u32,
    pub format: &'static str,
    pub color_space: Option<&'static str>,
    pub bit_depth: Option<String>,
    pub compression: Option<&'static str>,
    pub chroma_subsampling: Option<&'static str>,
}

/// Selected EXIF camera & capture fields extracted from APP1/eXIf/EXIF/TIFF headers.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct ExifInfo {
    pub camera: Option<String>,
    pub date_taken: Option<String>,
    pub exposure: Option<String>,
    pub orientation: Option<&'static str>,
}

/// Formats `width x height` as a reduced aspect ratio string (e.g. `16:9`).
pub fn format_aspect_ratio(width: u32, height: u32) -> String {
    if width == 0 || height == 0 {
        return "-".to_string();
    }
    let divisor = gcd(width, height).max(1);
    format!("{}:{}", width / divisor, height / divisor)
}

const fn gcd(mut a: u32, mut b: u32) -> u32 {
    while b != 0 {
        let r = a % b;
        a = b;
        b = r;
    }
    a
}

/// Reads header-only dimensions and encoding metadata for common raster image formats.
pub fn read_image_header(path: &Path) -> Option<ImageHeaderInfo> {
    let file = crate::fs_ops::open_regular_file(path).ok()?;
    let mut prefix = Vec::with_capacity(64);
    file.take(16).read_to_end(&mut prefix).ok()?;
    if prefix.len() < 6 {
        return None;
    }

    if prefix.starts_with(b"\x89PNG\r\n\x1a\n") {
        parse_png_header(path)
    } else if prefix.starts_with(&[0xFF, 0xD8]) {
        parse_jpeg_header(path)
    } else if prefix.len() >= 12 && &prefix[0..4] == b"RIFF" && &prefix[8..12] == b"WEBP" {
        parse_webp_header(path)
    } else if prefix.starts_with(b"GIF87a") || prefix.starts_with(b"GIF89a") {
        parse_gif_header(path)
    } else if prefix.starts_with(b"BM") {
        parse_bmp_header(path)
    } else if prefix.starts_with(&[0x00, 0x00, 0x01, 0x00]) {
        parse_ico_header(path)
    } else if prefix.starts_with(b"II\x2a\x00") || prefix.starts_with(b"MM\x00\x2a") {
        parse_tiff_header(path)
    } else {
        None
    }
}

/// Reads EXIF camera/capture metadata from JPEG APP1, PNG `eXIf`, WebP `EXIF`, or TIFF files.
pub fn read_image_exif(path: &Path) -> Option<ExifInfo> {
    let file = crate::fs_ops::open_regular_file(path).ok()?;
    let mut prefix = Vec::with_capacity(16);
    file.take(16).read_to_end(&mut prefix).ok()?;

    let tiff_bytes = if prefix.starts_with(&[0xFF, 0xD8]) {
        extract_jpeg_exif(path)?
    } else if prefix.starts_with(b"\x89PNG\r\n\x1a\n") {
        extract_png_exif(path)?
    } else if prefix.len() >= 12 && &prefix[0..4] == b"RIFF" && &prefix[8..12] == b"WEBP" {
        extract_webp_exif(path)?
    } else if prefix.starts_with(b"II\x2a\x00") || prefix.starts_with(b"MM\x00\x2a") {
        read_bounded_bytes(path, MAX_EXIF_PAYLOAD_BYTES)?
    } else {
        return None;
    };

    parse_tiff_exif(&tiff_bytes)
}

fn read_bounded_bytes(path: &Path, limit: usize) -> Option<Vec<u8>> {
    let file = crate::fs_ops::open_regular_file(path).ok()?;
    let mut out = Vec::new();
    file.take(limit as u64).read_to_end(&mut out).ok()?;
    Some(out)
}

fn read_prefix(path: &Path, limit: u64) -> Option<Vec<u8>> {
    let file = crate::fs_ops::open_regular_file(path).ok()?;
    let mut out = Vec::new();
    file.take(limit).read_to_end(&mut out).ok()?;
    Some(out)
}

fn parse_png_header(path: &Path) -> Option<ImageHeaderInfo> {
    let data = read_prefix(path, 65_536)?;
    if data.len() < 33 || &data[12..16] != b"IHDR" {
        return None;
    }
    let width = u32::from_be_bytes([data[16], data[17], data[18], data[19]]);
    let height = u32::from_be_bytes([data[20], data[21], data[22], data[23]]);
    let bit_depth_val = data[24];
    let color_type = data[25];
    let compression_val = data[26];

    let mut has_srgb = false;
    let mut pos = 8_usize;
    while pos + 12 <= data.len() {
        let len = u32::from_be_bytes([data[pos], data[pos + 1], data[pos + 2], data[pos + 3]]) as usize;
        let kind = &data[pos + 4..pos + 8];
        if kind == b"sRGB" {
            has_srgb = true;
        }
        if kind == b"IDAT" || kind == b"IEND" {
            break;
        }
        pos = pos.checked_add(12)?.checked_add(len)?;
    }

    let color_space = match (color_type, has_srgb) {
        (0, _) => Some("Grayscale"),
        (2, true) => Some("sRGB"),
        (2, false) => Some("RGB"),
        (3, _) => Some("Indexed"),
        (4, _) => Some("Grayscale+Alpha"),
        (6, true) => Some("sRGBA"),
        (6, false) => Some("RGBA"),
        _ => None,
    };

    Some(ImageHeaderInfo {
        width,
        height,
        format: "PNG",
        color_space,
        bit_depth: Some(format!("{bit_depth_val}-bit")),
        compression: (compression_val == 0).then_some("Deflate"),
        chroma_subsampling: None,
    })
}

fn parse_jpeg_header(path: &Path) -> Option<ImageHeaderInfo> {
    let file = crate::fs_ops::open_regular_file(path).ok()?;
    let mut reader = BufReader::new(file);
    let mut soi = [0_u8; 2];
    reader.read_exact(&mut soi).ok()?;
    if soi != [0xFF, 0xD8] {
        return None;
    }

    let mut seen_adobe_transform: Option<u8> = None;
    let mut scanned = 2_u64;

    while scanned < MAX_HEADER_SCAN_BYTES {
        let mut marker_prefix = [0_u8; 1];
        if reader.read_exact(&mut marker_prefix).is_err() {
            break;
        }
        scanned += 1;
        if marker_prefix[0] != 0xFF {
            continue;
        }
        let mut marker = [0_u8; 1];
        loop {
            if scanned >= MAX_HEADER_SCAN_BYTES {
                return None;
            }
            if reader.read_exact(&mut marker).is_err() {
                return None;
            }
            scanned += 1;
            if marker[0] != 0xFF {
                break;
            }
        }
        let m = marker[0];
        if m == 0x00 || (0xD0..=0xD7).contains(&m) || m == 0xD8 {
            continue;
        }
        if m == 0xDA || m == 0xD9 {
            break;
        }

        let mut len_buf = [0_u8; 2];
        reader.read_exact(&mut len_buf).ok()?;
        let seg_len = u16::from_be_bytes(len_buf) as usize;
        if seg_len < 2 {
            break;
        }
        let payload_len = seg_len - 2;
        scanned += seg_len as u64;

        // APP14 Adobe segment carries color transform byte.
        if m == 0xEE && payload_len >= 12 {
            let mut buf = vec![0_u8; payload_len.min(64)];
            let to_read = buf.len();
            reader.read_exact(&mut buf).ok()?;
            if payload_len > to_read {
                reader.seek(SeekFrom::Current((payload_len - to_read) as i64)).ok()?;
            }
            if buf.starts_with(b"Adobe") {
                seen_adobe_transform = Some(buf[11]);
            }
            continue;
        }

        if matches!(m, 0xC0..=0xC3 | 0xC5..=0xC7 | 0xC9..=0xCB | 0xCD..=0xCF) && payload_len >= 6
        {
            let mut sof = vec![0_u8; payload_len];
            reader.read_exact(&mut sof).ok()?;
            let bit_depth_val = sof[0];
            let height = u32::from(u16::from_be_bytes([sof[1], sof[2]]));
            let width = u32::from(u16::from_be_bytes([sof[3], sof[4]]));
            let components = sof[5] as usize;

            let compression = match m {
                0xC0 => Some("Baseline DCT"),
                0xC1 => Some("Extended Sequential DCT"),
                0xC2 => Some("Progressive DCT"),
                0xC3 => Some("Lossless JPEG"),
                _ => None,
            };

            let color_space = match (components, seen_adobe_transform) {
                (1, _) => Some("Grayscale"),
                (3, Some(0)) => Some("RGB"),
                (3, _) => Some("YCbCr"),
                (4, Some(2)) => Some("YCCK"),
                (4, _) => Some("CMYK"),
                _ => None,
            };

            let chroma_subsampling = if components == 3
                && !matches!(seen_adobe_transform, Some(0))
                && sof.len() >= 6 + 3 * 3
            {
                let y_samp = sof[7];
                let cb_samp = sof[10];
                let cr_samp = sof[13];
                let (yh, yv) = (y_samp >> 4, y_samp & 0x0F);
                let (bh, bv) = (cb_samp >> 4, cb_samp & 0x0F);
                let (rh, rv) = (cr_samp >> 4, cr_samp & 0x0F);
                if bh == rh && bv == rv {
                    match (yh, yv, bh, bv) {
                        (1, 1, 1, 1) | (2, 2, 2, 2) => Some("4:4:4"),
                        (2, 1, 1, 1) => Some("4:2:2"),
                        (2, 2, 1, 1) => Some("4:2:0"),
                        (1, 2, 1, 1) => Some("4:4:0"),
                        (4, 1, 1, 1) => Some("4:1:1"),
                        _ => None,
                    }
                } else {
                    None
                }
            } else {
                None
            };

            return Some(ImageHeaderInfo {
                width,
                height,
                format: "JPEG",
                color_space,
                bit_depth: Some(format!("{bit_depth_val}-bit")),
                compression,
                chroma_subsampling,
            });
        }

        reader.seek(SeekFrom::Current(payload_len as i64)).ok()?;
    }

    None
}

fn parse_webp_header(path: &Path) -> Option<ImageHeaderInfo> {
    let data = read_prefix(path, 64)?;
    if data.len() < 25 || &data[0..4] != b"RIFF" || &data[8..12] != b"WEBP" {
        return None;
    }
    let chunk = &data[12..16];
    match chunk {
        b"VP8 " => {
            if data.len() < 30 || data[23] != 0x9D || data[24] != 0x01 || data[25] != 0x2A {
                return None;
            }
            let width = u32::from(u16::from_le_bytes([data[26], data[27]]) & 0x3FFF);
            let height = u32::from(u16::from_le_bytes([data[28], data[29]]) & 0x3FFF);
            Some(ImageHeaderInfo {
                width,
                height,
                format: "WebP",
                color_space: Some("YCbCr"),
                bit_depth: Some("8-bit".to_string()),
                compression: Some("Lossy VP8"),
                chroma_subsampling: Some("4:2:0"),
            })
        }
        b"VP8L" => {
            if data.len() < 25 || data[20] != 0x2F {
                return None;
            }
            let bits = u32::from_le_bytes([data[21], data[22], data[23], data[24]]);
            let width = (bits & 0x3FFF) + 1;
            let height = ((bits >> 14) & 0x3FFF) + 1;
            let has_alpha = ((bits >> 28) & 1) == 1;
            Some(ImageHeaderInfo {
                width,
                height,
                format: "WebP",
                color_space: Some(if has_alpha { "RGBA" } else { "RGB" }),
                bit_depth: Some("8-bit".to_string()),
                compression: Some("Lossless VP8L"),
                chroma_subsampling: None,
            })
        }
        b"VP8X" => {
            if data.len() < 30 {
                return None;
            }
            let flags = data[20];
            let has_alpha = (flags & 0x10) != 0;
            let width = (u32::from(data[24])
                | (u32::from(data[25]) << 8)
                | (u32::from(data[26]) << 16))
                + 1;
            let height = (u32::from(data[27])
                | (u32::from(data[28]) << 8)
                | (u32::from(data[29]) << 16))
                + 1;
            Some(ImageHeaderInfo {
                width,
                height,
                format: "WebP",
                color_space: Some(if has_alpha { "YUVA" } else { "RGB / YCbCr" }),
                bit_depth: Some("8-bit".to_string()),
                compression: Some("WebP Extended (VP8X)"),
                chroma_subsampling: None,
            })
        }
        _ => None,
    }
}

fn parse_gif_header(path: &Path) -> Option<ImageHeaderInfo> {
    let data = read_prefix(path, 16)?;
    if data.len() < 11 {
        return None;
    }
    let width = u32::from(u16::from_le_bytes([data[6], data[7]]));
    let height = u32::from(u16::from_le_bytes([data[8], data[9]]));
    let packed = data[10];
    let color_bits = ((packed & 0x70) >> 4) + 1;
    Some(ImageHeaderInfo {
        width,
        height,
        format: "GIF",
        color_space: Some("Indexed"),
        bit_depth: Some(format!("{color_bits}-bit")),
        compression: Some("LZW"),
        chroma_subsampling: None,
    })
}

fn parse_bmp_header(path: &Path) -> Option<ImageHeaderInfo> {
    let data = read_prefix(path, 54)?;
    if data.len() < 26 {
        return None;
    }
    let dib_size = u32::from_le_bytes([data[14], data[15], data[16], data[17]]);
    if dib_size == 12 && data.len() >= 26 {
        let width = u32::from(u16::from_le_bytes([data[18], data[19]]));
        let height = u32::from(u16::from_le_bytes([data[20], data[21]]));
        let bpp = u16::from_le_bytes([data[24], data[25]]);
        return Some(ImageHeaderInfo {
            width,
            height,
            format: "BMP",
            color_space: Some(if bpp <= 8 { "Indexed" } else { "RGB" }),
            bit_depth: Some(format!("{bpp}-bit")),
            compression: Some("None"),
            chroma_subsampling: None,
        });
    }
    if data.len() < 34 {
        return None;
    }
    let width = i32::from_le_bytes([data[18], data[19], data[20], data[21]]).unsigned_abs();
    let height = i32::from_le_bytes([data[22], data[23], data[24], data[25]]).unsigned_abs();
    let bpp = u16::from_le_bytes([data[28], data[29]]);
    let comp_code = u32::from_le_bytes([data[30], data[31], data[32], data[33]]);
    let compression = match comp_code {
        0 => Some("None"),
        1 => Some("RLE8"),
        2 => Some("RLE4"),
        3 => Some("Bitfields"),
        _ => None,
    };
    let color_space = match bpp {
        1..=8 => Some("Indexed"),
        24 => Some("RGB"),
        32 => Some("RGBA"),
        _ => Some("RGB"),
    };
    Some(ImageHeaderInfo {
        width,
        height,
        format: "BMP",
        color_space,
        bit_depth: Some(format!("{bpp}-bit")),
        compression,
        chroma_subsampling: None,
    })
}

fn parse_ico_header(path: &Path) -> Option<ImageHeaderInfo> {
    let data = read_prefix(path, 256)?;
    if data.len() < 22 {
        return None;
    }
    let count = usize::from(u16::from_le_bytes([data[4], data[5]]));
    if count == 0 {
        return None;
    }
    let mut best: Option<(u32, u32, u16)> = None;
    for idx in 0..count {
        let off = 6 + idx * 16;
        if off + 16 > data.len() {
            break;
        }
        let w = if data[off] == 0 { 256 } else { u32::from(data[off]) };
        let h = if data[off + 1] == 0 {
            256
        } else {
            u32::from(data[off + 1])
        };
        let bpp = u16::from_le_bytes([data[off + 6], data[off + 7]]);
        if best.is_none_or(|(bw, bh, _)| w * h > bw * bh) {
            best = Some((w, h, bpp));
        }
    }
    let (width, height, bpp) = best?;
    Some(ImageHeaderInfo {
        width,
        height,
        format: "ICO",
        color_space: Some(if bpp == 32 { "RGBA" } else { "RGB" }),
        bit_depth: (bpp > 0).then(|| format!("{bpp}-bit")),
        compression: None,
        chroma_subsampling: None,
    })
}

#[derive(Clone, Copy)]
enum Endian {
    Little,
    Big,
}

impl Endian {
    fn u16(self, b: &[u8]) -> Option<u16> {
        let arr: [u8; 2] = b.get(..2)?.try_into().ok()?;
        Some(match self {
            Self::Little => u16::from_le_bytes(arr),
            Self::Big => u16::from_be_bytes(arr),
        })
    }

    fn u32(self, b: &[u8]) -> Option<u32> {
        let arr: [u8; 4] = b.get(..4)?.try_into().ok()?;
        Some(match self {
            Self::Little => u32::from_le_bytes(arr),
            Self::Big => u32::from_be_bytes(arr),
        })
    }
}

fn tiff_header_endian(data: &[u8]) -> Option<(Endian, usize)> {
    if data.len() < 8 {
        return None;
    }
    let endian = if &data[0..4] == b"II\x2a\x00" {
        Endian::Little
    } else if &data[0..4] == b"MM\x00\x2a" {
        Endian::Big
    } else {
        return None;
    };
    let ifd0_off = usize::try_from(endian.u32(&data[4..8])?).ok()?;
    Some((endian, ifd0_off))
}

fn parse_tiff_header(path: &Path) -> Option<ImageHeaderInfo> {
    let data = read_prefix(path, MAX_HEADER_SCAN_BYTES)?;
    let (endian, ifd0_off) = tiff_header_endian(&data)?;
    let entries_start = ifd0_off.checked_add(2)?;
    let count = usize::from(endian.u16(data.get(ifd0_off..entries_start)?)?);

    let mut width = None;
    let mut height = None;
    let mut bits = None;
    let mut comp = None;
    let mut photometric = None;

    for i in 0..count.min(128) {
        let entry_off = entries_start.checked_add(i.checked_mul(12)?)?;
        let entry_end = entry_off.checked_add(12)?;
        let entry = data.get(entry_off..entry_end)?;
        let tag = endian.u16(&entry[0..2])?;
        let ty = endian.u16(&entry[2..4])?;
        let cnt = endian.u32(&entry[4..8])?;
        let val = ifd_scalar_u32(data.as_slice(), endian, ty, cnt, &entry[8..12]);
        match tag {
            0x0100 => width = val,
            0x0101 => height = val,
            0x0102 => bits = val,
            0x0103 => comp = val,
            0x0106 => photometric = val,
            _ => {}
        }
    }

    let compression = match comp {
        Some(1) => Some("Uncompressed"),
        Some(5) => Some("LZW"),
        Some(6 | 7) => Some("JPEG"),
        Some(8 | 32946) => Some("Deflate"),
        Some(32773) => Some("PackBits"),
        _ => None,
    };
    let color_space = match photometric {
        Some(0 | 1) => Some("Grayscale"),
        Some(2) => Some("RGB"),
        Some(3) => Some("Indexed"),
        Some(5) => Some("CMYK"),
        Some(6) => Some("YCbCr"),
        _ => None,
    };

    Some(ImageHeaderInfo {
        width: width?,
        height: height?,
        format: "TIFF",
        color_space,
        bit_depth: bits.map(|b| format!("{b}-bit")),
        compression,
        chroma_subsampling: None,
    })
}

fn ifd_scalar_u32(
    data: &[u8],
    endian: Endian,
    ty: u16,
    count: u32,
    val_or_off: &[u8],
) -> Option<u32> {
    if count == 0 {
        return None;
    }
    let unit_size = match ty {
        1 | 2 => 1_usize,
        3 => 2,
        4 => 4,
        _ => return None,
    };
    let total = unit_size.checked_mul(count as usize)?;
    let slice = if total <= 4 {
        val_or_off
    } else {
        let off = usize::try_from(endian.u32(val_or_off)?).ok()?;
        data.get(off..off.checked_add(unit_size)?)?
    };
    match ty {
        1 => Some(u32::from(slice[0])),
        3 => endian.u16(slice).map(u32::from),
        4 => endian.u32(slice),
        _ => None,
    }
}

fn extract_jpeg_exif(path: &Path) -> Option<Vec<u8>> {
    let file = crate::fs_ops::open_regular_file(path).ok()?;
    let mut reader = BufReader::new(file);
    let mut soi = [0_u8; 2];
    reader.read_exact(&mut soi).ok()?;
    if soi != [0xFF, 0xD8] {
        return None;
    }

    let mut scanned = 2_u64;
    while scanned < MAX_HEADER_SCAN_BYTES {
        let mut p = [0_u8; 1];
        reader.read_exact(&mut p).ok()?;
        scanned += 1;
        if p[0] != 0xFF {
            continue;
        }
        let mut m = [0_u8; 1];
        loop {
            if scanned >= MAX_HEADER_SCAN_BYTES {
                return None;
            }
            reader.read_exact(&mut m).ok()?;
            scanned += 1;
            if m[0] != 0xFF {
                break;
            }
        }
        if m[0] == 0xDA || m[0] == 0xD9 {
            break;
        }
        if m[0] == 0x00 || (0xD0..=0xD8).contains(&m[0]) {
            continue;
        }

        let mut len_buf = [0_u8; 2];
        reader.read_exact(&mut len_buf).ok()?;
        let seg_len = u16::from_be_bytes(len_buf) as usize;
        if seg_len < 2 {
            break;
        }
        let payload_len = seg_len - 2;
        scanned += seg_len as u64;

        if m[0] == 0xE1 && (14..=MAX_EXIF_PAYLOAD_BYTES).contains(&payload_len) {
            let mut payload = vec![0_u8; payload_len];
            reader.read_exact(&mut payload).ok()?;
            if payload.starts_with(b"Exif\0\0") {
                return Some(payload[6..].to_vec());
            }
            continue;
        }

        reader.seek(SeekFrom::Current(payload_len as i64)).ok()?;
    }
    None
}

fn extract_png_exif(path: &Path) -> Option<Vec<u8>> {
    let data = read_prefix(path, MAX_EXIF_PAYLOAD_BYTES as u64)?;
    let mut pos = 8_usize;
    while pos + 12 <= data.len() {
        let len = u32::from_be_bytes([data[pos], data[pos + 1], data[pos + 2], data[pos + 3]]) as usize;
        let kind = &data[pos + 4..pos + 8];
        if kind == b"eXIf" {
            let start = pos + 8;
            let end = start.checked_add(len)?;
            return data.get(start..end).map(|s| s.to_vec());
        }
        if kind == b"IEND" {
            break;
        }
        pos = pos.checked_add(12)?.checked_add(len)?;
    }
    None
}

fn extract_webp_exif(path: &Path) -> Option<Vec<u8>> {
    let data = read_prefix(path, MAX_EXIF_PAYLOAD_BYTES as u64)?;
    let mut pos = 12_usize;
    while pos + 8 <= data.len() {
        let kind = &data[pos..pos + 4];
        let len = u32::from_le_bytes([data[pos + 4], data[pos + 5], data[pos + 6], data[pos + 7]]) as usize;
        let start = pos + 8;
        let end = start.checked_add(len)?;
        if kind == b"EXIF" {
            let raw = data.get(start..end)?;
            if raw.starts_with(b"Exif\0\0") {
                return Some(raw[6..].to_vec());
            }
            return Some(raw.to_vec());
        }
        let padded = len.checked_add(len & 1)?;
        pos = start.checked_add(padded)?;
    }
    None
}

fn parse_tiff_exif(data: &[u8]) -> Option<ExifInfo> {
    let (endian, ifd0_off) = tiff_header_endian(data)?;
    let entries0_start = ifd0_off.checked_add(2)?;
    let count0 = usize::from(endian.u16(data.get(ifd0_off..entries0_start)?)?);

    let mut make: Option<String> = None;
    let mut model: Option<String> = None;
    let mut orientation: Option<&'static str> = None;
    let mut exif_ifd_off: Option<usize> = None;

    for i in 0..count0.min(128) {
        let off = entries0_start.checked_add(i.checked_mul(12)?)?;
        let end = off.checked_add(12)?;
        let entry = data.get(off..end)?;
        let tag = endian.u16(&entry[0..2])?;
        let ty = endian.u16(&entry[2..4])?;
        let cnt = endian.u32(&entry[4..8])?;
        match tag {
            0x010F => make = ifd_ascii(data, endian, ty, cnt, &entry[8..12]),
            0x0110 => model = ifd_ascii(data, endian, ty, cnt, &entry[8..12]),
            0x0112 => {
                if let Some(code) = ifd_scalar_u32(data, endian, ty, cnt, &entry[8..12]) {
                    orientation = match code {
                        1 => Some("Normal (1)"),
                        2 => Some("Flip Horizontal (2)"),
                        3 => Some("Rotate 180 (3)"),
                        4 => Some("Flip Vertical (4)"),
                        5 => Some("Transpose (5)"),
                        6 => Some("Rotate 90 CW (6)"),
                        7 => Some("Transverse (7)"),
                        8 => Some("Rotate 90 CCW (8)"),
                        _ => None,
                    };
                }
            }
            0x8769 => {
                exif_ifd_off = ifd_scalar_u32(data, endian, ty, cnt, &entry[8..12])
                    .and_then(|v| usize::try_from(v).ok());
            }
            _ => {}
        }
    }

    let mut date_taken = None;
    let mut exposure_time = None;
    let mut f_number = None;
    let mut iso = None;
    let mut focal_length = None;

    if let Some(sub_off) = exif_ifd_off {
        if let Some(entries_sub_start) = sub_off.checked_add(2) {
            if let Some(cnt_bytes) = data.get(sub_off..entries_sub_start) {
                let count_sub = usize::from(endian.u16(cnt_bytes)?);
                for i in 0..count_sub.min(128) {
                    let Some(off) = entries_sub_start.checked_add(i.saturating_mul(12)) else {
                        break;
                    };
                    let Some(end) = off.checked_add(12) else {
                        break;
                    };
                    let Some(entry) = data.get(off..end) else {
                        break;
                    };
                let tag = endian.u16(&entry[0..2])?;
                let ty = endian.u16(&entry[2..4])?;
                let cnt = endian.u32(&entry[4..8])?;
                match tag {
                    0x9003 => date_taken = ifd_ascii(data, endian, ty, cnt, &entry[8..12]),
                    0x829A => exposure_time = ifd_rational(data, endian, ty, cnt, &entry[8..12]),
                    0x829D => f_number = ifd_rational(data, endian, ty, cnt, &entry[8..12]),
                    0x8827 | 0x8833 => {
                        if iso.is_none() {
                            iso = ifd_scalar_u32(data, endian, ty, cnt, &entry[8..12]);
                        }
                    }
                    0x920A => focal_length = ifd_rational(data, endian, ty, cnt, &entry[8..12]),
                    _ => {}
                }
            }
        }
        }
    }

    let camera = match (make, model) {
        (Some(mk), Some(md)) => {
            if md.to_ascii_lowercase().starts_with(&mk.to_ascii_lowercase()) {
                Some(md)
            } else {
                Some(format!("{mk} {md}"))
            }
        }
        (Some(mk), None) => Some(mk),
        (None, Some(md)) => Some(md),
        (None, None) => None,
    };

    let mut exp_parts = Vec::new();
    if let Some((num, den)) = focal_length {
        if den > 0 {
            let mm = f64::from(num) / f64::from(den);
            if (mm - mm.round()).abs() < 0.05 {
                exp_parts.push(format!("{:.0}mm", mm.round()));
            } else {
                exp_parts.push(format!("{mm:.1}mm"));
            }
        }
    }
    if let Some((num, den)) = f_number {
        if den > 0 {
            let f = f64::from(num) / f64::from(den);
            exp_parts.push(format!("f/{f:.1}"));
        }
    }
    if let Some((num, den)) = exposure_time {
        if num > 0 && den > 0 {
            if num < den && den % num == 0 {
                exp_parts.push(format!("1/{}s", den / num));
            } else if num < den {
                exp_parts.push(format!("1/{:.0}s", f64::from(den) / f64::from(num)));
            } else {
                exp_parts.push(format!("{:.1}s", f64::from(num) / f64::from(den)));
            }
        }
    }
    if let Some(iso_val) = iso {
        exp_parts.push(format!("ISO {iso_val}"));
    }

    let exposure = (!exp_parts.is_empty()).then(|| exp_parts.join("  "));

    if camera.is_none() && date_taken.is_none() && exposure.is_none() && orientation.is_none() {
        return None;
    }

    Some(ExifInfo {
        camera,
        date_taken,
        exposure,
        orientation,
    })
}

fn ifd_ascii(
    data: &[u8],
    endian: Endian,
    ty: u16,
    count: u32,
    val_or_off: &[u8],
) -> Option<String> {
    if ty != 2 || count == 0 {
        return None;
    }
    let len = usize::try_from(count).ok()?.min(256);
    let bytes = if len <= 4 {
        &val_or_off[..len]
    } else {
        let off = usize::try_from(endian.u32(val_or_off)?).ok()?;
        data.get(off..off.checked_add(len)?)?
    };
    let trimmed = bytes.split(|&b| b == 0).next().unwrap_or(bytes);
    let text = String::from_utf8_lossy(trimmed).trim().to_string();
    (!text.is_empty()).then_some(text)
}

fn ifd_rational(
    data: &[u8],
    endian: Endian,
    ty: u16,
    count: u32,
    val_or_off: &[u8],
) -> Option<(u32, u32)> {
    if (ty != 5 && ty != 10) || count == 0 {
        return None;
    }
    let off = usize::try_from(endian.u32(val_or_off)?).ok()?;
    let pair = data.get(off..off.checked_add(8)?)?;
    let num = endian.u32(&pair[0..4])?;
    let den = endian.u32(&pair[4..8])?;
    Some((num, den))
}
