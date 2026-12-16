pub mod config;
mod document;
mod image;
mod pdf;
#[cfg(test)]
mod tests;

use std::fs;
use std::io::Read;
use std::num::NonZeroUsize;
#[cfg(unix)]
use std::os::unix::fs::MetadataExt;
use std::path::{Path, PathBuf};
use std::sync::mpsc::{self, Receiver, RecvTimeoutError, Sender};
use std::thread::{self, JoinHandle};
use std::time::{Duration, SystemTime};

use lru::LruCache;

pub use config::{
    MetadataConfig, MetadataDocumentConfig, MetadataImageConfig, MetadataPdfConfig,
    MetadataRuntimeConfig, MetadataSymlinkConfig, MetadataTextConfig, MetadataVideoConfig,
};

use crate::fs_entry::{format_permissions, format_size, FileEntry};
use crate::video_preview::{
    format_bitrate, is_ambiguous_video_extension, is_video_extension, looks_like_mpeg_ts_video,
    probe_video_metadata, VideoToolPaths,
};

const TEXT_SCAN_CAP_BYTES: usize = 256 * 1024;
const METADATA_CACHE_CAP: usize = 32;

/// Supported office / OpenDocument formats for metadata extraction.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum DocumentFormat {
    Doc,
    Docx,
    Odt,
}

impl DocumentFormat {
    /// Human-readable file type label for the metadata pane.
    pub const fn label(self) -> &'static str {
        match self {
            Self::Doc => "Word Document (DOC)",
            Self::Docx => "Word Document (DOCX)",
            Self::Odt => "OpenDocument Text (ODT)",
        }
    }
}

/// High-level classification driving type-aware metadata collection.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum FileKind {
    Directory,
    Symlink,
    Image,
    Video,
    Pdf,
    Document(DocumentFormat),
    Text,
    Binary,
}

/// A single key-value row displayed inside the metadata pane.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct MetadataRow {
    pub label: &'static str,
    pub value: String,
    pub highlight: bool,
}

impl MetadataRow {
    fn plain(label: &'static str, value: impl Into<String>) -> Self {
        Self {
            label,
            value: value.into(),
            highlight: false,
        }
    }

    fn alert(label: &'static str, value: impl Into<String>) -> Self {
        Self {
            label,
            value: value.into(),
            highlight: true,
        }
    }
}

/// Rendered or in-flight metadata payload for the highlighted entry.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub enum MetadataData {
    #[default]
    Empty,
    Loading(Vec<MetadataRow>),
    Entries(Vec<MetadataRow>),
    #[allow(dead_code)]
    Error(String),
}

/// Request sent from the UI thread to `MetadataWorker`.
#[derive(Debug, Clone)]
pub struct MetadataRequest {
    pub req_id: u64,
    pub entry: FileEntry,
    pub show_hidden: bool,
    pub config: MetadataRuntimeConfig,
}

/// Result returned by `MetadataWorker` for `req_id` and `path`.
#[derive(Debug, Clone)]
pub struct MetadataResponse {
    pub req_id: u64,
    pub path: PathBuf,
    pub data: MetadataData,
}

#[derive(Debug, Clone, PartialEq, Eq, Hash)]
struct CacheKey {
    path: PathBuf,
    modified: Option<SystemTime>,
    size: u64,
    show_hidden: bool,
    config: MetadataRuntimeConfig,
}

enum WorkerCommand {
    Request(Box<MetadataRequest>),
    ClearCache,
    Shutdown,
}

/// Background worker thread with LRU cache for non-blocking Tier 2 metadata extraction.
pub struct MetadataWorker {
    tx: Sender<WorkerCommand>,
    rx: Receiver<MetadataResponse>,
    handle: Option<JoinHandle<()>>,
}

impl MetadataWorker {
    /// Spawns the `"lsi-metadata"` worker thread.
    pub fn spawn() -> Self {
        let (cmd_tx, cmd_rx) = mpsc::channel::<WorkerCommand>();
        let (resp_tx, resp_rx) = mpsc::channel::<MetadataResponse>();
        let handle = thread::Builder::new()
            .name("lsi-metadata".to_string())
            .spawn(move || worker_loop(cmd_rx, resp_tx))
            .expect("failed to spawn metadata worker thread");

        Self {
            tx: cmd_tx,
            rx: resp_rx,
            handle: Some(handle),
        }
    }

    /// Sends a metadata request to the worker thread.
    pub fn send_request(&self, req: MetadataRequest) {
        let _ = self.tx.send(WorkerCommand::Request(Box::new(req)));
    }

    /// Drops cached metadata entries (e.g. after directory mutation or refresh).
    pub fn clear_cache(&self) {
        let _ = self.tx.send(WorkerCommand::ClearCache);
    }

    /// Non-blocking poll for completed metadata responses.
    pub fn try_recv(&self) -> Result<MetadataResponse, mpsc::TryRecvError> {
        self.rx.try_recv()
    }
}

impl Drop for MetadataWorker {
    fn drop(&mut self) {
        let _ = self.tx.send(WorkerCommand::Shutdown);
        if let Some(handle) = self.handle.take() {
            let _ = handle.join();
        }
    }
}

fn worker_loop(cmd_rx: Receiver<WorkerCommand>, resp_tx: Sender<MetadataResponse>) {
    let mut cache: LruCache<CacheKey, MetadataData> =
        LruCache::new(NonZeroUsize::new(METADATA_CACHE_CAP).expect("non-zero cache capacity"));
    let mut queued: Option<MetadataRequest> = None;

    loop {
        let first = match queued.take() {
            Some(req) => WorkerCommand::Request(Box::new(req)),
            None => match cmd_rx.recv() {
                Ok(cmd) => cmd,
                Err(_) => break,
            },
        };

        let mut latest_req: Option<MetadataRequest> = None;
        let mut handle_cmd = |cmd: WorkerCommand| -> bool {
            match cmd {
                WorkerCommand::Request(req) => {
                    latest_req = Some(*req);
                    true
                }
                WorkerCommand::ClearCache => {
                    cache.clear();
                    true
                }
                WorkerCommand::Shutdown => false,
            }
        };

        if !handle_cmd(first) {
            break;
        }
        while let Ok(cmd) = cmd_rx.try_recv() {
            if !handle_cmd(cmd) {
                return;
            }
        }

        let Some(req) = latest_req else {
            continue;
        };

        // Brief coalesce pause so rapid j/k repeats skip intermediate files.
        match cmd_rx.recv_timeout(Duration::from_millis(12)) {
            Ok(WorkerCommand::Request(newer)) => {
                queued = Some(*newer);
                continue;
            }
            Ok(WorkerCommand::ClearCache) => {
                cache.clear();
                queued = Some(req);
                continue;
            }
            Ok(WorkerCommand::Shutdown) => break,
            Err(RecvTimeoutError::Timeout) => {}
            Err(RecvTimeoutError::Disconnected) => break,
        }

        let key = CacheKey {
            path: req.entry.path.clone(),
            modified: req.entry.modified,
            size: req.entry.size,
            show_hidden: req.show_hidden,
            config: req.config.clone(),
        };

        if let Some(cached) = cache.get(&key) {
            let _ = resp_tx.send(MetadataResponse {
                req_id: req.req_id,
                path: req.entry.path,
                data: cached.clone(),
            });
            continue;
        }

        let mut cancelled_by_new_cmd = false;
        let mut shutdown = false;
        let mut is_cancelled = || -> bool {
            while let Ok(cmd) = cmd_rx.try_recv() {
                match cmd {
                    WorkerCommand::Request(newer) => {
                        queued = Some(*newer);
                        cancelled_by_new_cmd = true;
                        return true;
                    }
                    WorkerCommand::ClearCache => cache.clear(),
                    WorkerCommand::Shutdown => {
                        shutdown = true;
                        return true;
                    }
                }
            }
            false
        };

        let built = collect_metadata_full(
            &req.entry,
            req.show_hidden,
            &req.config,
            &mut is_cancelled,
        );

        if shutdown {
            break;
        }
        if cancelled_by_new_cmd {
            continue;
        }
        let Some(data) = built else {
            continue;
        };

        cache.put(key, data.clone());
        let _ = resp_tx.send(MetadataResponse {
            req_id: req.req_id,
            path: req.entry.path,
            data,
        });
    }
}

/// Classifies `entry` using cached attributes and, when needed, a minimal 1 KiB signature probe.
pub fn classify_entry(entry: &FileEntry, cfg: &MetadataConfig) -> FileKind {
    if entry.is_symlink {
        return FileKind::Symlink;
    }
    if entry.is_dir {
        return FileKind::Directory;
    }
    if fs::metadata(&entry.path).is_ok_and(|meta| !meta.is_file()) {
        return FileKind::Binary;
    }

    let ext = entry.extension.to_ascii_lowercase();
    if is_metadata_image_extension(&ext) {
        return FileKind::Image;
    }
    if ext == "pdf" {
        return FileKind::Pdf;
    }
    match ext.as_str() {
        "doc" => return FileKind::Document(DocumentFormat::Doc),
        "docx" => return FileKind::Document(DocumentFormat::Docx),
        "odt" => return FileKind::Document(DocumentFormat::Odt),
        _ => {}
    }

    if is_video_extension(&ext) {
        if is_ambiguous_video_extension(&ext) && !looks_like_mpeg_ts_video(&entry.path) {
            return FileKind::Text;
        }
        return FileKind::Video;
    }

    if (cfg.show_type || cfg.text.any_enabled()) && looks_like_text(&entry.path) {
        return FileKind::Text;
    }

    FileKind::Binary
}

/// Returns `true` when any enabled field for `kind` requires Tier 2 background extraction.
pub const fn needs_async_collection(kind: FileKind, cfg: &MetadataConfig) -> bool {
    match kind {
        FileKind::Directory => cfg.directory.item_count,
        FileKind::Image => cfg.image.any_exif_enabled(),
        FileKind::Pdf => cfg.pdf.any_enabled(),
        FileKind::Document(_) => cfg.document.any_enabled(),
        FileKind::Video => cfg.video.any_enabled(),
        FileKind::Symlink | FileKind::Text | FileKind::Binary => false,
    }
}

/// Collects fast synchronous Tier 1 metadata rows for `entry`.
pub fn collect_tier1_metadata(entry: &FileEntry, cfg: &MetadataConfig) -> (FileKind, Vec<MetadataRow>) {
    let kind = classify_entry(entry, cfg);
    let mut rows = Vec::with_capacity(12);

    append_common_leading_rows(entry, kind, cfg, &mut rows);

    match kind {
        FileKind::Symlink => append_symlink_rows(entry, &cfg.symlink, &mut rows),
        FileKind::Text => append_text_rows(entry, &cfg.text, &mut rows),
        FileKind::Image if cfg.image.any_header_enabled() => {
            append_image_header_rows(entry, &cfg.image, &mut rows);
        }
        FileKind::Directory
        | FileKind::Image
        | FileKind::Video
        | FileKind::Pdf
        | FileKind::Document(_)
        | FileKind::Binary => {}
    }

    append_common_trailing_rows(entry, cfg, &mut rows);
    (kind, rows)
}

/// Collects complete Tier 1 + Tier 2 metadata for `entry`, returning `None` if cancelled.
pub fn collect_metadata_full(
    entry: &FileEntry,
    show_hidden: bool,
    runtime_cfg: &MetadataRuntimeConfig,
    is_cancelled: &mut dyn FnMut() -> bool,
) -> Option<MetadataData> {
    let cfg = &runtime_cfg.fields;
    let kind = classify_entry(entry, cfg);
    let mut rows = Vec::with_capacity(16);

    append_common_leading_rows(entry, kind, cfg, &mut rows);

    match kind {
        FileKind::Directory if cfg.directory.item_count => {
            let count_text = count_directory_items(&entry.path, show_hidden, is_cancelled)?;
            rows.push(MetadataRow::plain("Items", count_text));
        }
        FileKind::Symlink => append_symlink_rows(entry, &cfg.symlink, &mut rows),
        FileKind::Text => append_text_rows(entry, &cfg.text, &mut rows),
        FileKind::Image => {
            if cfg.image.any_header_enabled() {
                append_image_header_rows(entry, &cfg.image, &mut rows);
            }
            if cfg.image.any_exif_enabled() {
                append_exif_rows(entry, &cfg.image, &mut rows);
            }
        }
        FileKind::Pdf if cfg.pdf.any_enabled() => {
            if !append_pdf_rows(
                entry,
                &cfg.pdf,
                runtime_cfg.max_file_bytes,
                is_cancelled,
                &mut rows,
            ) {
                return None;
            }
        }
        FileKind::Document(fmt) if cfg.document.any_enabled() => {
            append_document_rows(entry, fmt, &cfg.document, runtime_cfg.max_file_bytes, &mut rows);
        }
        FileKind::Video if cfg.video.any_enabled() => {
            if !append_video_rows(entry, &cfg.video, is_cancelled, &mut rows) {
                return None;
            }
        }
        FileKind::Directory
        | FileKind::Pdf
        | FileKind::Document(_)
        | FileKind::Video
        | FileKind::Binary => {}
    }

    if is_cancelled() {
        return None;
    }

    append_common_trailing_rows(entry, cfg, &mut rows);
    Some(MetadataData::Entries(rows))
}

fn append_common_leading_rows(
    entry: &FileEntry,
    kind: FileKind,
    cfg: &MetadataConfig,
    rows: &mut Vec<MetadataRow>,
) {
    if cfg.show_type {
        rows.push(MetadataRow::plain("Type", describe_file_type(entry, kind)));
    }
    if cfg.size && !entry.is_dir {
        let (num, unit) = format_size(entry.size, false);
        rows.push(MetadataRow::plain(
            "Size",
            format!("{num} {unit} ({} B)", entry.size),
        ));
    }
}

fn append_common_trailing_rows(
    entry: &FileEntry,
    cfg: &MetadataConfig,
    rows: &mut Vec<MetadataRow>,
) {
    if cfg.permissions || (cfg!(unix) && cfg.octal_permissions) {
        let perm_str = format_permissions(entry.mode, entry.is_dir, entry.is_symlink);
        #[cfg(unix)]
        let value = if cfg.permissions && cfg.octal_permissions {
            format!("{perm_str} ({:04o})", entry.mode & 0o7777)
        } else if cfg.octal_permissions {
            format!("{:04o}", entry.mode & 0o7777)
        } else {
            perm_str
        };
        #[cfg(not(unix))]
        let value = perm_str;
        rows.push(MetadataRow::plain("Perms", value));
    }

    if cfg.owner {
        rows.push(MetadataRow::plain(
            "Owner",
            format!("{}:{}", entry.owner, entry.group),
        ));
    }

    if cfg.modified {
        rows.push(MetadataRow::plain(
            "Modified",
            format_explicit_time(entry.modified),
        ));
    }

    if cfg.needs_extra_lstat() {
        if let Ok(meta) = fs::symlink_metadata(&entry.path) {
            if cfg.created {
                rows.push(MetadataRow::plain(
                    "Created",
                    format_explicit_time(meta.created().ok()),
                ));
            }
            if cfg.accessed {
                rows.push(MetadataRow::plain(
                    "Accessed",
                    format_explicit_time(meta.accessed().ok()),
                ));
            }
            #[cfg(unix)]
            {
                if cfg.inode {
                    rows.push(MetadataRow::plain("Inode", meta.ino().to_string()));
                }
                if cfg.hard_links {
                    rows.push(MetadataRow::plain("Links", meta.nlink().to_string()));
                }
            }
        }
    }

    if cfg.full_path {
        rows.push(MetadataRow::plain("Path", entry.path.display().to_string()));
    }
}

fn append_symlink_rows(
    entry: &FileEntry,
    cfg: &MetadataSymlinkConfig,
    rows: &mut Vec<MetadataRow>,
) {
    if cfg.target {
        let target = entry
            .symlink_target
            .as_ref()
            .map_or_else(|| "-".to_string(), |p| p.display().to_string());
        rows.push(MetadataRow::plain("Target", target));
    }
    if cfg.target_status {
        if entry.symlink_broken {
            rows.push(MetadataRow::alert("Status", "Broken"));
        } else {
            let status = match fs::metadata(&entry.path) {
                Ok(meta) if meta.is_dir() => "Valid (directory)",
                Ok(_) => "Valid (file)",
                Err(_) => "Valid",
            };
            rows.push(MetadataRow::plain("Status", status));
        }
    }
}

fn append_text_rows(entry: &FileEntry, cfg: &MetadataTextConfig, rows: &mut Vec<MetadataRow>) {
    if !cfg.any_enabled() {
        return;
    }
    let Ok(file) = crate::fs_ops::open_regular_file(&entry.path) else {
        return;
    };
    let mut buf = Vec::new();
    if file
        .take((TEXT_SCAN_CAP_BYTES + 1) as u64)
        .read_to_end(&mut buf)
        .is_err()
    {
        return;
    }

    let truncated = buf.len() > TEXT_SCAN_CAP_BYTES;
    if truncated {
        buf.truncate(TEXT_SCAN_CAP_BYTES);
    }

    let mut lf_count = 0_usize;
    let mut crlf_count = 0_usize;
    for (idx, &b) in buf.iter().enumerate() {
        if b == b'\n' {
            if idx > 0 && buf[idx - 1] == b'\r' {
                crlf_count += 1;
            } else {
                lf_count += 1;
            }
        }
    }
    let total_newlines = lf_count + crlf_count;
    let line_count = if buf.is_empty() {
        0
    } else if buf.last() == Some(&b'\n') {
        total_newlines
    } else {
        total_newlines + 1
    };

    let endings = match (lf_count > 0, crlf_count > 0) {
        (true, false) => Some("LF"),
        (false, true) => Some("CRLF"),
        (true, true) => Some("Mixed"),
        (false, false) => None,
    };

    if cfg.line_count && cfg.line_endings {
        let mut val = if truncated {
            format!("> {} (256+ KiB)", format_with_commas(line_count))
        } else {
            format_with_commas(line_count)
        };
        if let Some(e) = endings {
            val.push_str(&format!(" ({e})"));
        }
        rows.push(MetadataRow::plain("Lines", val));
    } else if cfg.line_count {
        let val = if truncated {
            format!("> {} (256+ KiB)", format_with_commas(line_count))
        } else {
            format_with_commas(line_count)
        };
        rows.push(MetadataRow::plain("Lines", val));
    } else if cfg.line_endings {
        if let Some(e) = endings {
            rows.push(MetadataRow::plain("Endings", e));
        }
    }
}

fn append_image_header_rows(
    entry: &FileEntry,
    cfg: &MetadataImageConfig,
    rows: &mut Vec<MetadataRow>,
) {
    let Some(info) = image::read_image_header(&entry.path) else {
        return;
    };
    if cfg.format {
        rows.push(MetadataRow::plain("Format", info.format));
    }
    if cfg.dimensions {
        rows.push(MetadataRow::plain(
            "Dimensions",
            format!("{} x {}", info.width, info.height),
        ));
    }
    if cfg.aspect_ratio {
        rows.push(MetadataRow::plain(
            "Aspect",
            image::format_aspect_ratio(info.width, info.height),
        ));
    }
    if cfg.color_space {
        if let Some(cs) = info.color_space {
            rows.push(MetadataRow::plain("Color", cs));
        }
    }
    if cfg.bit_depth {
        if let Some(bd) = info.bit_depth {
            rows.push(MetadataRow::plain("Depth", bd));
        }
    }
    if cfg.compression {
        if let Some(comp) = info.compression {
            rows.push(MetadataRow::plain("Compress", comp));
        }
    }
    if cfg.chroma_subsampling {
        if let Some(sub) = info.chroma_subsampling {
            rows.push(MetadataRow::plain("Sampling", sub));
        }
    }
}

fn append_exif_rows(entry: &FileEntry, cfg: &MetadataImageConfig, rows: &mut Vec<MetadataRow>) {
    let Some(exif) = image::read_image_exif(&entry.path) else {
        return;
    };
    if cfg.exif_camera {
        if let Some(camera) = exif.camera {
            rows.push(MetadataRow::plain("Camera", camera));
        }
    }
    if cfg.exif_date_taken {
        if let Some(dt) = exif.date_taken {
            rows.push(MetadataRow::plain("Taken", dt));
        }
    }
    if cfg.exif_exposure {
        if let Some(exp) = exif.exposure {
            rows.push(MetadataRow::plain("Exposure", exp));
        }
    }
    if cfg.exif_orientation {
        if let Some(orient) = exif.orientation {
            rows.push(MetadataRow::plain("Orient", orient));
        }
    }
}

fn append_pdf_rows(
    entry: &FileEntry,
    cfg: &MetadataPdfConfig,
    max_file_bytes: u64,
    is_cancelled: &mut dyn FnMut() -> bool,
    rows: &mut Vec<MetadataRow>,
) -> bool {
    let Some(pdf_opt) = pdf::read_pdf_metadata_cancellable(&entry.path, max_file_bytes, is_cancelled)
    else {
        return false;
    };
    let Some(pdf) = pdf_opt else {
        return true;
    };
    if cfg.version {
        if let Some(ver) = pdf.version {
            rows.push(MetadataRow::plain("Version", format!("PDF {ver}")));
        }
    }
    if cfg.page_count {
        if let Some(pages) = pdf.page_count {
            rows.push(MetadataRow::plain("Pages", pages.to_string()));
        }
    }
    if cfg.title {
        if let Some(title) = pdf.title {
            rows.push(MetadataRow::plain("Title", title));
        }
    }
    if cfg.author {
        if let Some(author) = pdf.author {
            rows.push(MetadataRow::plain("Author", author));
        }
    }
    if cfg.subject {
        if let Some(subject) = pdf.subject {
            rows.push(MetadataRow::plain("Subject", subject));
        }
    }
    if cfg.keywords {
        if let Some(kw) = pdf.keywords {
            rows.push(MetadataRow::plain("Keywords", kw));
        }
    }
    if cfg.creator {
        if let Some(creator) = pdf.creator {
            rows.push(MetadataRow::plain("Creator", creator));
        }
    }
    if cfg.producer {
        if let Some(producer) = pdf.producer {
            rows.push(MetadataRow::plain("Producer", producer));
        }
    }
    if cfg.security {
        let is_enc = pdf.security.starts_with("Encrypted");
        rows.push(MetadataRow {
            label: "Security",
            value: pdf.security,
            highlight: is_enc,
        });
    }
    if cfg.source {
        if let Some(src) = pdf.source {
            rows.push(MetadataRow::plain("Source", src.as_str()));
        }
    }
    true
}

fn append_document_rows(
    entry: &FileEntry,
    format: DocumentFormat,
    cfg: &MetadataDocumentConfig,
    max_file_bytes: u64,
    rows: &mut Vec<MetadataRow>,
) {
    let Some(doc) = document::read_document_metadata(&entry.path, format, max_file_bytes) else {
        return;
    };
    if cfg.page_count {
        if let Some(pages) = doc.page_count {
            rows.push(MetadataRow::plain("Pages", pages.to_string()));
        }
    }
    if cfg.word_count {
        if let Some(words) = doc.word_count {
            rows.push(MetadataRow::plain("Words", format_with_commas(words as usize)));
        }
    }
    if cfg.title {
        if let Some(title) = doc.title {
            rows.push(MetadataRow::plain("Title", title));
        }
    }
    if cfg.author {
        if let Some(author) = doc.author {
            rows.push(MetadataRow::plain("Author", author));
        }
    }
    if cfg.subject {
        if let Some(subject) = doc.subject {
            rows.push(MetadataRow::plain("Subject", subject));
        }
    }
    if cfg.keywords {
        if let Some(kw) = doc.keywords {
            rows.push(MetadataRow::plain("Keywords", kw));
        }
    }
    if cfg.creator {
        if let Some(creator) = doc.creator {
            rows.push(MetadataRow::plain("Creator", creator));
        }
    }
    if cfg.security {
        let is_enc = doc.security.starts_with("Encrypted");
        rows.push(MetadataRow {
            label: "Security",
            value: doc.security,
            highlight: is_enc,
        });
    }
}

fn append_video_rows(
    entry: &FileEntry,
    cfg: &MetadataVideoConfig,
    is_cancelled: &mut dyn FnMut() -> bool,
    rows: &mut Vec<MetadataRow>,
) -> bool {
    let tools = VideoToolPaths::default();
    let probed = match probe_video_metadata(&entry.path, &tools, is_cancelled) {
        Some(Ok(meta)) => meta,
        Some(Err(())) => return true,
        None => return false,
    };

    if cfg.duration {
        if let Some(dur) = probed.duration_secs {
            rows.push(MetadataRow::plain("Duration", dur));
        }
    }
    if cfg.resolution && probed.width > 0 && probed.height > 0 {
        rows.push(MetadataRow::plain(
            "Resolution",
            format!("{} x {}", probed.width, probed.height),
        ));
    }
    if cfg.frame_rate {
        if let Some(fps) = probed.fps {
            rows.push(MetadataRow::plain("FPS", fps));
        }
    }
    if cfg.codec {
        match (probed.video_codec, probed.audio_codec) {
            (Some(v), Some(a)) => rows.push(MetadataRow::plain("Codec", format!("{v} / {a}"))),
            (Some(v), None) => rows.push(MetadataRow::plain("Codec", v)),
            (None, Some(a)) => rows.push(MetadataRow::plain("Audio", a)),
            (None, None) => {}
        }
    }
    if cfg.bitrate {
        if let Some(bps) = probed.bit_rate {
            rows.push(MetadataRow::plain("Bitrate", format_bitrate(bps)));
        }
    }
    true
}

fn count_directory_items(
    dir: &Path,
    show_hidden: bool,
    is_cancelled: &mut dyn FnMut() -> bool,
) -> Option<String> {
    let Ok(rd) = fs::read_dir(dir) else {
        return Some("Unreadable".to_string());
    };
    let mut files = 0_usize;
    let mut folders = 0_usize;
    for (idx, item) in rd.enumerate() {
        if idx % 256 == 0 && is_cancelled() {
            return None;
        }
        let Ok(de) = item else { continue };
        if !show_hidden && de.file_name().to_string_lossy().starts_with('.') {
            continue;
        }
        if de.file_type().is_ok_and(|ft| ft.is_dir()) {
            folders += 1;
        } else {
            files += 1;
        }
    }
    let f_word = if files == 1 { "file" } else { "files" };
    let d_word = if folders == 1 { "folder" } else { "folders" };
    Some(format!("{files} {f_word}, {folders} {d_word}"))
}

fn is_metadata_image_extension(ext: &str) -> bool {
    matches!(
        ext,
        "png" | "jpg" | "jpeg" | "gif" | "webp" | "bmp" | "ico" | "tiff" | "tif"
    )
}

fn looks_like_text(path: &Path) -> bool {
    let Ok(file) = crate::fs_ops::open_regular_file(path) else {
        return false;
    };
    let mut buf = [0_u8; 1024];
    let n = match file.take(buf.len() as u64).read(&mut buf) {
        Ok(n) => n,
        Err(_) => return false,
    };
    let slice = &buf[..n];
    !slice.contains(&0)
        && !matches!(std::str::from_utf8(slice), Err(err) if err.error_len().is_some())
}

fn describe_file_type(entry: &FileEntry, kind: FileKind) -> String {
    match kind {
        FileKind::Directory => "Directory".to_string(),
        FileKind::Symlink => "Symbolic Link".to_string(),
        FileKind::Pdf => "PDF Document".to_string(),
        FileKind::Document(fmt) => fmt.label().to_string(),
        FileKind::Image => {
            if entry.extension.is_empty() {
                "Image".to_string()
            } else {
                format!("{} Image", entry.extension.to_ascii_uppercase())
            }
        }
        FileKind::Video => {
            if entry.extension.is_empty() {
                "Video".to_string()
            } else {
                format!("{} Video", entry.extension.to_ascii_uppercase())
            }
        }
        FileKind::Text => match entry.extension.to_ascii_lowercase().as_str() {
            "rs" => "Rust Source (text)".to_string(),
            "py" => "Python Script (text)".to_string(),
            "js" => "JavaScript (text)".to_string(),
            "ts" => "TypeScript (text)".to_string(),
            "toml" => "TOML Config (text)".to_string(),
            "json" => "JSON (text)".to_string(),
            "yaml" | "yml" => "YAML (text)".to_string(),
            "md" => "Markdown (text)".to_string(),
            "sh" | "bash" | "zsh" | "fish" => "Shell Script (text)".to_string(),
            _ => "Text File".to_string(),
        },
        FileKind::Binary => {
            if entry.is_executable {
                "Executable Binary".to_string()
            } else {
                "Binary File".to_string()
            }
        }
    }
}

fn format_explicit_time(time: Option<SystemTime>) -> String {
    let Some(sys) = time else {
        return "-".to_string();
    };
    let Some(local) = crate::fs_entry::system_time_to_local(sys) else {
        return "-".to_string();
    };
    local.format("%Y-%m-%d %H:%M").to_string()
}

fn format_with_commas(n: usize) -> String {
    let s = n.to_string();
    let mut out = String::with_capacity(s.len() + s.len() / 3);
    for (idx, ch) in s.chars().rev().enumerate() {
        if idx > 0 && idx % 3 == 0 {
            out.push(',');
        }
        out.push(ch);
    }
    out.chars().rev().collect()
}
