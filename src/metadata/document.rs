use std::collections::HashSet;
use std::io::Read;
use std::path::Path;

#[cfg(feature = "rich-metadata")]
use flate2::read::DeflateDecoder;
#[cfg(feature = "rich-metadata")]
use quick_xml::{events::Event, Reader, XmlVersion};

use super::DocumentFormat;

const OLE2_MAGIC: [u8; 8] = [0xD0, 0xCF, 0x11, 0xE0, 0xA1, 0xB1, 0x1A, 0xE1];
#[cfg(feature = "rich-metadata")]
const MAX_ZIP_ENTRY_BYTES: usize = 2 * 1024 * 1024;
const MAX_OLE2_STREAM_BYTES: usize = 4 * 1024 * 1024;

/// Metadata extracted from Office Open XML (`.docx`), OpenDocument (`.odt`), or legacy `.doc` files.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct DocumentMetadata {
    pub title: Option<String>,
    pub author: Option<String>,
    pub subject: Option<String>,
    pub keywords: Option<String>,
    pub creator: Option<String>,
    pub page_count: Option<u32>,
    pub word_count: Option<u32>,
    pub security: String,
}

/// Reads metadata properties and encryption status for `.doc`, `.docx`, or `.odt` files within `max_bytes`.
pub fn read_document_metadata(
    path: &Path,
    format: DocumentFormat,
    max_bytes: u64,
) -> Option<DocumentMetadata> {
    let f = crate::fs_ops::open_regular_file(path).ok()?;
    let file_len = f.metadata().ok()?.len();
    if file_len > max_bytes {
        return Some(DocumentMetadata {
            security: format!("Skipped (>{} MiB)", max_bytes / (1024 * 1024)),
            ..Default::default()
        });
    }

    let mut head = Vec::with_capacity(8);
    (&f).take(8).read_to_end(&mut head).ok()?;
    if head.len() < 4 {
        return None;
    }

    if head.len() >= 8 && head[..8] == OLE2_MAGIC {
        let remaining_cap = max_bytes.saturating_add(1).saturating_sub(head.len() as u64);
        let mut bytes = head;
        f.take(remaining_cap).read_to_end(&mut bytes).ok()?;
        if bytes.len() as u64 > max_bytes {
            return Some(DocumentMetadata {
                security: format!("Skipped (>{} MiB)", max_bytes / (1024 * 1024)),
                ..Default::default()
            });
        }
        return parse_ole2_document(&bytes, format);
    }

    #[cfg(not(feature = "rich-metadata"))]
    {
        let _ = format;
        return Some(DocumentMetadata {
            security: "Unknown (rich-metadata disabled)".to_string(),
            ..Default::default()
        });
    }

    #[cfg(feature = "rich-metadata")]
    {
        if &head[0..2] == b"PK" {
            let remaining_cap = max_bytes.saturating_add(1).saturating_sub(head.len() as u64);
            let mut bytes = head;
            f.take(remaining_cap).read_to_end(&mut bytes).ok()?;
            if bytes.len() as u64 > max_bytes {
                return Some(DocumentMetadata {
                    security: format!("Skipped (>{} MiB)", max_bytes / (1024 * 1024)),
                    ..Default::default()
                });
            }
            return match format {
                DocumentFormat::Docx => parse_docx_zip(&bytes),
                DocumentFormat::Odt => parse_odt_zip(&bytes),
                DocumentFormat::Doc => parse_docx_zip(&bytes),
            };
        }
        None
    }
}

#[cfg(feature = "rich-metadata")]
fn parse_docx_zip(zip: &[u8]) -> Option<DocumentMetadata> {
    let mut meta = DocumentMetadata {
        security: "None".to_string(),
        ..Default::default()
    };

    if let Some(core_bytes) = read_zip_entry(zip, "docProps/core.xml") {
        let core_xml = String::from_utf8_lossy(&core_bytes);
        let mut reader = Reader::from_str(&core_xml);
        reader.config_mut().trim_text(true);
        let mut current = String::new();
        loop {
            match reader.read_event() {
                Ok(Event::Start(e)) => {
                    current = e.name().as_ref().to_owned();
                }
                Ok(Event::Text(e)) => {
                    let val = e.xml10_content();
                    let text = val.trim().to_string();
                    if text.is_empty() {
                        continue;
                    }
                    match local_xml_name(&current) {
                        "title" if meta.title.is_none() => meta.title = Some(text),
                        "creator" if meta.author.is_none() => meta.author = Some(text),
                        "subject" if meta.subject.is_none() => meta.subject = Some(text),
                        "keywords" if meta.keywords.is_none() => meta.keywords = Some(text),
                        _ => {}
                    }
                }
                Ok(Event::End(_)) => current.clear(),
                Ok(Event::Eof) | Err(_) => break,
                _ => {}
            }
        }
    }

    if let Some(app_bytes) = read_zip_entry(zip, "docProps/app.xml") {
        let app_xml = String::from_utf8_lossy(&app_bytes);
        let mut reader = Reader::from_str(&app_xml);
        reader.config_mut().trim_text(true);
        let mut current = String::new();
        loop {
            match reader.read_event() {
                Ok(Event::Start(e)) => {
                    current = e.name().as_ref().to_owned();
                }
                Ok(Event::Text(e)) => {
                    let val = e.xml10_content();
                    let text = val.trim().to_string();
                    if text.is_empty() {
                        continue;
                    }
                    match local_xml_name(&current) {
                        "Application" if meta.creator.is_none() => meta.creator = Some(text),
                        "Pages" => meta.page_count = text.parse().ok(),
                        "Words" => meta.word_count = text.parse().ok(),
                        _ => {}
                    }
                }
                Ok(Event::End(_)) => current.clear(),
                Ok(Event::Eof) | Err(_) => break,
                _ => {}
            }
        }
    }

    Some(meta)
}

#[cfg(feature = "rich-metadata")]
fn parse_odt_zip(zip: &[u8]) -> Option<DocumentMetadata> {
    let mut meta = DocumentMetadata {
        security: "None".to_string(),
        ..Default::default()
    };

    if let Some(manifest) = read_zip_entry(zip, "META-INF/manifest.xml") {
        let text = String::from_utf8_lossy(&manifest);
        if text.contains("encryption-data") {
            meta.security = "Encrypted (ODF)".to_string();
        }
    }

    if let Some(meta_bytes) = read_zip_entry(zip, "meta.xml") {
        let meta_xml = String::from_utf8_lossy(&meta_bytes);
        let mut reader = Reader::from_str(&meta_xml);
        reader.config_mut().trim_text(true);
        let mut current = String::new();
        let mut keywords: Vec<String> = Vec::new();
        loop {
            match reader.read_event() {
                Ok(Event::Start(e)) => {
                    current = e.name().as_ref().to_owned();
                    parse_odt_stats_attrs(&e, &mut meta);
                }
                Ok(Event::Empty(e)) => {
                    parse_odt_stats_attrs(&e, &mut meta);
                }
                Ok(Event::Text(e)) => {
                    let val = e.xml10_content();
                    let text = val.trim().to_string();
                    if text.is_empty() {
                        continue;
                    }
                    match current.as_str() {
                        "dc:title" if meta.title.is_none() => meta.title = Some(text),
                        "meta:initial-creator" | "dc:creator" if meta.author.is_none() => {
                            meta.author = Some(text)
                        }
                        "dc:subject" if meta.subject.is_none() => meta.subject = Some(text),
                        "meta:keyword" => keywords.push(text),
                        "meta:generator" if meta.creator.is_none() => meta.creator = Some(text),
                        _ => {}
                    }
                }
                Ok(Event::End(_)) => current.clear(),
                Ok(Event::Eof) | Err(_) => break,
                _ => {}
            }
        }
        if !keywords.is_empty() {
            meta.keywords = Some(keywords.join(", "));
        }
    }

    Some(meta)
}

#[cfg(feature = "rich-metadata")]
fn parse_odt_stats_attrs(e: &quick_xml::events::BytesStart<'_>, meta: &mut DocumentMetadata) {
    if e.name().as_ref() != "meta:document-statistic" {
        return;
    }
    for attr in e.attributes().flatten() {
        let key = attr.key.as_ref();
        let Ok(val) = attr.normalized_value(XmlVersion::Implicit1_0) else {
            continue;
        };
        match key {
            "meta:page-count" => meta.page_count = val.trim().parse().ok(),
            "meta:word-count" => meta.word_count = val.trim().parse().ok(),
            _ => {}
        }
    }
}

#[cfg(feature = "rich-metadata")]
fn local_xml_name(name: &str) -> &str {
    name.rsplit_once(':').map_or(name, |(_, local)| local)
}

#[cfg(feature = "rich-metadata")]
fn read_zip_entry(zip: &[u8], target_name: &str) -> Option<Vec<u8>> {
    // Locate EOCD signature PK\x05\x06 scanning backward within last 66 KiB.
    let search_start = zip.len().saturating_sub(65_557);
    let eocd_rel = zip[search_start..]
        .windows(4)
        .rposition(|w| w == [0x50, 0x4B, 0x05, 0x06])?;
    let eocd = search_start + eocd_rel;
    if eocd + 22 > zip.len() {
        return None;
    }
    let cd_size = u32::from_le_bytes(zip[eocd + 12..eocd + 16].try_into().ok()?) as usize;
    let cd_offset = u32::from_le_bytes(zip[eocd + 16..eocd + 20].try_into().ok()?) as usize;
    let cd_end = cd_offset.checked_add(cd_size)?.min(zip.len());

    let mut pos = cd_offset;
    while pos + 46 <= cd_end {
        if zip[pos..pos + 4] != [0x50, 0x4B, 0x01, 0x02] {
            break;
        }
        let method = u16::from_le_bytes([zip[pos + 10], zip[pos + 11]]);
        let comp_size = u32::from_le_bytes(zip[pos + 20..pos + 24].try_into().ok()?) as usize;
        let name_len = u16::from_le_bytes([zip[pos + 28], zip[pos + 29]]) as usize;
        let extra_len = u16::from_le_bytes([zip[pos + 30], zip[pos + 31]]) as usize;
        let comment_len = u16::from_le_bytes([zip[pos + 32], zip[pos + 33]]) as usize;
        let lfh_offset = u32::from_le_bytes(zip[pos + 42..pos + 46].try_into().ok()?) as usize;

        let name_start = pos + 46;
        let name_end = name_start.checked_add(name_len)?;
        let entry_name = std::str::from_utf8(zip.get(name_start..name_end)?).ok()?;
        let next_pos = name_end.checked_add(extra_len)?.checked_add(comment_len)?;

        if entry_name == target_name {
            let lfh_end = lfh_offset.checked_add(30)?;
            if lfh_end > zip.len() || zip[lfh_offset..lfh_offset + 4] != [0x50, 0x4B, 0x03, 0x04]
            {
                return None;
            }
            let lfh_name_len = u16::from_le_bytes([zip[lfh_offset + 26], zip[lfh_offset + 27]]) as usize;
            let lfh_extra_len = u16::from_le_bytes([zip[lfh_offset + 28], zip[lfh_offset + 29]]) as usize;
            let data_start = lfh_end
                .checked_add(lfh_name_len)?
                .checked_add(lfh_extra_len)?;
            let data_end = data_start.checked_add(comp_size)?;
            let payload = zip.get(data_start..data_end)?;
            return match method {
                0 => (payload.len() <= MAX_ZIP_ENTRY_BYTES).then(|| payload.to_vec()),
                8 => {
                    let dec = DeflateDecoder::new(payload);
                    let mut out = Vec::new();
                    dec.take((MAX_ZIP_ENTRY_BYTES + 1) as u64)
                        .read_to_end(&mut out)
                        .ok()?;
                    (out.len() <= MAX_ZIP_ENTRY_BYTES).then_some(out)
                }
                _ => None,
            };
        }

        pos = next_pos;
    }

    None
}

// --- Minimal pure-Rust OLE2 / CFB parser for .doc & encrypted OOXML .docx ---

const END_OF_CHAIN: u32 = 0xFFFF_FFFE;
const FREE_SECT: u32 = 0xFFFF_FFFF;

struct Ole2Container<'a> {
    data: &'a [u8],
    sector_size: usize,
    mini_sector_size: usize,
    mini_cutoff: u32,
    fat: Vec<u32>,
    mini_fat: Vec<u32>,
    mini_stream: Vec<u8>,
    entries: Vec<Ole2DirEntry>,
}

struct Ole2DirEntry {
    name: String,
    obj_type: u8,
    start_sector: u32,
    size: u64,
}

impl<'a> Ole2Container<'a> {
    fn parse(data: &'a [u8]) -> Option<Self> {
        if data.len() < 512 || data[0..8] != OLE2_MAGIC {
            return None;
        }
        let sector_shift = u16::from_le_bytes([data[30], data[31]]);
        let mini_shift = u16::from_le_bytes([data[32], data[33]]);
        if !(9..=12).contains(&sector_shift) || !(3..=9).contains(&mini_shift) {
            return None;
        }
        let sector_size = 1_usize << sector_shift;
        let mini_sector_size = 1_usize << mini_shift;
        if data.len() < sector_size {
            return None;
        }

        let dir_start = u32::from_le_bytes(data[48..52].try_into().ok()?);
        let mini_cutoff = u32::from_le_bytes(data[56..60].try_into().ok()?);
        let mini_fat_start = u32::from_le_bytes(data[60..64].try_into().ok()?);
        let difat_start = u32::from_le_bytes(data[68..72].try_into().ok()?);
        let difat_count = u32::from_le_bytes(data[72..76].try_into().ok()?);

        // Bound FAT sector table length by total data sectors in the container.
        let max_sectors = data.len() / sector_size;
        let max_fat_sectors = max_sectors.div_ceil(sector_size / 4).max(1);

        // Collect FAT sector IDs from header DIFAT[0..109] plus external DIFAT chain.
        let mut fat_sids = Vec::new();
        for i in 0..109 {
            if fat_sids.len() >= max_fat_sectors {
                break;
            }
            let off = 76 + i * 4;
            let sid = u32::from_le_bytes(data[off..off + 4].try_into().ok()?);
            if sid == FREE_SECT || sid == END_OF_CHAIN {
                break;
            }
            if (sid as usize) < max_sectors {
                fat_sids.push(sid);
            }
        }
        let mut difat_sid = difat_start;
        let mut visited_difat = HashSet::new();
        for _ in 0..difat_count.min(128) {
            if fat_sids.len() >= max_fat_sectors
                || difat_sid >= END_OF_CHAIN - 2
                || !visited_difat.insert(difat_sid)
            {
                break;
            }
            let Some(sec) = Self::raw_sector(data, sector_size, difat_sid) else {
                break;
            };
            let entries_per_sec = sector_size / 4 - 1;
            for idx in 0..entries_per_sec {
                if fat_sids.len() >= max_fat_sectors {
                    break;
                }
                let sid = u32::from_le_bytes(sec[idx * 4..idx * 4 + 4].try_into().ok()?);
                if sid == FREE_SECT || sid == END_OF_CHAIN {
                    break;
                }
                if (sid as usize) < max_sectors {
                    fat_sids.push(sid);
                }
            }
            let next_off = entries_per_sec * 4;
            difat_sid = u32::from_le_bytes(sec[next_off..next_off + 4].try_into().ok()?);
        }

        let mut fat = Vec::with_capacity(fat_sids.len() * (sector_size / 4));
        for sid in fat_sids {
            let Some(sec) = Self::raw_sector(data, sector_size, sid) else {
                break;
            };
            for chunk in sec.chunks_exact(4) {
                fat.push(u32::from_le_bytes([chunk[0], chunk[1], chunk[2], chunk[3]]));
            }
        }

        let dir_bytes = Self::read_fat_chain(data, sector_size, &fat, dir_start, MAX_OLE2_STREAM_BYTES)?;
        let mut entries = Vec::new();
        for raw_entry in dir_bytes.chunks_exact(128) {
            let obj_type = raw_entry[66];
            let name_bytes_len = u16::from_le_bytes([raw_entry[64], raw_entry[65]]) as usize;
            let capped = name_bytes_len.min(64);
            let units: Vec<u16> = raw_entry[..capped]
                .chunks_exact(2)
                .map(|c| u16::from_le_bytes([c[0], c[1]]))
                .take_while(|&u| u != 0)
                .collect();
            let name = String::from_utf16_lossy(&units);
            let start_sector = u32::from_le_bytes(raw_entry[116..120].try_into().ok()?);
            let size = u64::from_le_bytes(raw_entry[120..128].try_into().ok()?);
            entries.push(Ole2DirEntry {
                name,
                obj_type,
                start_sector,
                size,
            });
        }

        let mini_fat_bytes = Self::read_fat_chain(data, sector_size, &fat, mini_fat_start, 512 * 1024)
            .unwrap_or_default();
        let mini_fat: Vec<u32> = mini_fat_bytes
            .chunks_exact(4)
            .map(|c| u32::from_le_bytes([c[0], c[1], c[2], c[3]]))
            .collect();

        let mini_stream = entries
            .iter()
            .find(|e| e.obj_type == 5)
            .and_then(|root| {
                Self::read_fat_chain(
                    data,
                    sector_size,
                    &fat,
                    root.start_sector,
                    (root.size as usize).min(MAX_OLE2_STREAM_BYTES),
                )
            })
            .unwrap_or_default();

        Some(Self {
            data,
            sector_size,
            mini_sector_size,
            mini_cutoff,
            fat,
            mini_fat,
            mini_stream,
            entries,
        })
    }

    fn raw_sector(data: &[u8], sector_size: usize, sid: u32) -> Option<&[u8]> {
        // OLE2 sector 0 begins immediately after the single header sector (512B for v3, 4096B for v4).
        let off = sector_size.checked_add((sid as usize).checked_mul(sector_size)?)?;
        data.get(off..off.checked_add(sector_size)?)
    }

    fn read_fat_chain(
        data: &[u8],
        sector_size: usize,
        fat: &[u32],
        start_sid: u32,
        limit: usize,
    ) -> Option<Vec<u8>> {
        if start_sid == END_OF_CHAIN || start_sid == FREE_SECT {
            return None;
        }
        let mut out = Vec::new();
        let mut sid = start_sid;
        let mut visited = HashSet::new();
        let max_hops = fat.len().min(limit / sector_size + 2);
        for _ in 0..max_hops {
            if !visited.insert(sid) {
                break;
            }
            let Some(sec) = Self::raw_sector(data, sector_size, sid) else {
                break;
            };
            out.extend_from_slice(sec);
            if out.len() >= limit {
                out.truncate(limit);
                break;
            }
            let Some(&next) = fat.get(sid as usize) else {
                break;
            };
            if next == END_OF_CHAIN || next == FREE_SECT || next >= END_OF_CHAIN - 2 {
                break;
            }
            sid = next;
        }
        Some(out)
    }

    fn find_stream(&self, name: &str) -> Option<Vec<u8>> {
        let entry = self
            .entries
            .iter()
            .find(|e| e.obj_type == 2 && e.name == name)?;
        let target_len = usize::try_from(entry.size).ok()?.min(MAX_OLE2_STREAM_BYTES);
        if entry.size < u64::from(self.mini_cutoff) && !self.mini_stream.is_empty() {
            let mut out = Vec::with_capacity(target_len);
            let mut sid = entry.start_sector;
            let mut visited = HashSet::new();
            let max_hops = self.mini_fat.len().min(target_len / self.mini_sector_size + 2);
            for _ in 0..max_hops {
                if sid == END_OF_CHAIN || sid == FREE_SECT || !visited.insert(sid) {
                    break;
                }
                let Some(off) = (sid as usize).checked_mul(self.mini_sector_size) else {
                    break;
                };
                let Some(end) = off.checked_add(self.mini_sector_size) else {
                    break;
                };
                let Some(slice) = self.mini_stream.get(off..end) else {
                    break;
                };
                out.extend_from_slice(slice);
                if out.len() >= target_len {
                    out.truncate(target_len);
                    break;
                }
                let Some(&next) = self.mini_fat.get(sid as usize) else {
                    break;
                };
                sid = next;
            }
            out.truncate(target_len);
            Some(out)
        } else {
            let mut bytes = Self::read_fat_chain(
                self.data,
                self.sector_size,
                &self.fat,
                entry.start_sector,
                target_len,
            )?;
            bytes.truncate(target_len);
            Some(bytes)
        }
    }

    fn has_stream(&self, name: &str) -> bool {
        self.entries.iter().any(|e| e.obj_type == 2 && e.name == name)
    }
}

fn parse_ole2_document(bytes: &[u8], format: DocumentFormat) -> Option<DocumentMetadata> {
    let ole = Ole2Container::parse(bytes)?;
    let mut meta = DocumentMetadata {
        security: "None".to_string(),
        ..Default::default()
    };

    if ole.has_stream("EncryptionInfo") || ole.has_stream("EncryptedPackage") {
        meta.security = "Encrypted (OOXML)".to_string();
        return Some(meta);
    }

    if format == DocumentFormat::Doc {
        if let Some(word_doc) = ole.find_stream("WordDocument") {
            if word_doc.len() >= 12 {
                let fib_flags = u16::from_le_bytes([word_doc[10], word_doc[11]]);
                if (fib_flags & 0x0100) != 0 {
                    meta.security = "Encrypted (Password Required)".to_string();
                }
            }
        }
    }

    if let Some(summary) = ole.find_stream("\u{0005}SummaryInformation") {
        parse_summary_information_stream(&summary, &mut meta);
    }

    Some(meta)
}

fn parse_summary_information_stream(stream: &[u8], meta: &mut DocumentMetadata) {
    if stream.len() < 48 {
        return;
    }
    let section_count = u32::from_le_bytes([stream[24], stream[25], stream[26], stream[27]]) as usize;
    if section_count == 0 {
        return;
    }
    let sec_offset = u32::from_le_bytes([stream[44], stream[45], stream[46], stream[47]]) as usize;
    let Some(sec) = stream.get(sec_offset..) else {
        return;
    };
    if sec.len() < 8 {
        return;
    }
    let prop_count = u32::from_le_bytes([sec[4], sec[5], sec[6], sec[7]]) as usize;

    let mut codepage = 1252_u16;
    let mut props: Vec<(u32, usize)> = Vec::with_capacity(prop_count.min(64));
    for i in 0..prop_count.min(64) {
        let entry_off = 8 + i * 8;
        let Some(pair) = sec.get(entry_off..entry_off + 8) else {
            break;
        };
        let pid = u32::from_le_bytes([pair[0], pair[1], pair[2], pair[3]]);
        let val_off = u32::from_le_bytes([pair[4], pair[5], pair[6], pair[7]]) as usize;
        if pid == 1 {
            if let Some(val_slice) = val_off.checked_add(8).and_then(|end| sec.get(val_off..end)) {
                let vtype = u32::from_le_bytes([val_slice[0], val_slice[1], val_slice[2], val_slice[3]]);
                if vtype == 2 {
                    codepage = u16::from_le_bytes([val_slice[4], val_slice[5]]);
                }
            }
        }
        props.push((pid, val_off));
    }

    for (pid, val_off) in props {
        let Some(val_slice) = sec.get(val_off..) else {
            continue;
        };
        if val_slice.len() < 8 {
            continue;
        }
        let vtype = u32::from_le_bytes([val_slice[0], val_slice[1], val_slice[2], val_slice[3]]);
        match (pid, vtype) {
            (2, 30 | 31) => meta.title = decode_ole_string(vtype, &val_slice[4..], codepage),
            (3, 30 | 31) => meta.subject = decode_ole_string(vtype, &val_slice[4..], codepage),
            (4, 30 | 31) => meta.author = decode_ole_string(vtype, &val_slice[4..], codepage),
            (5, 30 | 31) => meta.keywords = decode_ole_string(vtype, &val_slice[4..], codepage),
            (18, 30 | 31) => meta.creator = decode_ole_string(vtype, &val_slice[4..], codepage),
            (14, 3) => {
                let val = i32::from_le_bytes([val_slice[4], val_slice[5], val_slice[6], val_slice[7]]);
                meta.page_count = u32::try_from(val).ok().filter(|&v| v > 0);
            }
            (15, 3) => {
                let val = i32::from_le_bytes([val_slice[4], val_slice[5], val_slice[6], val_slice[7]]);
                meta.word_count = u32::try_from(val).ok().filter(|&v| v > 0);
            }
            (19, 3) if meta.security == "None" => {
                let flags = u32::from_le_bytes([val_slice[4], val_slice[5], val_slice[6], val_slice[7]]);
                if flags != 0 {
                    meta.security = if (flags & 0x01) != 0 {
                        "Encrypted (Password Required)".to_string()
                    } else if (flags & 0x04) != 0 {
                        "Read-Only Enforced".to_string()
                    } else {
                        "Restricted".to_string()
                    };
                }
            }
            _ => {}
        }
    }
}

fn decode_ole_string(vtype: u32, payload: &[u8], codepage: u16) -> Option<String> {
    if payload.len() < 4 {
        return None;
    }
    let count = u32::from_le_bytes([payload[0], payload[1], payload[2], payload[3]]) as usize;
    if vtype == 30 {
        let raw = payload.get(4..4_usize.checked_add(count)?)?;
        let trimmed = raw.split(|&b| b == 0).next().unwrap_or(raw);
        let s = if codepage == 65001 {
            String::from_utf8_lossy(trimmed).into_owned()
        } else {
            trimmed.iter().map(|&b| char::from(b)).collect()
        };
        let clean = s.trim().to_string();
        (!clean.is_empty()).then_some(clean)
    } else {
        let byte_len = count.checked_mul(2)?;
        let raw = payload.get(4..4_usize.checked_add(byte_len)?)?;
        let units: Vec<u16> = raw
            .chunks_exact(2)
            .map(|c| u16::from_le_bytes([c[0], c[1]]))
            .take_while(|&u| u != 0)
            .collect();
        let clean = String::from_utf16_lossy(&units).trim().to_string();
        (!clean.is_empty()).then_some(clean)
    }
}
