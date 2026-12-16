use std::fs;
use std::io::Write;
use std::path::PathBuf;
use std::time::{Duration, SystemTime};

#[cfg(feature = "rich-metadata")]
use flate2::{write::DeflateEncoder, write::ZlibEncoder, Compression};

use super::*;
use crate::config::load_from_dir;

fn make_temp_dir(label: &str) -> PathBuf {
    let dir = std::env::temp_dir().join(format!(
        "lsi_meta_test_{label}_{}_{:?}",
        std::process::id(),
        std::thread::current().id()
    ));
    let _ = fs::remove_dir_all(&dir);
    fs::create_dir_all(&dir).unwrap();
    dir
}

fn synthetic_entry(path: &PathBuf, name: &str, is_dir: bool, is_symlink: bool) -> FileEntry {
    let meta = fs::symlink_metadata(path).ok();
    let size = meta.as_ref().map_or(0, fs::Metadata::len);
    #[cfg(unix)]
    let (mode, uid, gid) = {
        use std::os::unix::fs::MetadataExt;
        meta.as_ref()
            .map_or((0o100644, 1000, 1000), |m| (m.mode(), m.uid(), m.gid()))
    };
    #[cfg(not(unix))]
    let (mode, uid, gid) = (0, 0, 0);

    let extension = if is_dir {
        String::new()
    } else {
        Path::new(name)
            .extension()
            .and_then(|e| e.to_str())
            .unwrap_or("")
            .to_string()
    };

    FileEntry {
        name: name.to_string(),
        path: path.clone(),
        is_dir,
        is_symlink,
        symlink_target: is_symlink.then(|| fs::read_link(path).unwrap_or_default()),
        symlink_broken: is_symlink && fs::metadata(path).is_err(),
        is_executable: false,
        is_hidden: name.starts_with('.'),
        size,
        mode,
        uid,
        gid,
        owner: "alice".to_string(),
        group: "staff".to_string(),
        modified: meta.as_ref().and_then(|m| m.modified().ok()).or(Some(SystemTime::now())),
        extension,
    }
}

fn row_val<'a>(rows: &'a [MetadataRow], label: &str) -> Option<&'a str> {
    rows.iter()
        .find(|r| r.label == label)
        .map(|r| r.value.as_str())
}

#[test]
fn metadata_config_parses_show_metadata_and_sections_without_table_collision() {
    let dir = make_temp_dir("cfg");
    fs::write(
        dir.join("config.toml"),
        r#"
show_metadata = true
metadata_max_file_mb = 12

[metadata]
type = true
size = false
octal_permissions = true

[metadata.image]
aspect_ratio = true
chroma_subsampling = true
exif_camera = true

[metadata.pdf]
producer = true
source = true

[metadata.document]
word_count = false

[metadata.video]
frame_rate = true
"#,
    )
    .unwrap();

    let loaded = load_from_dir(&dir);
    assert!(loaded.warning.is_none(), "unexpected warning: {:?}", loaded.warning);
    assert_eq!(loaded.config.show_metadata, Some(true));
    assert_eq!(loaded.config.metadata_max_file_mb, Some(12));

    let mc = &loaded.config.metadata;
    assert!(mc.show_type);
    assert!(!mc.size);
    assert!(mc.octal_permissions);
    assert!(mc.image.aspect_ratio);
    assert!(mc.image.chroma_subsampling);
    assert!(mc.image.exif_camera);
    assert!(!mc.image.exif_date_taken);
    assert!(mc.pdf.producer);
    assert!(mc.pdf.source);
    assert!(mc.pdf.author);
    assert!(!mc.document.word_count);
    assert!(mc.document.page_count);
    assert!(mc.video.frame_rate);
    assert!(mc.video.duration);

    let _ = fs::remove_dir_all(&dir);
}

#[test]
fn disabled_fields_skip_async_work_and_gate_unix_fields() {
    let dir = make_temp_dir("gating");
    let sub = dir.join("sub");
    fs::create_dir_all(&sub).unwrap();
    fs::write(sub.join("a.txt"), "hello\n").unwrap();
    let pdf_path = dir.join("fake.pdf");
    fs::write(&pdf_path, b"%PDF-1.7\n").unwrap();

    let dir_entry = synthetic_entry(&sub, "sub", true, false);
    let pdf_entry = synthetic_entry(&pdf_path, "fake.pdf", false, false);

    let mut cfg = MetadataConfig {
        octal_permissions: true,
        inode: true,
        hard_links: true,
        ..Default::default()
    };
    cfg.directory.item_count = false;
    cfg.pdf = MetadataPdfConfig {
        author: false,
        title: false,
        subject: false,
        keywords: false,
        creator: false,
        producer: false,
        version: false,
        page_count: false,
        security: false,
        source: false,
    };

    assert!(!needs_async_collection(FileKind::Directory, &cfg));
    assert!(!needs_async_collection(FileKind::Pdf, &cfg));
    assert!(cfg.needs_extra_lstat() == cfg!(unix));

    let (_kind, rows) = collect_tier1_metadata(&pdf_entry, &cfg);
    #[cfg(unix)]
    {
        assert!(row_val(&rows, "Perms").is_some_and(|v| v.contains("(0")));
        assert!(row_val(&rows, "Inode").is_some());
        assert!(row_val(&rows, "Links").is_some());
    }
    #[cfg(not(unix))]
    {
        assert!(row_val(&rows, "Inode").is_none());
        assert!(row_val(&rows, "Links").is_none());
    }

    let (_dk, drows) = collect_tier1_metadata(&dir_entry, &cfg);
    assert!(row_val(&drows, "Items").is_none());

    let _ = fs::remove_dir_all(&dir);
}

#[test]
fn text_metadata_counts_lines_endings_and_256k_cap() {
    let dir = make_temp_dir("text");
    let lf_file = dir.join("lf.rs");
    fs::write(&lf_file, "fn a() {}\nfn b() {}\n").unwrap();
    let crlf_file = dir.join("crlf.txt");
    fs::write(&crlf_file, "one\r\ntwo\r\nthree").unwrap();
    let big_file = dir.join("big.log");
    let big_content = "line\n".repeat(60_000); // > 256 KiB
    fs::write(&big_file, big_content).unwrap();

    let cfg = MetadataConfig::default();

    let (_, lf_rows) = collect_tier1_metadata(&synthetic_entry(&lf_file, "lf.rs", false, false), &cfg);
    assert_eq!(row_val(&lf_rows, "Type"), Some("Rust Source (text)"));
    assert_eq!(row_val(&lf_rows, "Lines"), Some("2 (LF)"));

    let (_, crlf_rows) =
        collect_tier1_metadata(&synthetic_entry(&crlf_file, "crlf.txt", false, false), &cfg);
    assert_eq!(row_val(&crlf_rows, "Lines"), Some("3 (CRLF)"));

    let (_, big_rows) =
        collect_tier1_metadata(&synthetic_entry(&big_file, "big.log", false, false), &cfg);
    assert!(row_val(&big_rows, "Lines").is_some_and(|v| v.starts_with("> ") && v.contains("(256+ KiB)") && v.contains("(LF)")));

    let _ = fs::remove_dir_all(&dir);
}

fn make_tiff_exif_payload() -> Vec<u8> {
    // Little-endian TIFF with IFD0 (Make, Model, Orientation=6, ExifIFDPointer) + ExifIFD (DateTimeOriginal, ExposureTime, FNumber, ISO, FocalLength)
    let mut b = Vec::new();
    b.extend_from_slice(b"II\x2a\x00");
    b.extend_from_slice(&8_u32.to_le_bytes()); // IFD0 at 8

    // IFD0: 4 entries at 8..58 (2 + 4*12 + 4 = 54 -> ends at 62)
    b.extend_from_slice(&4_u16.to_le_bytes());
    let make_off = 62_u32; // "Sony\0" (5 bytes -> 62..67)
    let model_off = 68_u32; // "ILCE-7M4\0" (9 bytes -> 68..77)
    let exif_ifd_off = 80_u32;

    // 0x010F Make (ASCII=2, len=5)
    b.extend_from_slice(&0x010F_u16.to_le_bytes());
    b.extend_from_slice(&2_u16.to_le_bytes());
    b.extend_from_slice(&5_u32.to_le_bytes());
    b.extend_from_slice(&make_off.to_le_bytes());
    // 0x0110 Model (ASCII=2, len=9)
    b.extend_from_slice(&0x0110_u16.to_le_bytes());
    b.extend_from_slice(&2_u16.to_le_bytes());
    b.extend_from_slice(&9_u32.to_le_bytes());
    b.extend_from_slice(&model_off.to_le_bytes());
    // 0x0112 Orientation (SHORT=3, cnt=1, val=6)
    b.extend_from_slice(&0x0112_u16.to_le_bytes());
    b.extend_from_slice(&3_u16.to_le_bytes());
    b.extend_from_slice(&1_u32.to_le_bytes());
    b.extend_from_slice(&6_u16.to_le_bytes());
    b.extend_from_slice(&0_u16.to_le_bytes());
    // 0x8769 ExifIFDPointer (LONG=4, cnt=1)
    b.extend_from_slice(&0x8769_u16.to_le_bytes());
    b.extend_from_slice(&4_u16.to_le_bytes());
    b.extend_from_slice(&1_u32.to_le_bytes());
    b.extend_from_slice(&exif_ifd_off.to_le_bytes());
    // Next IFD
    b.extend_from_slice(&0_u32.to_le_bytes());

    b.resize(make_off as usize, 0);
    b.extend_from_slice(b"Sony\0");
    b.resize(model_off as usize, 0);
    b.extend_from_slice(b"ILCE-7M4\0");
    b.resize(exif_ifd_off as usize, 0);

    // ExifIFD: 5 entries (2 + 5*12 + 4 = 66 bytes -> 80..146)
    let data_base = exif_ifd_off + 66;
    let dt_off = data_base; // "2026:12:01 10:20:30\0" (20 bytes)
    let exp_off = dt_off + 20; // rational (8 bytes)
    let fnum_off = exp_off + 8; // rational (8 bytes)
    let focal_off = fnum_off + 8; // rational (8 bytes)

    b.extend_from_slice(&5_u16.to_le_bytes());
    // 0x829A ExposureTime = 1/250
    b.extend_from_slice(&0x829A_u16.to_le_bytes());
    b.extend_from_slice(&5_u16.to_le_bytes());
    b.extend_from_slice(&1_u32.to_le_bytes());
    b.extend_from_slice(&exp_off.to_le_bytes());
    // 0x829D FNumber = 28/10 (f/2.8)
    b.extend_from_slice(&0x829D_u16.to_le_bytes());
    b.extend_from_slice(&5_u16.to_le_bytes());
    b.extend_from_slice(&1_u32.to_le_bytes());
    b.extend_from_slice(&fnum_off.to_le_bytes());
    // 0x8827 ISO = 400
    b.extend_from_slice(&0x8827_u16.to_le_bytes());
    b.extend_from_slice(&3_u16.to_le_bytes());
    b.extend_from_slice(&1_u32.to_le_bytes());
    b.extend_from_slice(&400_u16.to_le_bytes());
    b.extend_from_slice(&0_u16.to_le_bytes());
    // 0x9003 DateTimeOriginal
    b.extend_from_slice(&0x9003_u16.to_le_bytes());
    b.extend_from_slice(&2_u16.to_le_bytes());
    b.extend_from_slice(&20_u32.to_le_bytes());
    b.extend_from_slice(&dt_off.to_le_bytes());
    // 0x920A FocalLength = 35/1 (35mm)
    b.extend_from_slice(&0x920A_u16.to_le_bytes());
    b.extend_from_slice(&5_u16.to_le_bytes());
    b.extend_from_slice(&1_u32.to_le_bytes());
    b.extend_from_slice(&focal_off.to_le_bytes());
    b.extend_from_slice(&0_u32.to_le_bytes());

    b.extend_from_slice(b"2026:12:01 10:20:30\0");
    b.extend_from_slice(&1_u32.to_le_bytes());
    b.extend_from_slice(&250_u32.to_le_bytes());
    b.extend_from_slice(&28_u32.to_le_bytes());
    b.extend_from_slice(&10_u32.to_le_bytes());
    b.extend_from_slice(&35_u32.to_le_bytes());
    b.extend_from_slice(&1_u32.to_le_bytes());
    b
}

#[test]
fn image_headers_and_exif_parse_for_png_jpeg_and_webp() {
    let dir = make_temp_dir("images");
    let exif_tiff = make_tiff_exif_payload();

    // 1. PNG IHDR (1280x720, 8-bit, RGBA=6, sRGB chunk + eXIf chunk)
    let mut png = Vec::new();
    png.extend_from_slice(b"\x89PNG\r\n\x1a\n");
    png.extend_from_slice(&13_u32.to_be_bytes());
    png.extend_from_slice(b"IHDR");
    png.extend_from_slice(&1280_u32.to_be_bytes());
    png.extend_from_slice(&720_u32.to_be_bytes());
    png.extend_from_slice(&[8, 6, 0, 0, 0]);
    png.extend_from_slice(&[0; 4]);
    png.extend_from_slice(&1_u32.to_be_bytes());
    png.extend_from_slice(b"sRGB");
    png.push(0);
    png.extend_from_slice(&[0; 4]);
    png.extend_from_slice(&(exif_tiff.len() as u32).to_be_bytes());
    png.extend_from_slice(b"eXIf");
    png.extend_from_slice(&exif_tiff);
    png.extend_from_slice(&[0; 4]);
    png.extend_from_slice(&0_u32.to_be_bytes());
    png.extend_from_slice(b"IEND");
    png.extend_from_slice(&[0; 4]);
    let png_path = dir.join("banner.png");
    fs::write(&png_path, &png).unwrap();

    // 2. JPEG APP1 Exif + SOF0 (4032x3024, 8-bit, YCbCr 4:2:0)
    let mut jpg = vec![0xFF, 0xD8];
    let mut app1 = Vec::new();
    app1.extend_from_slice(b"Exif\0\0");
    app1.extend_from_slice(&exif_tiff);
    jpg.extend_from_slice(&[0xFF, 0xE1]);
    jpg.extend_from_slice(&((app1.len() + 2) as u16).to_be_bytes());
    jpg.extend_from_slice(&app1);
    jpg.extend_from_slice(&[0xFF, 0xC0, 0x00, 17, 8]);
    jpg.extend_from_slice(&3024_u16.to_be_bytes());
    jpg.extend_from_slice(&4032_u16.to_be_bytes());
    jpg.push(3);
    jpg.extend_from_slice(&[1, 0x22, 0, 2, 0x11, 1, 3, 0x11, 1]);
    jpg.extend_from_slice(&[0xFF, 0xD9]);
    let jpg_path = dir.join("photo.jpg");
    fs::write(&jpg_path, &jpg).unwrap();

    // 3. WebP VP8L (640x480 with alpha)
    let mut webp = Vec::new();
    webp.extend_from_slice(b"RIFF");
    webp.extend_from_slice(&20_u32.to_le_bytes());
    webp.extend_from_slice(b"WEBP");
    webp.extend_from_slice(b"VP8L");
    webp.extend_from_slice(&5_u32.to_le_bytes());
    webp.push(0x2F);
    let packed: u32 = (640 - 1) | ((480 - 1) << 14) | (1 << 28);
    webp.extend_from_slice(&packed.to_le_bytes());
    let webp_path = dir.join("sprite.webp");
    fs::write(&webp_path, &webp).unwrap();

    let mut cfg = MetadataRuntimeConfig::default();
    cfg.fields.image.aspect_ratio = true;
    cfg.fields.image.compression = true;
    cfg.fields.image.chroma_subsampling = true;
    cfg.fields.image.exif_camera = true;
    cfg.fields.image.exif_date_taken = true;
    cfg.fields.image.exif_exposure = true;
    cfg.fields.image.exif_orientation = true;

    let Some(MetadataData::Entries(png_rows)) = collect_metadata_full(
        &synthetic_entry(&png_path, "banner.png", false, false),
        false,
        &cfg,
        &mut || false,
    ) else {
        panic!("expected PNG metadata");
    };
    assert_eq!(row_val(&png_rows, "Format"), Some("PNG"));
    assert_eq!(row_val(&png_rows, "Dimensions"), Some("1280 x 720"));
    assert_eq!(row_val(&png_rows, "Aspect"), Some("16:9"));
    assert_eq!(row_val(&png_rows, "Color"), Some("sRGBA"));
    assert_eq!(row_val(&png_rows, "Depth"), Some("8-bit"));
    assert_eq!(row_val(&png_rows, "Compress"), Some("Deflate"));
    assert_eq!(row_val(&png_rows, "Camera"), Some("Sony ILCE-7M4"));

    let Some(MetadataData::Entries(jpg_rows)) = collect_metadata_full(
        &synthetic_entry(&jpg_path, "photo.jpg", false, false),
        false,
        &cfg,
        &mut || false,
    ) else {
        panic!("expected JPEG metadata");
    };
    assert_eq!(row_val(&jpg_rows, "Format"), Some("JPEG"));
    assert_eq!(row_val(&jpg_rows, "Dimensions"), Some("4032 x 3024"));
    assert_eq!(row_val(&jpg_rows, "Color"), Some("YCbCr"));
    assert_eq!(row_val(&jpg_rows, "Sampling"), Some("4:2:0"));
    assert_eq!(row_val(&jpg_rows, "Taken"), Some("2026:12:01 10:20:30"));
    assert_eq!(row_val(&jpg_rows, "Orient"), Some("Rotate 90 CW (6)"));
    assert!(row_val(&jpg_rows, "Exposure").is_some_and(|v| v.contains("35mm") && v.contains("f/2.8") && v.contains("1/250s") && v.contains("ISO 400")));

    let Some(MetadataData::Entries(webp_rows)) = collect_metadata_full(
        &synthetic_entry(&webp_path, "sprite.webp", false, false),
        false,
        &cfg,
        &mut || false,
    ) else {
        panic!("expected WebP metadata");
    };
    assert_eq!(row_val(&webp_rows, "Format"), Some("WebP"));
    assert_eq!(row_val(&webp_rows, "Dimensions"), Some("640 x 480"));
    assert_eq!(row_val(&webp_rows, "Color"), Some("RGBA"));
    assert_eq!(row_val(&webp_rows, "Compress"), Some("Lossless VP8L"));

    let _ = fs::remove_dir_all(&dir);
}

#[cfg(feature = "rich-metadata")]
#[test]
fn pdf_extracts_info_dictionary_xmp_and_encryption_status() {
    let dir = make_temp_dir("pdf");

    // 1. Both Info Dictionary & compressed XMP stream
    let xmp_xml = r#"<x:xmpmeta xmlns:x="adobe:ns:meta/"><rdf:RDF xmlns:rdf="http://www.w3.org/1999/02/22-rdf-syntax-ns#"><rdf:Description xmlns:dc="http://purl.org/dc/elements/1.1/" xmlns:pdf="http://ns.adobe.com/pdf/1.3/" xmlns:xmp="http://ns.adobe.com/xap/1.0/" pdf:Producer="Ghostscript 10" xmp:CreatorTool="LaTeX / hyperref"><dc:title><rdf:Alt><rdf:li>TUI Guide</rdf:li></rdf:Alt></dc:title><dc:subject><rdf:Bag><rdf:li>rust</rdf:li><rdf:li>tui</rdf:li></rdf:Bag></dc:subject></rdf:Description></rdf:RDF></x:xmpmeta>"#;
    let mut enc = ZlibEncoder::new(Vec::new(), Compression::default());
    enc.write_all(xmp_xml.as_bytes()).unwrap();
    let compressed_xmp = enc.finish().unwrap();

    let mut merged_pdf = Vec::new();
    merged_pdf.extend_from_slice(
        b"%PDF-1.7\n\
1 0 obj\n<< /Type /Catalog /Pages 2 0 R >>\nendobj\n\
2 0 obj\n<< /Type /Pages /Count 24 >>\nendobj\n\
3 0 obj\n<< /Title (Fallback Title) /Author (Salem Ben Aissa) /Subject (Systems) >>\nendobj\n\
4 0 obj\n<< /Type /Metadata /Subtype /XML /Filter /FlateDecode >>\nstream\n",
    );
    merged_pdf.extend_from_slice(&compressed_xmp);
    merged_pdf.extend_from_slice(b"\nendstream\nendobj\ntrailer\n<< /Root 1 0 R /Info 3 0 R >>\n%%EOF\n");
    let merged_path = dir.join("merged.pdf");
    fs::write(&merged_path, &merged_pdf).unwrap();

    // 2. Encrypted PDF (UTF-16BE would not even be read when /Encrypt is present)
    let enc_pdf = b"%PDF-2.0\n1 0 obj\n<< /Type /Catalog /Pages 2 0 R >>\nendobj\n2 0 obj\n<< /Type /Pages /Count 5 >>\nendobj\ntrailer\n<< /Root 1 0 R /Encrypt 9 0 R >>\n%%EOF\n";
    let enc_path = dir.join("secret.pdf");
    fs::write(&enc_path, enc_pdf).unwrap();

    let mut cfg = MetadataRuntimeConfig::default();
    cfg.fields.pdf.producer = true;
    cfg.fields.pdf.source = true;

    let Some(MetadataData::Entries(rows)) = collect_metadata_full(
        &synthetic_entry(&merged_path, "merged.pdf", false, false),
        false,
        &cfg,
        &mut || false,
    ) else {
        panic!("expected PDF metadata");
    };
    assert_eq!(row_val(&rows, "Version"), Some("PDF 1.7"));
    assert_eq!(row_val(&rows, "Pages"), Some("24"));
    assert_eq!(row_val(&rows, "Title"), Some("TUI Guide"));
    assert_eq!(row_val(&rows, "Author"), Some("Salem Ben Aissa"));
    assert_eq!(row_val(&rows, "Subject"), Some("Systems"));
    assert_eq!(row_val(&rows, "Keywords"), Some("rust, tui"));
    assert_eq!(row_val(&rows, "Creator"), Some("LaTeX / hyperref"));
    assert_eq!(row_val(&rows, "Producer"), Some("Ghostscript 10"));
    assert_eq!(row_val(&rows, "Security"), Some("None"));
    assert_eq!(row_val(&rows, "Source"), Some("Info + XMP"));

    let Some(MetadataData::Entries(enc_rows)) = collect_metadata_full(
        &synthetic_entry(&enc_path, "secret.pdf", false, false),
        false,
        &cfg,
        &mut || false,
    ) else {
        panic!("expected encrypted PDF metadata");
    };
    assert_eq!(row_val(&enc_rows, "Version"), Some("PDF 2.0"));
    assert_eq!(row_val(&enc_rows, "Pages"), Some("5"));
    assert_eq!(row_val(&enc_rows, "Security"), Some("Encrypted"));
    assert!(enc_rows.iter().any(|r| r.label == "Security" && r.highlight));

    let _ = fs::remove_dir_all(&dir);
}

#[cfg(feature = "rich-metadata")]
fn build_test_zip(entries: &[(&str, &[u8], bool)]) -> Vec<u8> {
    let mut out = Vec::new();
    struct CdRec {
        name: Vec<u8>,
        method: u16,
        comp_len: u32,
        uncomp_len: u32,
        lfh_off: u32,
    }
    let mut cd = Vec::new();

    for &(name, raw, deflate) in entries {
        let lfh_off = out.len() as u32;
        let (method, payload) = if deflate {
            let mut enc = DeflateEncoder::new(Vec::new(), Compression::default());
            enc.write_all(raw).unwrap();
            (8_u16, enc.finish().unwrap())
        } else {
            (0_u16, raw.to_vec())
        };
        let name_bytes = name.as_bytes();
        out.extend_from_slice(&[0x50, 0x4B, 0x03, 0x04]);
        out.extend_from_slice(&20_u16.to_le_bytes());
        out.extend_from_slice(&0_u16.to_le_bytes());
        out.extend_from_slice(&method.to_le_bytes());
        out.extend_from_slice(&0_u32.to_le_bytes()); // time/date
        out.extend_from_slice(&0_u32.to_le_bytes()); // crc
        out.extend_from_slice(&(payload.len() as u32).to_le_bytes());
        out.extend_from_slice(&(raw.len() as u32).to_le_bytes());
        out.extend_from_slice(&(name_bytes.len() as u16).to_le_bytes());
        out.extend_from_slice(&0_u16.to_le_bytes());
        out.extend_from_slice(name_bytes);
        out.extend_from_slice(&payload);

        cd.push(CdRec {
            name: name_bytes.to_vec(),
            method,
            comp_len: payload.len() as u32,
            uncomp_len: raw.len() as u32,
            lfh_off,
        });
    }

    let cd_offset = out.len() as u32;
    for rec in &cd {
        out.extend_from_slice(&[0x50, 0x4B, 0x01, 0x02]);
        out.extend_from_slice(&[20, 0, 20, 0, 0, 0]);
        out.extend_from_slice(&rec.method.to_le_bytes());
        out.extend_from_slice(&0_u32.to_le_bytes());
        out.extend_from_slice(&0_u32.to_le_bytes());
        out.extend_from_slice(&rec.comp_len.to_le_bytes());
        out.extend_from_slice(&rec.uncomp_len.to_le_bytes());
        out.extend_from_slice(&(rec.name.len() as u16).to_le_bytes());
        out.extend_from_slice(&0_u16.to_le_bytes());
        out.extend_from_slice(&0_u16.to_le_bytes());
        out.extend_from_slice(&0_u16.to_le_bytes());
        out.extend_from_slice(&0_u16.to_le_bytes());
        out.extend_from_slice(&0_u32.to_le_bytes());
        out.extend_from_slice(&rec.lfh_off.to_le_bytes());
        out.extend_from_slice(&rec.name);
    }
    let cd_size = (out.len() as u32) - cd_offset;
    let count = cd.len() as u16;
    out.extend_from_slice(&[0x50, 0x4B, 0x05, 0x06, 0, 0, 0, 0]);
    out.extend_from_slice(&count.to_le_bytes());
    out.extend_from_slice(&count.to_le_bytes());
    out.extend_from_slice(&cd_size.to_le_bytes());
    out.extend_from_slice(&cd_offset.to_le_bytes());
    out.extend_from_slice(&0_u16.to_le_bytes());
    out
}

fn make_ole2_dir_entry(name: &str, obj_type: u8, start_sector: u32, size: u64) -> [u8; 128] {
    let mut e = [0_u8; 128];
    let utf16: Vec<u16> = name.encode_utf16().chain(std::iter::once(0)).collect();
    for (i, u) in utf16.iter().take(32).enumerate() {
        e[i * 2..i * 2 + 2].copy_from_slice(&u.to_le_bytes());
    }
    e[64..66].copy_from_slice(&((utf16.len().min(32) * 2) as u16).to_le_bytes());
    e[66] = obj_type;
    e[116..120].copy_from_slice(&start_sector.to_le_bytes());
    e[120..128].copy_from_slice(&size.to_le_bytes());
    e
}

fn build_test_ole2(streams: &[(&str, Vec<u8>)]) -> Vec<u8> {
    // Minimal CFB (512-byte sectors): sector 0 = FAT, sector 1 = Directory (up to 4 entries), sectors 2.. = streams (>=4096 padded so direct FAT reads)
    const FREE: u32 = 0xFFFF_FFFF;
    const END: u32 = 0xFFFF_FFFE;
    const FATSECT: u32 = 0xFFFF_FFFD;

    let mut fat = [FREE; 128];
    fat[0] = FATSECT;
    fat[1] = END;

    let mut dir_sec = vec![0_u8; 512];
    let root = make_ole2_dir_entry("Root Entry", 5, END, 0);
    dir_sec[0..128].copy_from_slice(&root);

    let mut stream_sectors: Vec<Vec<u8>> = Vec::new();
    let mut next_sid = 2_u32;

    for (idx, (name, bytes)) in streams.iter().take(3).enumerate() {
        let start_sid = next_sid;
        let padded_len = bytes.len().max(1).div_ceil(512) * 512;
        let num_secs = padded_len / 512;
        for s in 0..num_secs {
            let chunk_start = s * 512;
            let mut sec = vec![0_u8; 512];
            if chunk_start < bytes.len() {
                let copy_len = (bytes.len() - chunk_start).min(512);
                sec[..copy_len].copy_from_slice(&bytes[chunk_start..chunk_start + copy_len]);
            }
            stream_sectors.push(sec);
            fat[(next_sid as usize) + s] = if s + 1 < num_secs {
                next_sid + (s as u32) + 1
            } else {
                END
            };
        }
        next_sid += num_secs as u32;
        let entry = make_ole2_dir_entry(name, 2, start_sid, bytes.len() as u64);
        let slot = (idx + 1) * 128;
        dir_sec[slot..slot + 128].copy_from_slice(&entry);
    }

    let mut out = vec![0_u8; 512];
    out[0..8].copy_from_slice(&[0xD0, 0xCF, 0x11, 0xE0, 0xA1, 0xB1, 0x1A, 0xE1]);
    out[24..26].copy_from_slice(&0x003E_u16.to_le_bytes());
    out[26..28].copy_from_slice(&0x0003_u16.to_le_bytes());
    out[28..30].copy_from_slice(&0xFFFE_u16.to_le_bytes());
    out[30..32].copy_from_slice(&9_u16.to_le_bytes()); // 512
    out[32..34].copy_from_slice(&6_u16.to_le_bytes()); // 64
    out[44..48].copy_from_slice(&1_u32.to_le_bytes()); // 1 FAT sector
    out[48..52].copy_from_slice(&1_u32.to_le_bytes()); // dir start = sector 1
    out[56..60].copy_from_slice(&0_u32.to_le_bytes()); // mini cutoff = 0 so direct FAT streams
    out[60..64].copy_from_slice(&END.to_le_bytes());
    out[68..72].copy_from_slice(&END.to_le_bytes());
    for i in 0..109 {
        let val = if i == 0 { 0_u32 } else { FREE };
        out[76 + i * 4..80 + i * 4].copy_from_slice(&val.to_le_bytes());
    }

    for word in fat {
        out.extend_from_slice(&word.to_le_bytes());
    }
    out.extend_from_slice(&dir_sec);
    for sec in stream_sectors {
        out.extend_from_slice(&sec);
    }
    out
}

fn make_summary_info_stream() -> Vec<u8> {
    let mut s = vec![0_u8; 48];
    s[24..28].copy_from_slice(&1_u32.to_le_bytes());
    s[44..48].copy_from_slice(&48_u32.to_le_bytes()); // section at 48

    let entries: &[(u32, u32, &[u8])] = &[
        (2, 30, b"Legacy Spec\0"),
        (4, 30, b"Alice\0"),
        (14, 3, &9_i32.to_le_bytes()),
        (15, 3, &1200_i32.to_le_bytes()),
        (18, 30, b"Microsoft Word 97\0"),
    ];
    let header_len = 8 + entries.len() * 8;
    let mut sec = vec![0_u8; header_len];
    sec[4..8].copy_from_slice(&(entries.len() as u32).to_le_bytes());

    let mut payload_buf = Vec::new();
    for (idx, &(pid, vtype, data)) in entries.iter().enumerate() {
        let val_off = header_len + payload_buf.len();
        sec[8 + idx * 8..12 + idx * 8].copy_from_slice(&pid.to_le_bytes());
        sec[12 + idx * 8..16 + idx * 8].copy_from_slice(&(val_off as u32).to_le_bytes());

        payload_buf.extend_from_slice(&vtype.to_le_bytes());
        if vtype == 30 {
            payload_buf.extend_from_slice(&(data.len() as u32).to_le_bytes());
            payload_buf.extend_from_slice(data);
        } else {
            payload_buf.extend_from_slice(data);
        }
    }
    let sec_size = (header_len + payload_buf.len()) as u32;
    sec[0..4].copy_from_slice(&sec_size.to_le_bytes());
    s.extend_from_slice(&sec);
    s.extend_from_slice(&payload_buf);
    s
}

#[cfg(feature = "rich-metadata")]
#[test]
fn document_parsers_handle_docx_odt_and_ole2_doc_and_encryption() {
    let dir = make_temp_dir("docs");

    let docx_bytes = build_test_zip(&[
        (
            "docProps/core.xml",
            br#"<cp:coreProperties xmlns:cp="http://schemas.openxmlformats.org/package/2006/metadata/core-properties" xmlns:dc="http://purl.org/dc/elements/1.1/"><dc:title>LSI Spec</dc:title><dc:creator>Salem Ben Aissa</dc:creator><dc:subject>Metadata</dc:subject><cp:keywords>rust, cli</cp:keywords></cp:coreProperties>"#,
            true,
        ),
        (
            "docProps/app.xml",
            br#"<Properties><Application>LibreOffice 24.8</Application><Pages>6</Pages><Words>1840</Words></Properties>"#,
            false,
        ),
    ]);
    let docx_path = dir.join("spec.docx");
    fs::write(&docx_path, &docx_bytes).unwrap();

    let odt_bytes = build_test_zip(&[
        (
            "meta.xml",
            br#"<office:document-meta xmlns:office="urn:oasis:names:tc:opendocument:xmlns:office:1.0" xmlns:meta="urn:oasis:names:tc:opendocument:xmlns:meta:1.0" xmlns:dc="http://purl.org/dc/elements/1.1/"><office:meta><dc:title>Notes</dc:title><meta:initial-creator>Bob</meta:initial-creator><meta:generator>LibreOffice</meta:generator><meta:keyword>notes</meta:keyword><meta:keyword>tui</meta:keyword><meta:document-statistic meta:page-count="4" meta:word-count="512"/></office:meta></office:document-meta>"#,
            true,
        ),
        (
            "META-INF/manifest.xml",
            br#"<manifest:manifest><manifest:file-entry><manifest:encryption-data/></manifest:file-entry></manifest:manifest>"#,
            true,
        ),
    ]);
    let odt_path = dir.join("notes.odt");
    fs::write(&odt_path, &odt_bytes).unwrap();

    let mut word_doc = vec![0_u8; 32];
    word_doc[10..12].copy_from_slice(&0x0100_u16.to_le_bytes()); // fEncrypted
    let doc_bytes = build_test_ole2(&[
        ("WordDocument", word_doc),
        ("\u{0005}SummaryInformation", make_summary_info_stream()),
    ]);
    let doc_path = dir.join("legacy.doc");
    fs::write(&doc_path, &doc_bytes).unwrap();

    let enc_ooxml = build_test_ole2(&[("EncryptionInfo", vec![1, 0]), ("EncryptedPackage", vec![2, 0])]);
    let enc_docx_path = dir.join("locked.docx");
    fs::write(&enc_docx_path, &enc_ooxml).unwrap();

    let cfg = MetadataRuntimeConfig::default();

    let Some(MetadataData::Entries(docx_rows)) = collect_metadata_full(
        &synthetic_entry(&docx_path, "spec.docx", false, false),
        false,
        &cfg,
        &mut || false,
    ) else {
        panic!("expected DOCX metadata");
    };
    assert_eq!(row_val(&docx_rows, "Title"), Some("LSI Spec"));
    assert_eq!(row_val(&docx_rows, "Author"), Some("Salem Ben Aissa"));
    assert_eq!(row_val(&docx_rows, "Creator"), Some("LibreOffice 24.8"));
    assert_eq!(row_val(&docx_rows, "Pages"), Some("6"));
    assert_eq!(row_val(&docx_rows, "Words"), Some("1,840"));
    assert_eq!(row_val(&docx_rows, "Security"), Some("None"));

    let Some(MetadataData::Entries(odt_rows)) = collect_metadata_full(
        &synthetic_entry(&odt_path, "notes.odt", false, false),
        false,
        &cfg,
        &mut || false,
    ) else {
        panic!("expected ODT metadata");
    };
    assert_eq!(row_val(&odt_rows, "Title"), Some("Notes"));
    assert_eq!(row_val(&odt_rows, "Author"), Some("Bob"));
    assert_eq!(row_val(&odt_rows, "Keywords"), Some("notes, tui"));
    assert_eq!(row_val(&odt_rows, "Pages"), Some("4"));
    assert_eq!(row_val(&odt_rows, "Words"), Some("512"));
    assert_eq!(row_val(&odt_rows, "Security"), Some("Encrypted (ODF)"));

    let Some(MetadataData::Entries(doc_rows)) = collect_metadata_full(
        &synthetic_entry(&doc_path, "legacy.doc", false, false),
        false,
        &cfg,
        &mut || false,
    ) else {
        panic!("expected DOC metadata");
    };
    assert_eq!(row_val(&doc_rows, "Title"), Some("Legacy Spec"));
    assert_eq!(row_val(&doc_rows, "Author"), Some("Alice"));
    assert_eq!(row_val(&doc_rows, "Pages"), Some("9"));
    assert_eq!(row_val(&doc_rows, "Words"), Some("1,200"));
    assert_eq!(row_val(&doc_rows, "Security"), Some("Encrypted (Password Required)"));

    let Some(MetadataData::Entries(enc_docx_rows)) = collect_metadata_full(
        &synthetic_entry(&enc_docx_path, "locked.docx", false, false),
        false,
        &cfg,
        &mut || false,
    ) else {
        panic!("expected encrypted OOXML metadata");
    };
    assert_eq!(row_val(&enc_docx_rows, "Security"), Some("Encrypted (OOXML)"));

    let _ = fs::remove_dir_all(&dir);
}

#[test]
fn metadata_worker_counts_directory_items_and_caches_results() {
    let dir = make_temp_dir("worker");
    let sub = dir.join("folder");
    fs::create_dir_all(sub.join("inner")).unwrap();
    fs::write(sub.join("a.txt"), "1").unwrap();
    fs::write(sub.join(".hidden"), "2").unwrap();

    let worker = MetadataWorker::spawn();
    let entry = synthetic_entry(&sub, "folder", true, false);
    worker.send_request(MetadataRequest {
        req_id: 7,
        entry,
        show_hidden: false,
        config: MetadataRuntimeConfig::default(),
    });

    let deadline = std::time::Instant::now() + Duration::from_secs(2);
    let mut received = None;
    while std::time::Instant::now() < deadline {
        if let Ok(resp) = worker.try_recv() {
            received = Some(resp);
            break;
        }
        std::thread::sleep(Duration::from_millis(5));
    }
    let resp = received.expect("worker response");
    assert_eq!(resp.req_id, 7);
    let MetadataData::Entries(rows) = resp.data else {
        panic!("expected directory metadata entries");
    };
    assert_eq!(row_val(&rows, "Type"), Some("Directory"));
    assert_eq!(row_val(&rows, "Items"), Some("1 file, 1 folder"));

    let _ = fs::remove_dir_all(&dir);
}

#[cfg(feature = "rich-metadata")]
#[test]
fn pdf_unclosed_objects_do_not_stall_and_long_lines_are_bounded() {
    let dir = make_temp_dir("pdf-dos");
    let pdf_path = dir.join("unclosed.pdf");
    let mut bytes = b"%PDF-1.7\n".to_vec();
    for i in 1..=2000 {
        writeln!(bytes, "{i} 0 obj\n<< /Dummy {i} >>").unwrap();
    }
    fs::write(&pdf_path, &bytes).unwrap();

    let started = std::time::Instant::now();
    let meta = pdf::read_pdf_metadata(&pdf_path, 1024 * 1024).expect("valid PDF header");
    assert!(
        started.elapsed() < Duration::from_secs(1),
        "PDF parser took too long: {:?}",
        started.elapsed()
    );
    assert_eq!(meta.version.as_deref(), Some("1.7"));

    let _ = fs::remove_dir_all(&dir);
}

#[cfg(feature = "rich-metadata")]
#[test]
fn pdf_objstm_rejects_backwards_and_overlapping_offsets() {
    let dir = make_temp_dir("pdf-objstm");
    let pdf_path = dir.join("overlap.pdf");

    // /ObjStm declaring overlapping / non-monotonic offsets pointing to identical data.
    let header = b"10 0 11 0 12 0 ";
    let payload = b"<< /Type /Pages /Count 7 >>";
    let mut stm = Vec::new();
    stm.extend_from_slice(header);
    stm.extend_from_slice(payload);

    let mut enc = ZlibEncoder::new(Vec::new(), Compression::default());
    enc.write_all(&stm).unwrap();
    let compressed = enc.finish().unwrap();

    let mut pdf = Vec::new();
    pdf.extend_from_slice(b"%PDF-1.5\n1 0 obj\n<< /Type /ObjStm /N 3 /First ");
    pdf.extend_from_slice(header.len().to_string().as_bytes());
    pdf.extend_from_slice(b" /Filter /FlateDecode >>\nstream\n");
    pdf.extend_from_slice(&compressed);
    pdf.extend_from_slice(b"\nendstream\nendobj\n");
    // Also add non-monotonic pairs (off 10 then off 0)
    let bad_header = b"20 10 21 0 ";
    let mut bad_stm = Vec::new();
    bad_stm.extend_from_slice(bad_header);
    bad_stm.extend_from_slice(b"<< /Type /Pages /Count 99 >>");
    let mut enc2 = ZlibEncoder::new(Vec::new(), Compression::default());
    enc2.write_all(&bad_stm).unwrap();
    let compressed2 = enc2.finish().unwrap();
    pdf.extend_from_slice(b"2 0 obj\n<< /Type /ObjStm /N 2 /First ");
    pdf.extend_from_slice(bad_header.len().to_string().as_bytes());
    pdf.extend_from_slice(b" /Filter /FlateDecode >>\nstream\n");
    pdf.extend_from_slice(&compressed2);
    pdf.extend_from_slice(b"\nendstream\nendobj\n%%EOF\n");

    fs::write(&pdf_path, &pdf).unwrap();
    let meta = pdf::read_pdf_metadata(&pdf_path, 1024 * 1024).expect("PDF parsed");
    // Monotonic 0..0 (empty for 10, 11) + payload for 12 -> Count 7 from obj 12,
    // while backwards off 10 -> 0 in obj 2 is rejected so Count 99 is NOT used.
    assert_eq!(meta.page_count, Some(7));

    let _ = fs::remove_dir_all(&dir);
}

#[test]
fn ole2_v4_4096_sector_and_cyclic_difat_are_safe() {
    let dir = make_temp_dir("ole2-v4");
    const END: u32 = 0xFFFF_FFFE;
    const FREE: u32 = 0xFFFF_FFFF;
    const SEC: usize = 4096;

    // Build a valid OLE2 v4 (4096-byte sector) container:
    // header (4096B) + sec 0 FAT (4096B) + sec 1 Dir (4096B) + sec 2 SummaryInformation (4096B)
    let mut fat = vec![FREE; SEC / 4];
    fat[0] = 0xFFFF_FFFD; // FATSECT
    fat[1] = END;
    fat[2] = END;

    let mut dir_sec = vec![0_u8; SEC];
    dir_sec[..128].copy_from_slice(&make_ole2_dir_entry("Root Entry", 5, END, 0));
    let summary = make_summary_info_stream();
    dir_sec[128..256].copy_from_slice(&make_ole2_dir_entry(
        "\u{0005}SummaryInformation",
        2,
        2,
        summary.len() as u64,
    ));

    let mut summary_sec = vec![0_u8; SEC];
    summary_sec[..summary.len()].copy_from_slice(&summary);

    let mut v4 = vec![0_u8; SEC];
    v4[0..8].copy_from_slice(&[0xD0, 0xCF, 0x11, 0xE0, 0xA1, 0xB1, 0x1A, 0xE1]);
    v4[24..26].copy_from_slice(&0x003E_u16.to_le_bytes());
    v4[26..28].copy_from_slice(&0x0004_u16.to_le_bytes()); // version 4
    v4[28..30].copy_from_slice(&0xFFFE_u16.to_le_bytes());
    v4[30..32].copy_from_slice(&12_u16.to_le_bytes()); // 4096B sectors
    v4[32..34].copy_from_slice(&6_u16.to_le_bytes());
    v4[44..48].copy_from_slice(&1_u32.to_le_bytes());
    v4[48..52].copy_from_slice(&1_u32.to_le_bytes()); // dir start = sector 1
    v4[56..60].copy_from_slice(&0_u32.to_le_bytes());
    v4[60..64].copy_from_slice(&END.to_le_bytes());
    v4[68..72].copy_from_slice(&END.to_le_bytes());
    for i in 0..109 {
        let val = if i == 0 { 0_u32 } else { FREE };
        v4[76 + i * 4..80 + i * 4].copy_from_slice(&val.to_le_bytes());
    }
    for word in &fat {
        v4.extend_from_slice(&word.to_le_bytes());
    }
    v4.extend_from_slice(&dir_sec);
    v4.extend_from_slice(&summary_sec);

    let v4_path = dir.join("v4.doc");
    fs::write(&v4_path, &v4).unwrap();
    let meta = document::read_document_metadata(&v4_path, DocumentFormat::Doc, 1024 * 1024)
        .expect("v4 OLE2 should parse");
    assert_eq!(meta.title.as_deref(), Some("Legacy Spec"));
    assert_eq!(meta.author.as_deref(), Some("Alice"));

    // Corrupt header with self-referencing cyclic DIFAT chain & excessive difat_count.
    let mut cyclic = vec![0_u8; 4096];
    cyclic[0..8].copy_from_slice(&[0xD0, 0xCF, 0x11, 0xE0, 0xA1, 0xB1, 0x1A, 0xE1]);
    cyclic[30..32].copy_from_slice(&9_u16.to_le_bytes()); // 512B
    cyclic[32..34].copy_from_slice(&6_u16.to_le_bytes());
    cyclic[48..52].copy_from_slice(&0_u32.to_le_bytes());
    cyclic[68..72].copy_from_slice(&0_u32.to_le_bytes()); // difat_start = sector 0
    cyclic[72..76].copy_from_slice(&128_u32.to_le_bytes());
    // Sector 0 points next DIFAT back to itself (0) and references sector 0 repeatedly
    let sec0_off = 512;
    for chunk in cyclic[sec0_off..sec0_off + 512].chunks_exact_mut(4) {
        chunk.copy_from_slice(&0_u32.to_le_bytes());
    }
    let cyclic_path = dir.join("cyclic.doc");
    fs::write(&cyclic_path, &cyclic).unwrap();
    // Should terminate promptly without large allocation or hang.
    let _ = document::read_document_metadata(&cyclic_path, DocumentFormat::Doc, 1024 * 1024);

    let _ = fs::remove_dir_all(&dir);
}

#[test]
fn jpeg_long_ff_padding_respects_scan_cap() {
    let dir = make_temp_dir("jpeg-ff");
    let jpg_path = dir.join("flood.jpg");
    let mut data = vec![0xFF_u8; 300 * 1024];
    data[0] = 0xFF;
    data[1] = 0xD8;
    fs::write(&jpg_path, &data).unwrap();

    assert!(image::read_image_header(&jpg_path).is_none());
    assert!(image::read_image_exif(&jpg_path).is_none());

    let _ = fs::remove_dir_all(&dir);
}

#[cfg(unix)]
#[test]
fn special_file_fifo_is_classified_as_binary_and_non_blocking() {
    let dir = make_temp_dir("fifo-meta");
    let fifo = dir.join("named.pdf");
    let c_path = std::ffi::CString::new(fifo.as_os_str().as_encoded_bytes()).unwrap();
    // SAFETY: `c_path` is valid NUL-terminated path inside an existing directory.
    let rc = unsafe { libc::mkfifo(c_path.as_ptr(), 0o600) };
    assert_eq!(rc, 0);

    let entry = synthetic_entry(&fifo, "named.pdf", false, false);
    let cfg = MetadataRuntimeConfig::default();
    assert_eq!(classify_entry(&entry, &cfg.fields), FileKind::Binary);
    let res = collect_metadata_full(&entry, false, &cfg, &mut || false);
    assert!(matches!(res, Some(MetadataData::Entries(_))));

    let _ = fs::remove_dir_all(&dir);
}

#[cfg(feature = "rich-metadata")]
#[test]
fn pdf_key_delimiters_ignore_prefix_keys_and_partial_token_names() {
    let dir = make_temp_dir("pdf-delim");
    let pdf_path = dir.join("delim.pdf");
    let pdf = b"%PDF-1.6\n\
1 0 obj\n\
<< /TitleFont (IgnoredFont) /Title (Real Title) >>\n\
endobj\n\
trailer\n\
<< /Info 1 0 R >>\n\
%%EOF\n";
    fs::write(&pdf_path, pdf).unwrap();

    let meta = pdf::read_pdf_metadata(&pdf_path, 1024 * 1024).expect("PDF parsed");
    assert_eq!(meta.title.as_deref(), Some("Real Title"));

    let _ = fs::remove_dir_all(&dir);
}

#[test]
fn ole2_cyclic_fat_chain_terminates_without_duplicating_sectors() {
    let dir = make_temp_dir("ole2-fat-cycle");
    const END: u32 = 0xFFFF_FFFE;
    const FREE: u32 = 0xFFFF_FFFF;

    // 512-byte sectors: sec 0 = FAT, sec 1 = Dir, sec 2 & 3 = cyclic WordDocument chain (2 -> 3 -> 2)
    let mut fat = vec![FREE; 128];
    fat[0] = 0xFFFF_FFFD;
    fat[1] = END;
    fat[2] = 3;
    fat[3] = 2;

    let mut dir_sec = vec![0_u8; 512];
    dir_sec[..128].copy_from_slice(&make_ole2_dir_entry("Root Entry", 5, END, 0));
    dir_sec[128..256].copy_from_slice(&make_ole2_dir_entry(
        "WordDocument",
        2,
        2,
        64 * 1024, // claims 64 KiB, but cycle only has 2 unique sectors (1024 bytes)
    ));

    let mut out = vec![0_u8; 512];
    out[0..8].copy_from_slice(&[0xD0, 0xCF, 0x11, 0xE0, 0xA1, 0xB1, 0x1A, 0xE1]);
    out[30..32].copy_from_slice(&9_u16.to_le_bytes());
    out[32..34].copy_from_slice(&6_u16.to_le_bytes());
    out[44..48].copy_from_slice(&1_u32.to_le_bytes());
    out[48..52].copy_from_slice(&1_u32.to_le_bytes());
    out[56..60].copy_from_slice(&0_u32.to_le_bytes());
    out[60..64].copy_from_slice(&END.to_le_bytes());
    out[68..72].copy_from_slice(&END.to_le_bytes());
    for i in 0..109 {
        let val = if i == 0 { 0_u32 } else { FREE };
        out[76 + i * 4..80 + i * 4].copy_from_slice(&val.to_le_bytes());
    }
    for word in fat {
        out.extend_from_slice(&word.to_le_bytes());
    }
    out.extend_from_slice(&dir_sec);
    out.extend_from_slice(&vec![0x11_u8; 512]); // sec 2
    out.extend_from_slice(&vec![0x22_u8; 512]); // sec 3

    let cyc_path = dir.join("cycle.doc");
    fs::write(&cyc_path, &out).unwrap();
    let meta = document::read_document_metadata(&cyc_path, DocumentFormat::Doc, 1024 * 1024)
        .expect("cyclic FAT terminates cleanly");
    assert_eq!(meta.security, "Encrypted (Password Required)");

    let _ = fs::remove_dir_all(&dir);
}
