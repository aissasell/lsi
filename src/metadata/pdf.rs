#[cfg(feature = "rich-metadata")]
use std::collections::HashMap;
use std::io::Read;
use std::path::Path;

#[cfg(feature = "rich-metadata")]
use flate2::read::ZlibDecoder;
#[cfg(feature = "rich-metadata")]
use quick_xml::{events::Event, Reader, XmlVersion};

#[cfg(feature = "rich-metadata")]
const MAX_STREAM_DECOMPRESSED_BYTES: usize = 4 * 1024 * 1024;
#[cfg(feature = "rich-metadata")]
const MAX_TOTAL_DECOMPRESSED_BYTES: usize = 16 * 1024 * 1024;
#[cfg(feature = "rich-metadata")]
const MAX_OBJSTM_ENTRIES: usize = 16_384;

/// Where PDF metadata fields were discovered.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[cfg_attr(not(feature = "rich-metadata"), allow(dead_code))]
pub enum MetadataOrigin {
    InfoDictionary,
    Xmp,
    InfoAndXmp,
}

impl MetadataOrigin {
    /// Human-readable description of the metadata source.
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::InfoDictionary => "Info Dictionary",
            Self::Xmp => "XMP",
            Self::InfoAndXmp => "Info + XMP",
        }
    }
}

/// Metadata extracted from a PDF file header, trailer, Info Dictionary, and XMP stream.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct PdfMetadata {
    pub version: Option<String>,
    pub page_count: Option<u32>,
    pub title: Option<String>,
    pub author: Option<String>,
    pub subject: Option<String>,
    pub keywords: Option<String>,
    pub creator: Option<String>,
    pub producer: Option<String>,
    pub security: String,
    pub source: Option<MetadataOrigin>,
}

/// Extracts PDF metadata within `max_bytes` using pure-Rust header, Info Dictionary, and XMP parsing.
#[cfg_attr(not(test), allow(dead_code))]
pub fn read_pdf_metadata(path: &Path, max_bytes: u64) -> Option<PdfMetadata> {
    read_pdf_metadata_cancellable(path, max_bytes, &mut || false).flatten()
}

/// Cancellable variant of `read_pdf_metadata` returning `None` if cancelled mid-parse.
pub fn read_pdf_metadata_cancellable(
    path: &Path,
    max_bytes: u64,
    is_cancelled: &mut dyn FnMut() -> bool,
) -> Option<Option<PdfMetadata>> {
    let file = match crate::fs_ops::open_regular_file(path) {
        Ok(f) => f,
        Err(_) => return Some(None),
    };
    let file_len = match file.metadata() {
        Ok(m) => m.len(),
        Err(_) => return Some(None),
    };

    let mut header = Vec::with_capacity(32);
    if (&file).take(32).read_to_end(&mut header).is_err() {
        return Some(None);
    }
    let Some(version) = parse_pdf_version(&header) else {
        return Some(None);
    };

    if is_cancelled() {
        return None;
    }

    #[cfg(not(feature = "rich-metadata"))]
    {
        let _ = (max_bytes, file_len);
        Some(Some(PdfMetadata {
            version: Some(version),
            security: "Unknown (rich-metadata disabled)".to_string(),
            ..Default::default()
        }))
    }

    #[cfg(feature = "rich-metadata")]
    {
        if file_len > max_bytes {
            return Some(Some(PdfMetadata {
                version: Some(version),
                security: format!("Skipped (>{} MiB)", max_bytes / (1024 * 1024)),
                ..Default::default()
            }));
        }

        let remaining_cap = max_bytes.saturating_add(1).saturating_sub(header.len() as u64);
        let mut bytes = header;
        if file.take(remaining_cap).read_to_end(&mut bytes).is_err() {
            return Some(None);
        }
        if bytes.len() as u64 > max_bytes {
            return Some(Some(PdfMetadata {
                version: Some(version),
                security: format!("Skipped (>{} MiB)", max_bytes / (1024 * 1024)),
                ..Default::default()
            }));
        }
        parse_pdf_bytes(&bytes, version, is_cancelled).map(Some)
    }
}

fn parse_pdf_version(header: &[u8]) -> Option<String> {
    let idx = header.windows(5).position(|w| w == b"%PDF-")?;
    let rest = &header[idx + 5..];
    let end = rest
        .iter()
        .position(|&b| !b.is_ascii_digit() && b != b'.')
        .unwrap_or(rest.len());
    let ver = std::str::from_utf8(&rest[..end]).ok()?.trim();
    (!ver.is_empty()).then(|| ver.to_string())
}

#[cfg(feature = "rich-metadata")]
fn parse_pdf_bytes(
    data: &[u8],
    version: String,
    is_cancelled: &mut dyn FnMut() -> bool,
) -> Option<PdfMetadata> {
    let mut meta = PdfMetadata {
        version: Some(version),
        security: "None".to_string(),
        ..Default::default()
    };

    let objs = collect_indirect_objects(data, is_cancelled)?;
    let mut remaining_budget = MAX_TOTAL_DECOMPRESSED_BYTES;
    let obj_streams = collect_obj_stream_entries(&objs, &mut remaining_budget, is_cancelled)?;

    let has_encrypt_marker = has_trailer_encrypt(data)
        || contains_dict_key_not_null(data, b"/Encrypt")
        || objs.values().any(|body| contains_dict_key_not_null(body, b"/Encrypt"));

    if has_encrypt_marker {
        meta.security = "Encrypted".to_string();
    }

    // 1. Page count via Catalog -> Pages or maximum /Type /Pages /Count.
    if let Some(root_ref) = find_last_ref(data, b"/Root") {
        if let Some(catalog) = lookup_object(&objs, &obj_streams, root_ref) {
            if let Some(pages_ref) = find_first_ref(catalog, b"/Pages") {
                if let Some(pages_obj) = lookup_object(&objs, &obj_streams, pages_ref) {
                    meta.page_count = find_int_value(pages_obj, b"/Count");
                }
            }
        }
    }
    if meta.page_count.is_none() {
        let mut best_count: Option<u32> = None;
        for body in objs
            .values()
            .map(Vec::as_slice)
            .chain(obj_streams.values().map(Vec::as_slice))
        {
            let dict = find_subslice(body, b"stream").map_or(body, |s| &body[..s]);
            if is_pages_node(dict) {
                if let Some(c) = find_int_value(dict, b"/Count") {
                    best_count = Some(best_count.map_or(c, |prev| prev.max(c)));
                }
            }
        }
        meta.page_count = best_count;
    }

    // 2. Info Dictionary fields (only meaningful when unencrypted).
    let mut info_fields = ExtractedFields::default();
    if !has_encrypt_marker {
        if let Some(info_ref) = find_last_ref(data, b"/Info") {
            if let Some(info_body) = lookup_object(&objs, &obj_streams, info_ref) {
                info_fields = parse_info_dict(info_body);
            }
        }
    }

    // 3. XMP Metadata stream (usually uncompressed XML, or FlateDecode).
    let mut xmp_fields = ExtractedFields::default();
    if let Some(xmp_xml) = extract_xmp_xml(data, &objs, &mut remaining_budget) {
        xmp_fields = parse_xmp_xml(&xmp_xml);
    }

    let has_info = info_fields.has_any();
    let has_xmp = xmp_fields.has_any();
    meta.source = match (has_info, has_xmp) {
        (true, true) => Some(MetadataOrigin::InfoAndXmp),
        (true, false) => Some(MetadataOrigin::InfoDictionary),
        (false, true) => Some(MetadataOrigin::Xmp),
        (false, false) => None,
    };

    // Merge Info Dictionary + XMP (prefer Info or XMP when the other is absent; XMP is native UTF-8).
    meta.title = pick_non_empty(xmp_fields.title, info_fields.title);
    meta.author = pick_non_empty(xmp_fields.author, info_fields.author);
    meta.subject = pick_non_empty(xmp_fields.subject, info_fields.subject);
    meta.keywords = pick_non_empty(xmp_fields.keywords, info_fields.keywords);
    meta.creator = pick_non_empty(xmp_fields.creator, info_fields.creator);
    meta.producer = pick_non_empty(xmp_fields.producer, info_fields.producer);

    Some(meta)
}

#[cfg(feature = "rich-metadata")]
#[derive(Default)]
struct ExtractedFields {
    title: Option<String>,
    author: Option<String>,
    subject: Option<String>,
    keywords: Option<String>,
    creator: Option<String>,
    producer: Option<String>,
}

#[cfg(feature = "rich-metadata")]
impl ExtractedFields {
    fn has_any(&self) -> bool {
        self.title.is_some()
            || self.author.is_some()
            || self.subject.is_some()
            || self.keywords.is_some()
            || self.creator.is_some()
            || self.producer.is_some()
    }
}

#[cfg(feature = "rich-metadata")]
fn pick_non_empty(primary: Option<String>, secondary: Option<String>) -> Option<String> {
    primary
        .filter(|s| !s.trim().is_empty())
        .or_else(|| secondary.filter(|s| !s.trim().is_empty()))
}

#[cfg(feature = "rich-metadata")]
fn lookup_object<'a>(
    objs: &'a HashMap<u32, Vec<u8>>,
    obj_streams: &'a HashMap<u32, Vec<u8>>,
    num: u32,
) -> Option<&'a [u8]> {
    objs.get(&num)
        .or_else(|| obj_streams.get(&num))
        .map(Vec::as_slice)
}

#[cfg(feature = "rich-metadata")]
fn collect_indirect_objects(
    data: &[u8],
    is_cancelled: &mut dyn FnMut() -> bool,
) -> Option<HashMap<u32, Vec<u8>>> {
    let mut map = HashMap::new();
    let mut pos = 0_usize;
    let mut iter = 0_usize;

    while let Some(rel) = find_subslice(&data[pos..], b" obj") {
        if iter.is_multiple_of(256) && is_cancelled() {
            return None;
        }
        iter += 1;

        let obj_kw = pos + rel;
        let scan_floor = obj_kw.saturating_sub(32);
        let line_start = match data[scan_floor..obj_kw]
            .iter()
            .rposition(|&b| b == b'\n' || b == b'\r')
        {
            Some(rel_nl) => scan_floor + rel_nl + 1,
            None if scan_floor == 0 => 0,
            None => {
                pos = obj_kw + 4;
                continue;
            }
        };
        let header_slice = &data[line_start..obj_kw];
        if let Some(obj_num) = parse_obj_header(header_slice) {
            let body_start = obj_kw + 4;
            let Some(end_rel) = find_subslice(&data[body_start..], b"endobj") else {
                // Without any remaining `endobj` marker, no subsequent `obj` can close either.
                break;
            };
            let body = &data[body_start..body_start + end_rel];
            map.insert(obj_num, body.to_vec());
            pos = body_start + end_rel + 6;
            continue;
        }
        pos = obj_kw + 4;
    }

    Some(map)
}

#[cfg(feature = "rich-metadata")]
fn parse_obj_header(slice: &[u8]) -> Option<u32> {
    let text = std::str::from_utf8(slice).ok()?.trim();
    let mut parts = text.split_ascii_whitespace();
    let num: u32 = parts.next()?.parse().ok()?;
    let _gen: u32 = parts.next()?.parse().ok()?;
    if parts.next().is_some() {
        return None;
    }
    Some(num)
}

#[cfg(feature = "rich-metadata")]
fn collect_obj_stream_entries(
    objs: &HashMap<u32, Vec<u8>>,
    remaining_budget: &mut usize,
    is_cancelled: &mut dyn FnMut() -> bool,
) -> Option<HashMap<u32, Vec<u8>>> {
    let mut out = HashMap::new();
    for body in objs.values() {
        if is_cancelled() {
            return None;
        }
        if out.len() >= MAX_OBJSTM_ENTRIES || *remaining_budget == 0 {
            break;
        }
        if !contains_token_pair(body, b"/Type", b"/ObjStm") {
            continue;
        }
        let Some(first) = find_int_value(body, b"/First").map(|v| v as usize) else {
            continue;
        };
        let Some(n) = find_int_value(body, b"/N").map(|v| v as usize) else {
            continue;
        };
        let Some(stream_bytes) = extract_stream_bytes(body, remaining_budget) else {
            continue;
        };
        if first > stream_bytes.len() {
            continue;
        }
        let Ok(header_str) = std::str::from_utf8(&stream_bytes[..first]) else {
            continue;
        };
        let mut tokens = header_str.split_ascii_whitespace();
        let mut pairs: Vec<(u32, usize)> = Vec::with_capacity(n.min(4096));
        let mut valid_offsets = true;
        for _ in 0..n.min(4096) {
            let (Some(id_s), Some(off_s)) = (tokens.next(), tokens.next()) else {
                break;
            };
            let (Ok(id), Ok(off)) = (id_s.parse::<u32>(), off_s.parse::<usize>()) else {
                valid_offsets = false;
                break;
            };
            let Some(abs_off) = first.checked_add(off) else {
                valid_offsets = false;
                break;
            };
            if abs_off > stream_bytes.len()
                || pairs.last().is_some_and(|&(_, prev)| abs_off < prev)
            {
                valid_offsets = false;
                break;
            }
            pairs.push((id, abs_off));
        }
        if !valid_offsets {
            continue;
        }
        for i in 0..pairs.len() {
            if out.len() >= MAX_OBJSTM_ENTRIES {
                break;
            }
            let (id, start) = pairs[i];
            let end = pairs
                .get(i + 1)
                .map_or(stream_bytes.len(), |(_, next_start)| *next_start);
            if start < end {
                out.insert(id, stream_bytes[start..end].to_vec());
            }
        }
    }
    Some(out)
}

#[cfg(feature = "rich-metadata")]
fn extract_stream_bytes(obj_body: &[u8], remaining_budget: &mut usize) -> Option<Vec<u8>> {
    let stream_pos = find_subslice(obj_body, b"stream")?;
    let mut start = stream_pos + 6;
    if obj_body.get(start) == Some(&b'\r') && obj_body.get(start + 1) == Some(&b'\n') {
        start += 2;
    } else if obj_body.get(start) == Some(&b'\n') || obj_body.get(start) == Some(&b'\r') {
        start += 1;
    } else {
        return None;
    }
    let end_rel = find_subslice(&obj_body[start..], b"endstream")?;
    let mut raw = &obj_body[start..start + end_rel];
    while raw.last().is_some_and(|&b| b == b'\n' || b == b'\r') {
        raw = &raw[..raw.len() - 1];
    }

    let cap = MAX_STREAM_DECOMPRESSED_BYTES.min(*remaining_budget);
    if cap == 0 {
        return None;
    }

    let dict = &obj_body[..stream_pos];
    if find_subslice(dict, b"/FlateDecode").is_some() {
        let dec = ZlibDecoder::new(raw);
        let mut out = Vec::new();
        dec.take((cap + 1) as u64).read_to_end(&mut out).ok()?;
        if out.len() > cap {
            return None;
        }
        *remaining_budget = remaining_budget.saturating_sub(out.len());
        Some(out)
    } else if raw.len() <= cap {
        *remaining_budget = remaining_budget.saturating_sub(raw.len());
        Some(raw.to_vec())
    } else {
        None
    }
}

#[cfg(feature = "rich-metadata")]
fn has_trailer_encrypt(data: &[u8]) -> bool {
    if let Some(pos) = find_last_subslice(data, b"trailer") {
        let slice = &data[pos..];
        if contains_dict_key_not_null(slice, b"/Encrypt") {
            return true;
        }
    }
    false
}

#[cfg(feature = "rich-metadata")]
fn contains_dict_key_not_null(data: &[u8], key: &[u8]) -> bool {
    let mut pos = 0_usize;
    while let Some(rel) = find_subslice(&data[pos..], key) {
        let idx = pos + rel;
        let after = idx + key.len();
        let delim = data
            .get(after)
            .is_none_or(|&b| b.is_ascii_whitespace() || b == b'<' || b == b'/' || b == b'[');
        if delim {
            let rest = skip_ws(&data[after..]);
            if !rest.starts_with(b"null") {
                return true;
            }
        }
        pos = after;
    }
    false
}

#[cfg(feature = "rich-metadata")]
fn is_pages_node(body: &[u8]) -> bool {
    let mut pos = 0_usize;
    while let Some(rel) = find_subslice(&body[pos..], b"/Pages") {
        let idx = pos + rel;
        let next = body.get(idx + 6).copied();
        if next.is_none_or(|b| b.is_ascii_whitespace() || b == b'/' || b == b'>') {
            let before = body[..idx].iter().rposition(|&b| !b.is_ascii_whitespace());
            if let Some(b_idx) = before {
                if body[..=b_idx].ends_with(b"/Type") {
                    return true;
                }
            }
        }
        pos = idx + 6;
    }
    false
}

#[cfg(feature = "rich-metadata")]
fn contains_token_pair(data: &[u8], key: &[u8], val: &[u8]) -> bool {
    let mut pos = 0_usize;
    while let Some(rel) = find_subslice(&data[pos..], key) {
        let after_key = pos + rel + key.len();
        if data
            .get(after_key)
            .is_some_and(|&b| b.is_ascii_whitespace() || b == b'/')
        {
            let rest = skip_ws(&data[after_key..]);
            if rest.starts_with(val)
                && rest
                    .get(val.len())
                    .is_none_or(|&b| b.is_ascii_whitespace() || b == b'/' || b == b'>' || b == b']')
            {
                return true;
            }
        }
        pos = after_key;
    }
    false
}

#[cfg(feature = "rich-metadata")]
fn find_first_ref(data: &[u8], key: &[u8]) -> Option<u32> {
    let rel = find_subslice(data, key)?;
    let after = skip_ws(&data[rel + key.len()..]);
    parse_ref_number(after)
}

#[cfg(feature = "rich-metadata")]
fn find_last_ref(data: &[u8], key: &[u8]) -> Option<u32> {
    let mut pos = 0_usize;
    let mut last = None;
    while let Some(rel) = find_subslice(&data[pos..], key) {
        let idx = pos + rel + key.len();
        let next_b = data.get(idx).copied();
        if next_b.is_some_and(|b| b.is_ascii_whitespace() || b == b'[' || b == b'<') {
            let after = skip_ws(&data[idx..]);
            if let Some(num) = parse_ref_number(after) {
                last = Some(num);
            }
        }
        pos = idx;
    }
    last
}

#[cfg(feature = "rich-metadata")]
fn parse_ref_number(slice: &[u8]) -> Option<u32> {
    let s = std::str::from_utf8(&slice[..slice.len().min(32)]).ok()?;
    let mut parts = s.split_ascii_whitespace();
    let num: u32 = parts.next()?.parse().ok()?;
    let _gen: u32 = parts.next()?.parse().ok()?;
    let r = parts.next()?;
    if r == "R" || r.starts_with("R>") || r.starts_with("R/") || r.starts_with("R]") {
        Some(num)
    } else {
        None
    }
}

#[cfg(feature = "rich-metadata")]
fn find_int_value(data: &[u8], key: &[u8]) -> Option<u32> {
    let mut pos = 0_usize;
    while let Some(rel) = find_subslice(&data[pos..], key) {
        let after = pos + rel + key.len();
        if data.get(after).is_some_and(|b| b.is_ascii_whitespace()) {
            let digits_start = skip_ws(&data[after..]);
            let end = digits_start
                .iter()
                .position(|b| !b.is_ascii_digit())
                .unwrap_or(digits_start.len());
            if end > 0 {
                if let Ok(n) = std::str::from_utf8(&digits_start[..end])
                    .unwrap_or_default()
                    .parse::<u32>()
                {
                    return Some(n);
                }
            }
        }
        pos = after;
    }
    None
}

#[cfg(feature = "rich-metadata")]
fn parse_info_dict(body: &[u8]) -> ExtractedFields {
    ExtractedFields {
        title: find_pdf_string(body, b"/Title"),
        author: find_pdf_string(body, b"/Author"),
        subject: find_pdf_string(body, b"/Subject"),
        keywords: find_pdf_string(body, b"/Keywords"),
        creator: find_pdf_string(body, b"/Creator"),
        producer: find_pdf_string(body, b"/Producer"),
    }
}

#[cfg(feature = "rich-metadata")]
fn find_pdf_string(body: &[u8], key: &[u8]) -> Option<String> {
    let mut pos = 0_usize;
    while let Some(rel) = find_subslice(&body[pos..], key) {
        let after_key = pos + rel + key.len();
        if body
            .get(after_key)
            .is_some_and(|&b| b.is_ascii_whitespace() || b == b'(' || b == b'<')
        {
            let rest = skip_ws(&body[after_key..]);
            if rest.starts_with(b"(") {
                return parse_pdf_literal_string(&rest[1..]);
            }
            if rest.starts_with(b"<") && !rest.starts_with(b"<<") {
                return parse_pdf_hex_string(&rest[1..]);
            }
            return None;
        }
        pos = after_key;
    }
    None
}

#[cfg(feature = "rich-metadata")]
fn parse_pdf_literal_string(slice: &[u8]) -> Option<String> {
    let mut bytes = Vec::new();
    let mut depth = 1_usize;
    let mut i = 0_usize;

    while i < slice.len() {
        match slice[i] {
            b'(' => {
                depth += 1;
                bytes.push(b'(');
                i += 1;
            }
            b')' => {
                depth -= 1;
                if depth == 0 {
                    return decode_pdf_text_bytes(&bytes);
                }
                bytes.push(b')');
                i += 1;
            }
            b'\\' => {
                i += 1;
                if i >= slice.len() {
                    break;
                }
                match slice[i] {
                    b'n' => {
                        bytes.push(b' ');
                        i += 1;
                    }
                    b'r' | b't' => {
                        bytes.push(b' ');
                        i += 1;
                    }
                    b'b' | b'f' => i += 1,
                    b'(' | b')' | b'\\' => {
                        bytes.push(slice[i]);
                        i += 1;
                    }
                    b'\r' => {
                        i += 1;
                        if slice.get(i) == Some(&b'\n') {
                            i += 1;
                        }
                    }
                    b'\n' => i += 1,
                    b'0'..=b'7' => {
                        let mut oct = 0_u8;
                        for _ in 0..3 {
                            if let Some(&d) = slice.get(i).filter(|&&b| (b'0'..=b'7').contains(&b))
                            {
                                oct = oct.wrapping_mul(8).wrapping_add(d - b'0');
                                i += 1;
                            } else {
                                break;
                            }
                        }
                        bytes.push(oct);
                    }
                    other => {
                        bytes.push(other);
                        i += 1;
                    }
                }
            }
            b => {
                bytes.push(b);
                i += 1;
            }
        }
    }
    None
}

#[cfg(feature = "rich-metadata")]
fn parse_pdf_hex_string(slice: &[u8]) -> Option<String> {
    let end = slice.iter().position(|&b| b == b'>')?;
    let hex_digits: Vec<u8> = slice[..end]
        .iter()
        .copied()
        .filter(|b| b.is_ascii_hexdigit())
        .collect();
    if hex_digits.is_empty() {
        return None;
    }
    let mut bytes = Vec::with_capacity(hex_digits.len().div_ceil(2));
    for chunk in hex_digits.chunks(2) {
        let hi = hex_nibble(chunk[0])?;
        let lo = if chunk.len() == 2 {
            hex_nibble(chunk[1])?
        } else {
            0
        };
        bytes.push((hi << 4) | lo);
    }
    decode_pdf_text_bytes(&bytes)
}

#[cfg(feature = "rich-metadata")]
fn hex_nibble(b: u8) -> Option<u8> {
    match b {
        b'0'..=b'9' => Some(b - b'0'),
        b'a'..=b'f' => Some(b - b'a' + 10),
        b'A'..=b'F' => Some(b - b'A' + 10),
        _ => None,
    }
}

#[cfg(feature = "rich-metadata")]
fn decode_pdf_text_bytes(raw: &[u8]) -> Option<String> {
    let decoded = if raw.starts_with(&[0xFE, 0xFF]) {
        let units: Vec<u16> = raw[2..]
            .chunks_exact(2)
            .map(|c| u16::from_be_bytes([c[0], c[1]]))
            .collect();
        String::from_utf16_lossy(&units)
    } else if raw.starts_with(&[0xFF, 0xFE]) {
        let units: Vec<u16> = raw[2..]
            .chunks_exact(2)
            .map(|c| u16::from_le_bytes([c[0], c[1]]))
            .collect();
        String::from_utf16_lossy(&units)
    } else if let Ok(s) = std::str::from_utf8(raw) {
        s.to_string()
    } else {
        raw.iter().map(|&b| char::from(b)).collect()
    };

    let clean = decoded.trim().trim_matches('\0').to_string();
    (!clean.is_empty()).then_some(clean)
}

#[cfg(feature = "rich-metadata")]
fn extract_xmp_xml(
    data: &[u8],
    objs: &HashMap<u32, Vec<u8>>,
    remaining_budget: &mut usize,
) -> Option<String> {
    // Prefer direct uncompressed XMP packet scan first.
    if let Some(start) = find_subslice(data, b"<x:xmpmeta") {
        if let Some(end_rel) = find_subslice(&data[start..], b"</x:xmpmeta>") {
            let xml = &data[start..start + end_rel + 12];
            if let Ok(s) = std::str::from_utf8(xml) {
                return Some(s.to_string());
            }
        }
    }

    // Fallback: compressed /Type /Metadata /Subtype /XML stream object.
    for body in objs.values() {
        if contains_token_pair(body, b"/Type", b"/Metadata") {
            if let Some(decoded) = extract_stream_bytes(body, remaining_budget) {
                if let Ok(s) = String::from_utf8(decoded) {
                    if s.contains("xmpmeta") || s.contains("rdf:RDF") {
                        return Some(s);
                    }
                }
            }
        }
    }

    None
}

#[cfg(feature = "rich-metadata")]
fn parse_xmp_xml(xml: &str) -> ExtractedFields {
    let mut fields = ExtractedFields::default();
    let mut reader = Reader::from_str(xml);
    reader.config_mut().trim_text(true);

    let mut stack: Vec<String> = Vec::new();
    let mut list_items: Vec<String> = Vec::new();
    let mut active_prop: Option<String> = None;

    loop {
        match reader.read_event() {
            Ok(Event::Start(e)) => {
                let name = e.name().as_ref().to_owned();
                collect_xmp_attributes(&e, &mut fields);
                if matches!(
                    name.as_str(),
                    "dc:title" | "dc:creator" | "dc:description" | "dc:subject" | "pdf:Keywords" | "pdf:Producer" | "xmp:CreatorTool"
                ) {
                    active_prop = Some(name.clone());
                    list_items.clear();
                }
                stack.push(name);
            }
            Ok(Event::Empty(e)) => {
                collect_xmp_attributes(&e, &mut fields);
            }
            Ok(Event::Text(e)) => {
                let decoded = e.xml10_content();
                let text = decoded.trim().to_string();
                if text.is_empty() {
                    continue;
                }
                let current = stack.last().map(String::as_str);
                if let Some(prop) = active_prop.as_deref() {
                    if current == Some("rdf:li") || current == Some(prop) {
                        list_items.push(text);
                    }
                }
            }
            Ok(Event::End(e)) => {
                let qname = e.name();
                let name = qname.as_ref();
                if active_prop.as_deref() == Some(name) {
                    let joined = list_items.join(", ");
                    if !joined.is_empty() {
                        match name {
                            "dc:title" if fields.title.is_none() => fields.title = Some(joined),
                            "dc:creator" if fields.author.is_none() => fields.author = Some(joined),
                            "dc:description" if fields.subject.is_none() => {
                                fields.subject = Some(joined)
                            }
                            "dc:subject" | "pdf:Keywords" if fields.keywords.is_none() => {
                                fields.keywords = Some(joined)
                            }
                            "xmp:CreatorTool" if fields.creator.is_none() => {
                                fields.creator = Some(joined)
                            }
                            "pdf:Producer" if fields.producer.is_none() => {
                                fields.producer = Some(joined)
                            }
                            _ => {}
                        }
                    }
                    active_prop = None;
                    list_items.clear();
                }
                stack.pop();
            }
            Ok(Event::Eof) | Err(_) => break,
            _ => {}
        }
    }

    fields
}

#[cfg(feature = "rich-metadata")]
fn collect_xmp_attributes(e: &quick_xml::events::BytesStart<'_>, fields: &mut ExtractedFields) {
    for attr in e.attributes().flatten() {
        let key = attr.key.as_ref();
        let Ok(val_cow) = attr.normalized_value(XmlVersion::Implicit1_0) else {
            continue;
        };
        let val = val_cow.trim().to_string();
        if val.is_empty() {
            continue;
        }
        match key {
            "dc:title" if fields.title.is_none() => fields.title = Some(val),
            "dc:creator" if fields.author.is_none() => fields.author = Some(val),
            "dc:description" if fields.subject.is_none() => fields.subject = Some(val),
            "pdf:Keywords" if fields.keywords.is_none() => fields.keywords = Some(val),
            "xmp:CreatorTool" if fields.creator.is_none() => fields.creator = Some(val),
            "pdf:Producer" if fields.producer.is_none() => fields.producer = Some(val),
            _ => {}
        }
    }
}

#[cfg(feature = "rich-metadata")]
fn skip_ws(mut data: &[u8]) -> &[u8] {
    while let Some(&b) = data.first() {
        if b.is_ascii_whitespace() {
            data = &data[1..];
        } else {
            break;
        }
    }
    data
}

#[cfg(feature = "rich-metadata")]
fn find_subslice(haystack: &[u8], needle: &[u8]) -> Option<usize> {
    if needle.is_empty() {
        return Some(0);
    }
    haystack.windows(needle.len()).position(|w| w == needle)
}

#[cfg(feature = "rich-metadata")]
fn find_last_subslice(haystack: &[u8], needle: &[u8]) -> Option<usize> {
    if needle.is_empty() {
        return Some(haystack.len());
    }
    haystack.windows(needle.len()).rposition(|w| w == needle)
}
