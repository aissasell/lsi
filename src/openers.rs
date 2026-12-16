use std::collections::{HashMap, HashSet};
use std::io::{self, Read};
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};

use serde::Deserialize;

use crate::fs_entry::FileEntry;
use crate::video_preview::looks_like_mpeg_ts_video;

const MAX_BRACE_EXPANSIONS: usize = 64;

/// Target platform filter for an `[opener]` entry (`for = "linux"` etc.).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum OpenerFor {
    Unix,
    Linux,
    Macos,
    Windows,
    Android,
}

impl OpenerFor {
    /// Returns `true` when this opener applies to the current compiled operating system.
    pub const fn matches_current_os(self) -> bool {
        match self {
            Self::Unix => cfg!(unix),
            Self::Linux => cfg!(target_os = "linux"),
            Self::Macos => cfg!(target_os = "macos"),
            Self::Windows => cfg!(target_os = "windows"),
            Self::Android => cfg!(target_os = "android"),
        }
    }
}

/// Single command entry under `[opener.<group>]` in `config.toml`.
#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
pub struct OpenerSpec {
    pub run: String,
    #[serde(default)]
    pub block: bool,
    #[serde(default)]
    pub orphan: bool,
    #[serde(default)]
    pub desc: Option<String>,
    #[serde(default, rename = "for")]
    pub for_os: Option<OpenerFor>,
}

/// Single opener group name or ordered list of opener group names in `[open]` rules.
#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
#[serde(untagged)]
pub enum UseList {
    Single(String),
    Multiple(Vec<String>),
}

impl UseList {
    pub fn as_slice(&self) -> Vec<&str> {
        match self {
            Self::Single(s) => vec![s.as_str()],
            Self::Multiple(list) => list.iter().map(String::as_str).collect(),
        }
    }
}

/// Matching rule inside `[open].rules`, `prepend_rules`, or `append_rules`.
#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
pub struct OpenRule {
    #[serde(default, alias = "name")]
    pub url: Option<String>,
    #[serde(default)]
    pub mime: Option<String>,
    #[serde(rename = "use")]
    pub use_openers: UseList,
}

/// `[open]` section inside `$HOME/.config/lsi/config.toml`.
#[derive(Debug, Default, Clone, PartialEq, Eq, Deserialize)]
#[serde(default)]
pub struct OpenConfig {
    pub prepend_rules: Vec<OpenRule>,
    pub rules: Option<Vec<OpenRule>>,
    pub append_rules: Vec<OpenRule>,
}

/// Concrete opener action ready for display in the chooser modal and execution.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ResolvedOpener {
    BuiltinEdit,
    BuiltinSystem,
    Command {
        run: String,
        block: bool,
        orphan: bool,
        desc: String,
    },
}

impl ResolvedOpener {
    /// Human-readable label shown in the "Open with…" modal and status messages.
    pub fn desc(&self) -> &str {
        match self {
            Self::BuiltinEdit => "Edit ($EDITOR)",
            Self::BuiltinSystem => "Open (system)",
            Self::Command { desc, .. } => desc.as_str(),
        }
    }

    /// Returns `true` when `lsi` must suspend its inline TUI while this opener runs.
    pub const fn is_blocking(&self) -> bool {
        match self {
            Self::BuiltinEdit => true,
            Self::BuiltinSystem => false,
            Self::Command { block, .. } => *block,
        }
    }
}

/// Merged opener groups and ordered `[open]` rules ready for runtime dispatch.
#[derive(Debug, Clone)]
pub struct Openers {
    groups: HashMap<String, Vec<ResolvedOpener>>,
    rules: Vec<OpenRule>,
}

impl Default for Openers {
    fn default() -> Self {
        Self {
            groups: builtin_groups(),
            rules: builtin_rules(),
        }
    }
}

fn builtin_groups() -> HashMap<String, Vec<ResolvedOpener>> {
    let mut groups = HashMap::new();
    groups.insert("edit".to_string(), vec![ResolvedOpener::BuiltinEdit]);
    groups.insert("open".to_string(), vec![ResolvedOpener::BuiltinSystem]);
    groups
}

fn builtin_rules() -> Vec<OpenRule> {
    vec![
        OpenRule {
            url: None,
            mime: Some("inode/directory".to_string()),
            use_openers: UseList::Multiple(vec!["open".to_string(), "edit".to_string()]),
        },
        OpenRule {
            url: None,
            mime: Some("text/*".to_string()),
            use_openers: UseList::Multiple(vec!["edit".to_string(), "open".to_string()]),
        },
        OpenRule {
            url: None,
            mime: Some("application/{json,ndjson,xml}".to_string()),
            use_openers: UseList::Multiple(vec!["edit".to_string(), "open".to_string()]),
        },
        OpenRule {
            url: Some("*".to_string()),
            mime: None,
            use_openers: UseList::Multiple(vec!["open".to_string(), "edit".to_string()]),
        },
    ]
}

impl Openers {
    /// Builds `Openers` by merging user `[opener]` groups and `[open]` rules over defaults.
    pub fn from_config(
        opener_map: &HashMap<String, Vec<OpenerSpec>>,
        open_cfg: &OpenConfig,
    ) -> (Self, Vec<String>) {
        let mut warnings = Vec::new();
        let mut groups = builtin_groups();

        for (group_name, specs) in opener_map {
            let mut resolved = Vec::new();
            for spec in specs {
                if spec
                    .for_os
                    .is_some_and(|platform| !platform.matches_current_os())
                {
                    continue;
                }
                if spec.run.trim().is_empty() {
                    warnings.push(format!("opener.{group_name}: ignoring entry with empty 'run'"));
                    continue;
                }
                let desc = spec
                    .desc
                    .as_deref()
                    .map(str::trim)
                    .filter(|s| !s.is_empty())
                    .map(ToOwned::to_owned)
                    .unwrap_or_else(|| spec.run.clone());
                resolved.push(ResolvedOpener::Command {
                    run: spec.run.clone(),
                    block: spec.block,
                    orphan: spec.orphan,
                    desc,
                });
            }
            groups.insert(group_name.clone(), resolved);
        }

        let mut rules = Vec::new();
        rules.extend(open_cfg.prepend_rules.iter().cloned());
        if let Some(ref custom_rules) = open_cfg.rules {
            rules.extend(custom_rules.iter().cloned());
        } else {
            rules.extend(builtin_rules());
        }
        rules.extend(open_cfg.append_rules.iter().cloned());

        for rule in &rules {
            if rule.url.is_none() && rule.mime.is_none() {
                warnings.push("open rule missing both 'url' and 'mime'".to_string());
            }
            for group in rule.use_openers.as_slice() {
                if !groups.contains_key(group) {
                    warnings.push(format!("open rule references unknown opener '{group}'"));
                }
            }
        }

        (Self { groups, rules }, warnings)
    }

    /// Resolves the ordered list of openers for `entry` from the first matching `[open]` rule.
    pub fn resolve_for_entry(&self, entry: &FileEntry) -> Vec<ResolvedOpener> {
        let mut cached_mime: Option<&'static str> = None;

        for rule in &self.rules {
            if rule.url.is_none() && rule.mime.is_none() {
                continue;
            }
            if let Some(ref url_pat) = rule.url {
                if !url_rule_matches(url_pat, entry) {
                    continue;
                }
            }
            if let Some(ref mime_pat) = rule.mime {
                let mime = *cached_mime.get_or_insert_with(|| detect_mime(entry));
                if !glob_match(mime_pat, mime) {
                    continue;
                }
            }
            let choices = self.resolve_group_list(&rule.use_openers.as_slice());
            if !choices.is_empty() {
                return choices;
            }
        }

        if entry.is_dir {
            self.resolve_group_list(&["open", "edit"])
        } else {
            Vec::new()
        }
    }

    /// Resolves the primary editor opener (`[opener].edit`, falling back to built-in `$EDITOR`).
    pub fn resolve_editor(&self) -> ResolvedOpener {
        self.groups
            .get("edit")
            .and_then(|list| list.first().cloned())
            .unwrap_or(ResolvedOpener::BuiltinEdit)
    }

    fn resolve_group_list(&self, group_names: &[&str]) -> Vec<ResolvedOpener> {
        let mut out = Vec::new();
        for name in group_names {
            if let Some(list) = self.groups.get(*name) {
                for item in list {
                    if !out.contains(item) {
                        out.push(item.clone());
                    }
                }
            }
        }
        out
    }
}

/// Checks whether a Yazi-style `url` glob matches `entry`.
///
/// Patterns ending in `/` match directories only; patterns without a trailing `/` match
/// non-directories only. Patterns containing `/` match against the normalized full path;
/// otherwise they match against the entry filename. Leading `\s` enables case-sensitive matching.
pub fn url_rule_matches(pattern: &str, entry: &FileEntry) -> bool {
    let (case_prefix, rest) = if let Some(stripped) = pattern.strip_prefix(r"\s") {
        (r"\s", stripped)
    } else {
        ("", pattern)
    };

    let (wants_dir, clean_pat) = if let Some(stripped) = rest.strip_suffix('/') {
        (true, stripped)
    } else {
        (false, rest)
    };

    if entry.is_dir != wants_dir {
        return false;
    }

    if clean_pat.is_empty() {
        return wants_dir;
    }

    let effective_pat = if case_prefix.is_empty() {
        clean_pat.to_string()
    } else {
        format!("{case_prefix}{clean_pat}")
    };

    if clean_pat.contains('/') {
        let normalized_path = entry.path.to_string_lossy().replace('\\', "/");
        glob_match(&effective_pat, &normalized_path)
    } else {
        glob_match(&effective_pat, &entry.name)
    }
}

/// Matches `text` against `pattern` supporting `*`, `?`, `[...]` classes, and `{a,b}` braces.
///
/// Matching is ASCII case-insensitive by default; prefix `pattern` with `\s` for case-sensitive.
pub fn glob_match(pattern: &str, text: &str) -> bool {
    let (case_sensitive, raw_pat) = if let Some(stripped) = pattern.strip_prefix(r"\s") {
        (true, stripped)
    } else {
        (false, pattern)
    };

    let expanded = expand_braces(raw_pat);
    if case_sensitive {
        expanded
            .iter()
            .any(|p| wildcard_match(p.as_bytes(), text.as_bytes()))
    } else {
        let lower_text = text.to_ascii_lowercase();
        expanded
            .iter()
            .any(|p| wildcard_match(&lowercase_glob_pattern(p), lower_text.as_bytes()))
    }
}

fn lowercase_glob_pattern(pat: &str) -> Vec<u8> {
    let bytes = pat.as_bytes();
    let mut out = Vec::with_capacity(bytes.len());
    let mut i = 0;
    while i < bytes.len() {
        if bytes[i] == b'\\' && i + 1 < bytes.len() {
            out.push(b'\\');
            out.push(bytes[i + 1].to_ascii_lowercase());
            i += 2;
        } else {
            out.push(bytes[i].to_ascii_lowercase());
            i += 1;
        }
    }
    out
}

fn expand_braces(pattern: &str) -> Vec<String> {
    let mut current = vec![pattern.to_string()];
    loop {
        let mut next = Vec::new();
        let mut changed = false;

        for item in &current {
            if let Some(parts) = split_first_brace_group(item) {
                changed = true;
                for expanded in parts {
                    if next.len() >= MAX_BRACE_EXPANSIONS {
                        break;
                    }
                    next.push(expanded);
                }
            } else if next.len() < MAX_BRACE_EXPANSIONS {
                next.push(item.clone());
            }
            if next.len() >= MAX_BRACE_EXPANSIONS {
                break;
            }
        }

        current = next;
        if !changed {
            break;
        }
    }
    current
}

fn split_first_brace_group(s: &str) -> Option<Vec<String>> {
    let bytes = s.as_bytes();
    let mut i = 0;
    let mut open_idx = None;

    while i < bytes.len() {
        if bytes[i] == b'\\' && i + 1 < bytes.len() {
            i += 2;
            continue;
        }
        if bytes[i] == b'{' {
            open_idx = Some(i);
            break;
        }
        i += 1;
    }

    let start = open_idx?;
    let mut depth = 0usize;
    let mut j = start;
    let mut comma_positions = Vec::new();
    let mut close_idx = None;

    while j < bytes.len() {
        if bytes[j] == b'\\' && j + 1 < bytes.len() {
            j += 2;
            continue;
        }
        match bytes[j] {
            b'{' => depth += 1,
            b'}' => {
                depth -= 1;
                if depth == 0 {
                    close_idx = Some(j);
                    break;
                }
            }
            b',' if depth == 1 => comma_positions.push(j),
            _ => {}
        }
        j += 1;
    }

    let end = close_idx?;
    let prefix = &s[..start];
    let suffix = &s[end + 1..];

    let mut branches = Vec::new();
    let mut prev = start + 1;
    for comma in comma_positions {
        branches.push(&s[prev..comma]);
        prev = comma + 1;
    }
    branches.push(&s[prev..end]);

    Some(
        branches
            .into_iter()
            .take(MAX_BRACE_EXPANSIONS)
            .map(|branch| format!("{prefix}{branch}{suffix}"))
            .collect(),
    )
}

fn wildcard_match(pat: &[u8], text: &[u8]) -> bool {
    let mut dp = vec![vec![false; text.len() + 1]; pat.len() + 1];
    dp[0][0] = true;

    let mut pi = 0;
    while pi < pat.len() {
        let next_pi = advance_pattern_token(pat, pi);
        if pat[pi] == b'*' {
            for ti in 0..=text.len() {
                if dp[pi][ti] || (ti > 0 && dp[next_pi][ti - 1]) {
                    dp[next_pi][ti] = true;
                }
            }
        } else {
            for ti in 0..text.len() {
                if dp[pi][ti] && token_matches(pat, pi, next_pi, text[ti]) {
                    dp[next_pi][ti + 1] = true;
                }
            }
        }
        pi = next_pi;
    }

    dp[pat.len()][text.len()]
}

fn advance_pattern_token(pat: &[u8], idx: usize) -> usize {
    match pat[idx] {
        b'\\' if idx + 1 < pat.len() => idx + 2,
        b'[' => {
            let mut j = idx + 1;
            if j < pat.len() && (pat[j] == b'!' || pat[j] == b'^') {
                j += 1;
            }
            if j < pat.len() && pat[j] == b']' {
                j += 1;
            }
            while j < pat.len() {
                if pat[j] == b']' {
                    return j + 1;
                }
                j += 1;
            }
            idx + 1
        }
        _ => idx + 1,
    }
}

fn token_matches(pat: &[u8], idx: usize, next_idx: usize, ch: u8) -> bool {
    match pat[idx] {
        b'?' => true,
        b'\\' if next_idx == idx + 2 => pat[idx + 1] == ch,
        b'[' if next_idx > idx + 1 && pat[next_idx - 1] == b']' => {
            char_class_matches(&pat[idx + 1..next_idx - 1], ch)
        }
        lit => lit == ch,
    }
}

fn char_class_matches(spec: &[u8], ch: u8) -> bool {
    if spec.is_empty() {
        return ch == b'[';
    }
    let (negated, items) = if spec[0] == b'!' || spec[0] == b'^' {
        (true, &spec[1..])
    } else {
        (false, spec)
    };
    let mut matched = false;
    let mut i = 0;
    while i < items.len() {
        if i + 2 < items.len() && items[i + 1] == b'-' {
            let lo = items[i];
            let hi = items[i + 2];
            if (lo <= hi && ch >= lo && ch <= hi) || (lo > hi && ch >= hi && ch <= lo) {
                matched = true;
            }
            i += 3;
        } else {
            if items[i] == ch {
                matched = true;
            }
            i += 1;
        }
    }
    if negated {
        !matched
    } else {
        matched
    }
}

/// Returns `true` when `path` appears to be readable text (no NUL bytes in first 1024 bytes).
pub fn is_likely_text_file(path: &Path) -> bool {
    let Ok(mut file) = crate::fs_ops::open_regular_file(path) else {
        return false;
    };
    let mut buf = [0_u8; 1024];
    let Ok(n) = file.read(&mut buf) else {
        return false;
    };
    !buf[..n].contains(&0)
}

/// Detects an approximate MIME type for `entry` using pure-Rust extension, filename, and content checks.
pub fn detect_mime(entry: &FileEntry) -> &'static str {
    if entry.is_dir {
        return "inode/directory";
    }

    let ext = entry.extension.to_ascii_lowercase();
    if matches!(ext.as_str(), "ts" | "mts") {
        return if looks_like_mpeg_ts_video(&entry.path) {
            "video/mp2t"
        } else {
            "text/typescript"
        };
    }

    match ext.as_str() {
        // Images
        "png" => return "image/png",
        "jpg" | "jpeg" => return "image/jpeg",
        "gif" => return "image/gif",
        "webp" => return "image/webp",
        "bmp" => return "image/bmp",
        "ico" => return "image/x-icon",
        "svg" => return "image/svg+xml",
        "tif" | "tiff" => return "image/tiff",
        "avif" => return "image/avif",
        "heic" | "heif" => return "image/heif",
        "jxl" => return "image/jxl",

        // Video
        "mp4" | "m4v" => return "video/mp4",
        "mkv" => return "video/x-matroska",
        "webm" => return "video/webm",
        "mov" => return "video/quicktime",
        "avi" => return "video/x-msvideo",
        "flv" => return "video/x-flv",
        "wmv" => return "video/x-ms-wmv",
        "mpg" | "mpeg" => return "video/mpeg",
        "ogv" => return "video/ogg",
        "3gp" => return "video/3gpp",

        // Audio
        "mp3" => return "audio/mpeg",
        "wav" => return "audio/wav",
        "flac" => return "audio/flac",
        "ogg" | "oga" | "opus" => return "audio/ogg",
        "m4a" | "aac" => return "audio/aac",
        "mid" | "midi" => return "audio/midi",

        // Documents & structured data
        "pdf" => return "application/pdf",
        "epub" => return "application/epub+zip",
        "json" | "jsonc" | "json5" => return "application/json",
        "ndjson" | "jsonl" => return "application/ndjson",
        "xml" | "xhtml" | "plist" | "tmtheme" => return "application/xml",
        "doc" => return "application/msword",
        "docx" => return "application/vnd.openxmlformats-officedocument.wordprocessingml.document",
        "xls" => return "application/vnd.ms-excel",
        "xlsx" => return "application/vnd.openxmlformats-officedocument.spreadsheetml.sheet",
        "ppt" => return "application/vnd.ms-powerpoint",
        "pptx" => {
            return "application/vnd.openxmlformats-officedocument.presentationml.presentation"
        }
        "odt" => return "application/vnd.oasis.opendocument.text",
        "ods" => return "application/vnd.oasis.opendocument.spreadsheet",

        // Archives & packages
        "zip" => return "application/zip",
        "tar" => return "application/x-tar",
        "gz" | "tgz" => return "application/gzip",
        "bz2" | "tbz2" => return "application/x-bzip2",
        "xz" | "txz" => return "application/x-xz",
        "zst" | "tzst" => return "application/zstd",
        "7z" => return "application/x-7z-compressed",
        "rar" => return "application/vnd.rar",
        "deb" => return "application/vnd.debian.binary-package",
        "rpm" => return "application/x-rpm",
        "appimage" => return "application/x-executable",
        "iso" => return "application/x-iso9660-image",

        // Binaries / databases
        "wasm" => return "application/wasm",
        "sqlite" | "sqlite3" | "db" => return "application/vnd.sqlite3",
        "exe" | "dll" | "so" | "dylib" | "bin" | "o" | "a" => {
            return "application/octet-stream"
        }

        // Text / code / config
        "txt" | "log" | "rst" | "adoc" | "org" | "tex" | "bib" => return "text/plain",
        "md" | "markdown" | "mdx" => return "text/markdown",
        "html" | "htm" => return "text/html",
        "css" | "scss" | "sass" | "less" => return "text/css",
        "csv" | "tsv" => return "text/csv",
        "rs" | "py" | "js" | "mjs" | "cjs" | "jsx" | "tsx" | "cts" | "go" | "c" | "h"
        | "cpp" | "cc" | "cxx" | "hpp" | "java" | "kt" | "kts" | "swift" | "zig" | "rb"
        | "php" | "lua" | "sql" | "sh" | "bash" | "zsh" | "fish" | "ps1" | "toml" | "yaml"
        | "yml" | "ini" | "cfg" | "conf" | "env" | "nix" | "tf" | "hcl" | "graphql" | "gql"
        | "vue" | "svelte" | "astro" | "lock" | "diff" | "patch" => return "text/plain",
        _ => {}
    }

    let lower_name = entry.name.to_ascii_lowercase();
    if matches!(
        lower_name.as_str(),
        "makefile"
            | "gnumakefile"
            | "dockerfile"
            | "containerfile"
            | "justfile"
            | "cargo.lock"
            | "readme"
            | "license"
            | "copying"
            | "changelog"
            | ".gitignore"
            | ".gitattributes"
            | ".gitmodules"
            | ".editorconfig"
            | ".env"
            | ".bashrc"
            | ".bash_profile"
            | ".zshrc"
            | ".zprofile"
            | ".profile"
    ) || lower_name.starts_with(".env.")
    {
        return "text/plain";
    }

    if is_likely_text_file(&entry.path) {
        "text/plain"
    } else {
        "application/octet-stream"
    }
}

#[derive(Default)]
struct PlaceholderScan {
    has_bulk: bool,
    has_single: bool,
}

fn scan_placeholders(run: &str, is_windows: bool) -> PlaceholderScan {
    let mut scan = PlaceholderScan::default();
    let bytes = run.as_bytes();
    let mut i = 0;

    while i < bytes.len() {
        if bytes[i] == b'%' && i + 1 < bytes.len() {
            match bytes[i + 1] {
                b's' | b'S' | b'd' | b'D' => {
                    let mut j = i + 2;
                    while j < bytes.len() && bytes[j].is_ascii_digit() {
                        j += 1;
                    }
                    if j == i + 2 {
                        scan.has_bulk = true;
                    } else if let Ok(n) = std::str::from_utf8(&bytes[i + 2..j])
                        .unwrap_or("")
                        .parse::<usize>()
                    {
                        if n >= 2 {
                            scan.has_bulk = true;
                        } else if n == 1 {
                            scan.has_single = true;
                        }
                    }
                    i = j;
                    continue;
                }
                b'*' if is_windows => {
                    scan.has_bulk = true;
                    i += 2;
                    continue;
                }
                b'1' if is_windows => {
                    scan.has_single = true;
                    i += 2;
                    continue;
                }
                b'2'..=b'9' if is_windows => {
                    scan.has_bulk = true;
                    i += 2;
                    continue;
                }
                _ => {}
            }
        } else if !is_windows && bytes[i] == b'$' && i + 1 < bytes.len() {
            match bytes[i + 1] {
                b'@' | b'*' => {
                    scan.has_bulk = true;
                    i += 2;
                    continue;
                }
                b'1' => {
                    scan.has_single = true;
                    i += 2;
                    continue;
                }
                b'2'..=b'9' => {
                    scan.has_bulk = true;
                    i += 2;
                    continue;
                }
                b'{' => {
                    if let Some(close_rel) = bytes[i + 2..].iter().position(|&b| b == b'}') {
                        let inner = &bytes[i + 2..i + 2 + close_rel];
                        if inner == b"@" || inner == b"*" {
                            scan.has_bulk = true;
                        } else if inner == b"1" {
                            scan.has_single = true;
                        } else if !inner.is_empty() && inner.iter().all(|b| b.is_ascii_digit()) {
                            if let Ok(n) =
                                std::str::from_utf8(inner).unwrap_or("").parse::<usize>()
                            {
                                if n >= 2 {
                                    scan.has_bulk = true;
                                }
                            }
                        }
                        i += 3 + close_rel;
                        continue;
                    }
                }
                _ => {}
            }
        }
        i += 1;
    }

    scan
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum QuoteContext {
    Unquoted,
    Single,
    Double,
}

fn escape_windows_arg_inner(raw: &str, next_is_dquote: bool) -> String {
    let mut out = String::with_capacity(raw.len() + 8);
    let mut backslashes = 0_usize;

    for ch in raw.chars() {
        match ch {
            '\r' | '\n' => {}
            '\\' => {
                backslashes += 1;
            }
            '"' => {
                for _ in 0..(backslashes * 2 + 1) {
                    out.push('\\');
                }
                backslashes = 0;
                out.push('"');
            }
            '%' => {
                // Close active quote, emit `^%` so `cmd /C` does not expand `%VAR%`, then reopen quote.
                for _ in 0..(backslashes * 2) {
                    out.push('\\');
                }
                backslashes = 0;
                out.push_str("\"^%\"");
            }
            other => {
                for _ in 0..backslashes {
                    out.push('\\');
                }
                backslashes = 0;
                out.push(other);
            }
        }
    }

    let trailing = if next_is_dquote {
        backslashes * 2
    } else {
        backslashes
    };
    for _ in 0..trailing {
        out.push('\\');
    }

    out
}

fn format_path_for_context(
    path: &Path,
    ctx: QuoteContext,
    is_windows: bool,
    next_is_dquote: bool,
) -> String {
    let raw = path.to_string_lossy();
    if is_windows {
        match ctx {
            QuoteContext::Double => escape_windows_arg_inner(&raw, next_is_dquote),
            QuoteContext::Unquoted | QuoteContext::Single => {
                let inner = escape_windows_arg_inner(&raw, true);
                format!("\"{inner}\"")
            }
        }
    } else {
        match ctx {
            QuoteContext::Unquoted => {
                let escaped = raw.replace('\'', "'\\''");
                format!("'{escaped}'")
            }
            QuoteContext::Single => raw.replace('\'', "'\\''"),
            QuoteContext::Double => {
                let mut escaped = String::with_capacity(raw.len() + 8);
                for ch in raw.chars() {
                    if matches!(ch, '\\' | '"' | '$' | '`') {
                        escaped.push('\\');
                    }
                    escaped.push(ch);
                }
                escaped
            }
        }
    }
}

fn join_paths_for_context<F>(
    paths: &[PathBuf],
    transform: F,
    ctx: QuoteContext,
    is_windows: bool,
    next_is_dquote: bool,
) -> String
where
    F: Fn(&Path) -> &Path,
{
    if paths.is_empty() {
        return String::new();
    }
    let sep = if is_windows {
        match ctx {
            QuoteContext::Double => "\" \"",
            QuoteContext::Unquoted | QuoteContext::Single => " ",
        }
    } else {
        match ctx {
            QuoteContext::Unquoted => " ",
            QuoteContext::Single => "' '",
            QuoteContext::Double => "\" \"",
        }
    };

    let last = paths.len() - 1;
    let formatted: Vec<String> = paths
        .iter()
        .enumerate()
        .map(|(idx, p)| {
            let ends_before_dquote = if idx < last {
                matches!(ctx, QuoteContext::Double) || is_windows
            } else {
                next_is_dquote || !matches!(ctx, QuoteContext::Double)
            };
            format_path_for_context(transform(p), ctx, is_windows, ends_before_dquote)
        })
        .collect();
    formatted.join(sep)
}

fn dir_of(path: &Path) -> &Path {
    path.parent()
        .filter(|p| !p.as_os_str().is_empty())
        .unwrap_or_else(|| Path::new("."))
}

fn expand_single_invocation(run: &str, paths: &[PathBuf], is_windows: bool) -> String {
    let mut out = String::with_capacity(run.len() + 32);
    let bytes = run.as_bytes();
    let mut i = 0;
    let mut ctx = QuoteContext::Unquoted;

    while i < bytes.len() {
        if bytes[i] == b'%' && i + 1 < bytes.len() {
            match bytes[i + 1] {
                b's' | b'S' => {
                    let mut j = i + 2;
                    while j < bytes.len() && bytes[j].is_ascii_digit() {
                        j += 1;
                    }
                    let next_is_dquote = bytes.get(j) == Some(&b'"');
                    if j == i + 2 {
                        out.push_str(&join_paths_for_context(
                            paths,
                            |p| p,
                            ctx,
                            is_windows,
                            next_is_dquote,
                        ));
                    } else if let Ok(n) = std::str::from_utf8(&bytes[i + 2..j])
                        .unwrap_or("")
                        .parse::<usize>()
                    {
                        if let Some(p) = n.checked_sub(1).and_then(|idx| paths.get(idx)) {
                            out.push_str(&format_path_for_context(
                                p,
                                ctx,
                                is_windows,
                                next_is_dquote,
                            ));
                        }
                    }
                    i = j;
                    continue;
                }
                b'd' | b'D' => {
                    let mut j = i + 2;
                    while j < bytes.len() && bytes[j].is_ascii_digit() {
                        j += 1;
                    }
                    let next_is_dquote = bytes.get(j) == Some(&b'"');
                    if j == i + 2 {
                        out.push_str(&join_paths_for_context(
                            paths,
                            |p| dir_of(p),
                            ctx,
                            is_windows,
                            next_is_dquote,
                        ));
                    } else if let Ok(n) = std::str::from_utf8(&bytes[i + 2..j])
                        .unwrap_or("")
                        .parse::<usize>()
                    {
                        if let Some(p) = n.checked_sub(1).and_then(|idx| paths.get(idx)) {
                            out.push_str(&format_path_for_context(
                                dir_of(p),
                                ctx,
                                is_windows,
                                next_is_dquote,
                            ));
                        }
                    }
                    i = j;
                    continue;
                }
                b'*' if is_windows => {
                    let next_is_dquote = bytes.get(i + 2) == Some(&b'"');
                    out.push_str(&join_paths_for_context(
                        paths,
                        |p| p,
                        ctx,
                        true,
                        next_is_dquote,
                    ));
                    i += 2;
                    continue;
                }
                b'1'..=b'9' if is_windows => {
                    let idx = usize::from(bytes[i + 1] - b'1');
                    let next_is_dquote = bytes.get(i + 2) == Some(&b'"');
                    if let Some(p) = paths.get(idx) {
                        out.push_str(&format_path_for_context(p, ctx, true, next_is_dquote));
                    }
                    i += 2;
                    continue;
                }
                _ => {}
            }
        }

        // Advance one UTF-8 character safely and maintain shell quote state.
        let ch = run[i..].chars().next().expect("valid utf8 boundary");
        if is_windows {
            if ch == '"' {
                ctx = match ctx {
                    QuoteContext::Unquoted | QuoteContext::Single => QuoteContext::Double,
                    QuoteContext::Double => QuoteContext::Unquoted,
                };
            }
            out.push(ch);
            i += ch.len_utf8();
        } else {
            match (ctx, ch) {
                (QuoteContext::Unquoted, '\'') => {
                    ctx = QuoteContext::Single;
                    out.push('\'');
                    i += 1;
                }
                (QuoteContext::Single, '\'') => {
                    ctx = QuoteContext::Unquoted;
                    out.push('\'');
                    i += 1;
                }
                (QuoteContext::Unquoted, '"') => {
                    ctx = QuoteContext::Double;
                    out.push('"');
                    i += 1;
                }
                (QuoteContext::Double, '"') => {
                    ctx = QuoteContext::Unquoted;
                    out.push('"');
                    i += 1;
                }
                (QuoteContext::Unquoted | QuoteContext::Double, '\\') => {
                    out.push('\\');
                    i += 1;
                    if i < bytes.len() {
                        let esc = run[i..].chars().next().expect("valid utf8 boundary");
                        out.push(esc);
                        i += esc.len_utf8();
                    }
                }
                _ => {
                    out.push(ch);
                    i += ch.len_utf8();
                }
            }
        }
    }

    out
}

/// Expands a `run` command template into one or more `(shell_script, positional_args)` invocations.
///
/// Supports Yazi placeholders (`%s`, `%s1`, `%d`, `%d1`), Unix shell positional variables
/// (`"$@"`, `"$*"`, `"$1"`), Windows placeholders (`%*`, `%1`), and bare command names
/// (automatically appending `"$@"` on Unix or `%*` on Windows).
pub fn expand_command_invocations(
    run: &str,
    paths: &[PathBuf],
    is_windows: bool,
) -> Vec<(String, Vec<PathBuf>)> {
    if paths.is_empty() {
        return Vec::new();
    }

    let scan = scan_placeholders(run, is_windows);
    let template = if !scan.has_bulk && !scan.has_single {
        if is_windows {
            format!("{run} %*")
        } else {
            format!("{run} \"$@\"")
        }
    } else {
        run.to_string()
    };

    if !scan.has_bulk && scan.has_single {
        paths
            .iter()
            .map(|p| {
                let single = std::slice::from_ref(p);
                let cmd = expand_single_invocation(&template, single, is_windows);
                let args = if is_windows { Vec::new() } else { single.to_vec() };
                (cmd, args)
            })
            .collect()
    } else {
        let cmd = expand_single_invocation(&template, paths, is_windows);
        let args = if is_windows { Vec::new() } else { paths.to_vec() };
        vec![(cmd, args)]
    }
}

fn build_shell_command(script: &str, positional_args: &[PathBuf]) -> Command {
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        let _ = positional_args;
        let mut cmd = Command::new("cmd");
        cmd.raw_arg("/S")
            .raw_arg("/C")
            .raw_arg(format!("\"{script}\""));
        cmd
    }
    #[cfg(not(windows))]
    {
        let mut cmd = Command::new("sh");
        cmd.arg("-c").arg(script).arg("lsi").args(positional_args);
        cmd
    }
}

/// Runs a `block = true` opener synchronously in `cwd` while the TUI is suspended.
pub fn run_blocking_command(run: &str, paths: &[PathBuf], cwd: &Path) -> io::Result<()> {
    let invocations = expand_command_invocations(run, paths, cfg!(windows));
    for (script, args) in invocations {
        let status = build_shell_command(&script, &args).current_dir(cwd).status()?;
        if !status.success() {
            return Err(io::Error::other(format!(
                "Command exited with status {status}"
            )));
        }
    }
    Ok(())
}

/// Spawns a non-blocking opener in the background with stdio detached from the terminal.
pub fn spawn_background_command(run: &str, paths: &[PathBuf], orphan: bool) -> io::Result<()> {
    let invocations = expand_command_invocations(run, paths, cfg!(windows));
    for (script, args) in invocations {
        let mut cmd = build_shell_command(&script, &args);
        cmd.stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null());

        if orphan {
            #[cfg(unix)]
            {
                use std::os::unix::process::CommandExt;
                // SAFETY: `setsid()` is async-signal-safe and detaches the child into a new session.
                unsafe {
                    cmd.pre_exec(|| {
                        if libc::setsid() == -1 {
                            return Err(io::Error::last_os_error());
                        }
                        Ok(())
                    });
                }
            }
            #[cfg(windows)]
            {
                use std::os::windows::process::CommandExt;
                const CREATE_NEW_PROCESS_GROUP: u32 = 0x0000_0200;
                const DETACHED_PROCESS: u32 = 0x0000_0008;
                cmd.creation_flags(CREATE_NEW_PROCESS_GROUP | DETACHED_PROCESS);
            }
        }

        cmd.spawn()?;
    }
    Ok(())
}

/// Deduplicates targets while preserving order and excluding broken symlinks.
pub fn collect_valid_targets(entries: &[FileEntry], paths: &[PathBuf]) -> Vec<PathBuf> {
    let broken_set: HashSet<&PathBuf> = entries
        .iter()
        .filter(|e| e.symlink_broken)
        .map(|e| &e.path)
        .collect();
    let mut seen = HashSet::new();
    let mut out = Vec::new();
    for p in paths {
        if !broken_set.contains(p) && seen.insert(p.clone()) {
            out.push(p.clone());
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::time::SystemTime;

    fn dummy_entry(name: &str, is_dir: bool) -> FileEntry {
        let path = PathBuf::from(format!("/tmp/lsi_test/{name}"));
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
            path,
            is_dir,
            is_symlink: false,
            symlink_broken: false,
            symlink_target: None,
            is_hidden: name.starts_with('.'),
            is_executable: false,
            size: 12,
            mode: 0o644,
            uid: 1000,
            gid: 1000,
            owner: "user".to_string(),
            group: "group".to_string(),
            modified: Some(SystemTime::UNIX_EPOCH),
            extension,
        }
    }

    #[test]
    fn glob_supports_wildcards_braces_classes_and_case_sensitivity() {
        assert!(glob_match("*.pdf", "Report.PDF"));
        assert!(!glob_match(r"\s*.pdf", "Report.PDF"));
        assert!(glob_match(r"\s*.PDF", "Report.PDF"));

        assert!(glob_match("*.{txt,toml,json,md}", "Cargo.toml"));
        assert!(glob_match("*.{txt,toml,json,md}", "README.MD"));
        assert!(!glob_match("*.{txt,toml,json,md}", "main.rs"));

        assert!(glob_match("file_[0-9]?.txt", "file_4a.txt"));
        assert!(!glob_match("file_[!0-9]?.txt", "file_4a.txt"));
        assert!(glob_match("file_[!0-9]?.txt", "file_xa.txt"));

        assert!(glob_match(r"\sMakefile", "Makefile"));
        assert!(!glob_match(r"\sMakefile", "makefile"));
    }

    #[test]
    fn url_rules_distinguish_directories_files_and_path_globs() {
        let file = dummy_entry("report.pdf", false);
        let dir = dummy_entry("projects", true);

        assert!(url_rule_matches("*.pdf", &file));
        assert!(!url_rule_matches("*.pdf", &dir));
        assert!(!url_rule_matches("*/", &file));
        assert!(url_rule_matches("*/", &dir));
        assert!(url_rule_matches("*/lsi_test/*.pdf", &file));
        assert!(url_rule_matches("*/lsi_test/*/", &dir));
    }

    #[test]
    fn mime_detection_covers_categories_and_text_vs_binary_fallback() {
        let dir = dummy_entry("folder", true);
        assert_eq!(detect_mime(&dir), "inode/directory");
        assert_eq!(detect_mime(&dummy_entry("photo.png", false)), "image/png");
        assert_eq!(detect_mime(&dummy_entry("clip.mp4", false)), "video/mp4");
        assert_eq!(detect_mime(&dummy_entry("song.flac", false)), "audio/flac");
        assert_eq!(
            detect_mime(&dummy_entry("book.pdf", false)),
            "application/pdf"
        );
        assert_eq!(
            detect_mime(&dummy_entry("data.json", false)),
            "application/json"
        );

        let base = std::env::temp_dir().join(format!("lsi_mime_test_{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&base);
        std::fs::create_dir_all(&base).unwrap();
        let text_path = base.join("unknown_ext.xyz");
        let bin_path = base.join("blob.xyz");
        std::fs::write(&text_path, "hello plain text\n").unwrap();
        std::fs::write(&bin_path, [0_u8, 1, 2, 3, 255]).unwrap();

        let mut text_entry = dummy_entry("unknown_ext.xyz", false);
        text_entry.path = text_path;
        let mut bin_entry = dummy_entry("blob.xyz", false);
        bin_entry.path = bin_path;

        assert_eq!(detect_mime(&text_entry), "text/plain");
        assert_eq!(detect_mime(&bin_entry), "application/octet-stream");

        let _ = std::fs::remove_dir_all(&base);
    }

    #[test]
    fn from_config_merges_prepend_replace_append_os_filter_and_warnings() {
        #[derive(Deserialize)]
        struct Wrapper {
            #[serde(default)]
            opener: HashMap<String, Vec<OpenerSpec>>,
            #[serde(default)]
            open: OpenConfig,
        }

        let current_os = if cfg!(target_os = "linux") {
            "linux"
        } else if cfg!(target_os = "macos") {
            "macos"
        } else if cfg!(target_os = "windows") {
            "windows"
        } else {
            "unix"
        };
        let other_os = if cfg!(windows) { "linux" } else { "windows" };

        let toml_raw = format!(
            r#"
[opener]
pdf = [
  {{ run = "zathura %s1", orphan = true, desc = "Zathura", for = "{current_os}" }},
  {{ run = "sumatra %1", desc = "Sumatra", for = "{other_os}" }},
]
play = [
  {{ run = "mpv %s", orphan = true, desc = "MPV" }},
]
empty_os = [
  {{ run = "only_other", for = "{other_os}" }},
]

[open]
prepend_rules = [
  {{ url = "*.pdf", use = ["pdf", "open"] }},
]
append_rules = [
  {{ mime = "video/*", use = "play" }},
  {{ name = "*.legacy", use = "missing_group" }},
]
"#
        );

        let parsed: Wrapper = toml::from_str(&toml_raw).unwrap();
        let (openers, warnings) = Openers::from_config(&parsed.opener, &parsed.open);
        assert_eq!(warnings.len(), 1);
        assert!(warnings[0].contains("missing_group"));

        // *.pdf matches prepend_rule -> Zathura (filtered to current OS) then built-in open
        let pdf_choices = openers.resolve_for_entry(&dummy_entry("manual.pdf", false));
        assert_eq!(pdf_choices.len(), 2);
        assert_eq!(pdf_choices[0].desc(), "Zathura");
        assert_eq!(pdf_choices[1], ResolvedOpener::BuiltinSystem);

        // text/* still hits built-in rule -> BuiltinEdit, BuiltinSystem
        let text_choices = openers.resolve_for_entry(&dummy_entry("notes.txt", false));
        assert_eq!(
            text_choices,
            vec![ResolvedOpener::BuiltinEdit, ResolvedOpener::BuiltinSystem]
        );

        // Built-in wildcard `*` matches before append_rules, unless user replaces `rules`
        let custom_open = OpenConfig {
            prepend_rules: Vec::new(),
            rules: Some(vec![OpenRule {
                url: None,
                mime: Some("video/*".to_string()),
                use_openers: UseList::Single("play".to_string()),
            }]),
            append_rules: Vec::new(),
        };
        let (replaced, rep_warn) = Openers::from_config(&parsed.opener, &custom_open);
        assert!(rep_warn.is_empty());
        let vid_choices = replaced.resolve_for_entry(&dummy_entry("movie.mp4", false));
        assert_eq!(vid_choices.len(), 1);
        assert_eq!(vid_choices[0].desc(), "MPV");
        // Directory still falls back to built-in open/edit in chooser even when rules replaced
        let dir_choices = replaced.resolve_for_entry(&dummy_entry("folder", true));
        assert_eq!(
            dir_choices,
            vec![ResolvedOpener::BuiltinSystem, ResolvedOpener::BuiltinEdit]
        );
    }

    #[test]
    fn command_expansion_handles_bulk_per_file_quoting_and_bare_commands() {
        let paths = vec![
            PathBuf::from("/tmp/dir one/a'b.pdf"),
            PathBuf::from("/tmp/dir two/c.pdf"),
        ];

        // Bulk %s escapes paths once
        let bulk = expand_command_invocations("mpv %s", &paths, false);
        assert_eq!(bulk.len(), 1);
        assert_eq!(
            bulk[0].0,
            "mpv '/tmp/dir one/a'\\''b.pdf' '/tmp/dir two/c.pdf'"
        );

        // Per-file %s1 invokes once per path
        let per_file = expand_command_invocations("zathura %s1", &paths, false);
        assert_eq!(per_file.len(), 2);
        assert_eq!(per_file[0].0, "zathura '/tmp/dir one/a'\\''b.pdf'");
        assert_eq!(per_file[1].0, "zathura '/tmp/dir two/c.pdf'");

        // %d expands parent directory
        let parent_dir = expand_command_invocations("echo %d1", &paths, false);
        assert_eq!(parent_dir.len(), 2);
        assert_eq!(parent_dir[0].0, "echo '/tmp/dir one'");

        // Unix "$@" passes all positional args; "$1" runs once per file
        let at_bulk = expand_command_invocations("nvim \"$@\"", &paths, false);
        assert_eq!(at_bulk.len(), 1);
        assert_eq!(at_bulk[0].1, paths);

        let one_per = expand_command_invocations("xdg-open \"$1\"", &paths, false);
        assert_eq!(one_per.len(), 2);
        assert_eq!(one_per[0].1, vec![paths[0].clone()]);
        assert_eq!(one_per[1].1, vec![paths[1].clone()]);

        // Bare command appends "$@" on Unix and %* on Windows
        let bare_unix = expand_command_invocations("bat", &paths, false);
        assert_eq!(bare_unix.len(), 1);
        assert_eq!(bare_unix[0].0, "bat \"$@\"");
        assert_eq!(bare_unix[0].1, paths);

        let win_paths = vec![PathBuf::from(r"C:\My Docs\a.pdf")];
        let win_cmd = expand_command_invocations("code %*", &win_paths, true);
        assert_eq!(win_cmd.len(), 1);
        assert_eq!(win_cmd[0].0, r#"code "C:\My Docs\a.pdf""#);
    }

    #[test]
    fn blocking_command_runs_in_target_cwd() {
        let root = std::env::temp_dir().join(format!("lsi_opener_cwd_{}", std::process::id()));
        let sub = root.join("nested");
        let _ = std::fs::remove_dir_all(&root);
        std::fs::create_dir_all(&sub).unwrap();
        let target = sub.join("note.txt");
        std::fs::write(&target, "hi\n").unwrap();
        let out_file = sub.join("pwd.txt");

        #[cfg(windows)]
        let script = format!("cd > \"{}\"", out_file.display());
        #[cfg(not(windows))]
        let script = format!("pwd > '{}'", out_file.display());

        run_blocking_command(&script, &[target], &sub).unwrap();
        let recorded = std::fs::read_to_string(&out_file).unwrap();
        let expected = std::fs::canonicalize(&sub).unwrap();
        let actual = std::fs::canonicalize(recorded.trim()).unwrap();
        assert_eq!(actual, expected);

        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn context_aware_quoting_prevents_quote_cancellation_and_windows_escapes() {
        let evil = vec![PathBuf::from("/tmp/a';touch /tmp/pwn;$(id)`id`$HOME\"b.pdf")];

        let single_quoted = expand_command_invocations("zathura '%s1'", &evil, false);
        assert_eq!(single_quoted.len(), 1);
        assert!(
            !single_quoted[0].0.starts_with("zathura ''"),
            "must not cancel surrounding single quotes: {}",
            single_quoted[0].0
        );
        assert_eq!(
            single_quoted[0].0,
            "zathura '/tmp/a'\\'';touch /tmp/pwn;$(id)`id`$HOME\"b.pdf'"
        );

        let double_quoted = expand_command_invocations("zathura \"%s1\"", &evil, false);
        assert_eq!(
            double_quoted[0].0,
            "zathura \"/tmp/a';touch /tmp/pwn;\\$(id)\\`id\\`\\$HOME\\\"b.pdf\""
        );

        #[cfg(unix)]
        {
            for template in ["printf '%s' %s1", "printf '%s' '%s1'", "printf '%s' \"%s1\""] {
                let expanded = expand_command_invocations(template, &evil, false);
                let out = build_shell_command(&expanded[0].0, &expanded[0].1)
                    .output()
                    .unwrap();
                assert!(out.status.success());
                assert_eq!(
                    String::from_utf8_lossy(&out.stdout),
                    evil[0].to_string_lossy()
                );
            }
        }

        // Windows trailing backslash, %VAR% neutralization, and pre-quoted %1
        let trailing_bs = vec![PathBuf::from(r"C:\")];
        let win_bs = expand_command_invocations("explorer %1", &trailing_bs, true);
        assert_eq!(win_bs[0].0, r#"explorer "C:\\""#);

        let win_prequoted = expand_command_invocations("code \"%1\"", &trailing_bs, true);
        assert_eq!(win_prequoted[0].0, r#"code "C:\\""#);

        let env_path = vec![PathBuf::from(r"C:\100%PATH%\a.pdf")];
        let win_env = expand_command_invocations("code %1", &env_path, true);
        assert_eq!(win_env[0].0, r#"code "C:\100"^%"PATH"^%"\a.pdf""#);
    }
}
