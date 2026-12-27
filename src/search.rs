use std::collections::VecDeque;
use std::fs;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{mpsc, Arc};
use std::thread;
use std::time::{Duration, Instant};

use crate::fs_entry::{build_file_entry, FileEntry, IdentityCache};

/// Maximum number of entries emitted by a single recursive search walk.
pub const MAX_SEARCH_ENTRIES: usize = 50_000;
/// Maximum directory depth descended during a recursive search walk.
pub const MAX_SEARCH_DEPTH: usize = 32;

const STREAM_BATCH_SIZE: usize = 256;
const STREAM_FLUSH_INTERVAL: Duration = Duration::from_millis(25);

/// A filesystem entry discovered by recursive search along with root-relative display paths.
#[derive(Debug, Clone)]
pub struct SearchEntry {
    pub entry: FileEntry,
    /// Full path relative to the search root using `/` separators (e.g. `"src/metadata/pdf.rs"`).
    pub rel_path: String,
    /// Parent directory relative to the search root with trailing `/` (e.g. `"src/metadata/"`),
    /// or empty for top-level entries directly inside the search root.
    pub rel_dir: String,
}

/// Request sent to the background [`SearchWorker`].
pub struct SearchRequest {
    pub generation: u64,
    pub root: PathBuf,
    pub show_hidden: bool,
    pub respect_gitignore: bool,
    pub cancel: Arc<AtomicBool>,
}

/// Streaming event emitted by the background [`SearchWorker`].
pub enum SearchEvent {
    Batch {
        generation: u64,
        entries: Vec<SearchEntry>,
    },
    Finished {
        generation: u64,
        truncated: bool,
    },
}

/// Cancellable background worker that walks directory trees breadth-first and streams results.
pub struct SearchWorker {
    tx: mpsc::Sender<SearchRequest>,
    rx: mpsc::Receiver<SearchEvent>,
}

impl Default for SearchWorker {
    fn default() -> Self {
        Self::new()
    }
}

impl SearchWorker {
    /// Spawns the background recursive search thread.
    pub fn new() -> Self {
        let (req_tx, req_rx) = mpsc::channel::<SearchRequest>();
        let (evt_tx, evt_rx) = mpsc::channel::<SearchEvent>();

        let _ = thread::Builder::new()
            .name("lsi-search".to_string())
            .spawn(move || {
                while let Ok(mut req) = req_rx.recv() {
                    // Coalesce queued requests so only the latest walk runs.
                    while let Ok(newer) = req_rx.try_recv() {
                        req = newer;
                    }
                    if req.cancel.load(Ordering::Relaxed) {
                        continue;
                    }
                    walk_directory(&req, &evt_tx);
                }
            });

        Self {
            tx: req_tx,
            rx: evt_rx,
        }
    }

    /// Submits a search request to the worker thread.
    pub fn request(&self, req: SearchRequest) {
        let _ = self.tx.send(req);
    }

    /// Drains all pending events emitted by the worker without blocking.
    pub fn drain_events(&self) -> Vec<SearchEvent> {
        let mut events = Vec::new();
        while let Ok(evt) = self.rx.try_recv() {
            events.push(evt);
        }
        events
    }
}

#[derive(Debug, Clone)]
struct GitignoreRule {
    pattern: String,
    negated: bool,
    dir_only: bool,
    anchored: bool,
}

#[derive(Debug, Clone)]
struct GitignoreScope {
    base_dir: PathBuf,
    rules: Vec<GitignoreRule>,
}

fn parse_gitignore_rule(raw_line: &str) -> Option<GitignoreRule> {
    let mut line = raw_line.strip_suffix('\r').unwrap_or(raw_line);
    if line.is_empty() {
        return None;
    }

    // Unescaped leading '#' starts a comment.
    if line.starts_with('#') {
        return None;
    }

    // Strip unescaped trailing spaces.
    let mut end = line.len();
    while end > 0 && line.as_bytes()[end - 1] == b' ' {
        let mut backslashes = 0_usize;
        let mut idx = end - 1;
        while idx > 0 && line.as_bytes()[idx - 1] == b'\\' {
            backslashes += 1;
            idx -= 1;
        }
        if backslashes % 2 == 1 {
            break;
        }
        end -= 1;
    }
    line = &line[..end];
    if line.is_empty() {
        return None;
    }

    let (negated, rest) = if let Some(stripped) = line.strip_prefix('!') {
        (true, stripped)
    } else if let Some(stripped) = line.strip_prefix(r"\#").or_else(|| line.strip_prefix(r"\!")) {
        // Preserve escaped leading '#' or '!' as literal characters.
        let lead = if line.starts_with(r"\#") { "#" } else { "!" };
        return Some(build_rule(&format!("{lead}{stripped}"), false));
    } else {
        (false, line)
    };

    if rest.is_empty() {
        return None;
    }

    Some(build_rule(rest, negated))
}

fn build_rule(raw_pattern: &str, negated: bool) -> GitignoreRule {
    let (dir_only, without_trailing) = if let Some(stripped) = raw_pattern.strip_suffix('/') {
        (true, stripped)
    } else {
        (false, raw_pattern)
    };

    let (anchored, clean_pattern) = if let Some(stripped) = without_trailing.strip_prefix('/') {
        (true, stripped)
    } else if without_trailing.contains('/') {
        (true, without_trailing)
    } else {
        (false, without_trailing)
    };

    GitignoreRule {
        pattern: clean_pattern.to_string(),
        negated,
        dir_only,
        anchored,
    }
}

fn load_gitignore_file(base_dir: &Path, file_path: &Path) -> Option<GitignoreScope> {
    let content = fs::read_to_string(file_path).ok()?;
    let rules: Vec<GitignoreRule> = content.lines().filter_map(parse_gitignore_rule).collect();
    if rules.is_empty() {
        return None;
    }
    Some(GitignoreScope {
        base_dir: base_dir.to_path_buf(),
        rules,
    })
}

fn load_initial_scopes(root: &Path) -> Vec<GitignoreScope> {
    let mut scopes = Vec::new();
    let mut repo_root: Option<PathBuf> = None;
    let mut chain = Vec::new();

    for ancestor in root.ancestors() {
        chain.push(ancestor.to_path_buf());
        if ancestor.join(".git").exists() {
            repo_root = Some(ancestor.to_path_buf());
            break;
        }
    }

    if let Some(repo) = repo_root {
        let exclude = repo.join(".git").join("info").join("exclude");
        if exclude.is_file() {
            if let Some(scope) = load_gitignore_file(&repo, &exclude) {
                scopes.push(scope);
            }
        }
        // Load .gitignore files from repo root down to parent(root); `root/.gitignore`
        // is also loaded by the BFS loop when visiting `root` (or here for direct clarity).
        for dir in chain.iter().rev() {
            let gi = dir.join(".gitignore");
            if gi.is_file() {
                if let Some(scope) = load_gitignore_file(dir, &gi) {
                    scopes.push(scope);
                }
            }
        }
    } else {
        let gi = root.join(".gitignore");
        if gi.is_file() {
            if let Some(scope) = load_gitignore_file(root, &gi) {
                scopes.push(scope);
            }
        }
    }

    scopes
}

fn normalize_rel_path(rel: &Path) -> String {
    rel.to_string_lossy().replace('\\', "/")
}

fn is_ignored(scopes: &[GitignoreScope], path: &Path, name: &str, is_dir: bool) -> bool {
    let mut ignored = false;
    for scope in scopes {
        let Ok(rel) = path.strip_prefix(&scope.base_dir) else {
            continue;
        };
        let rel_str = normalize_rel_path(rel);
        for rule in &scope.rules {
            if rule.dir_only && !is_dir {
                continue;
            }
            if rule.pattern.is_empty() {
                continue;
            }
            let matched = if rule.anchored {
                gitignore_glob_match(&rule.pattern, &rel_str)
            } else {
                gitignore_glob_match(&rule.pattern, name)
            };
            if matched {
                ignored = !rule.negated;
            }
        }
    }
    ignored
}

/// Matches a gitignore glob pattern supporting `*`, `?`, `[...]` classes, and `**`.
fn gitignore_glob_match(pattern: &str, text: &str) -> bool {
    let pat = pattern.as_bytes();
    let txt = text.as_bytes();
    let (plen, tlen) = (pat.len(), txt.len());
    let mut memo = vec![None; (plen + 1) * (tlen + 1)];
    glob_match_rec(pat, txt, 0, 0, &mut memo)
}

fn glob_match_rec(
    pat: &[u8],
    txt: &[u8],
    pi: usize,
    ti: usize,
    memo: &mut [Option<bool>],
) -> bool {
    let cols = txt.len() + 1;
    let key = pi * cols + ti;
    if let Some(cached) = memo[key] {
        return cached;
    }

    let result = if pi == pat.len() {
        ti == txt.len()
    } else if pat[pi] == b'*' && pi + 1 < pat.len() && pat[pi + 1] == b'*' {
        // Handle `**/` matching zero or more directories, or bare `**` matching anything.
        let mut next_pi = pi + 2;
        if next_pi < pat.len() && pat[next_pi] == b'/' {
            next_pi += 1;
            let mut matched = glob_match_rec(pat, txt, next_pi, ti, memo);
            if !matched {
                let mut scan = ti;
                while scan < txt.len() {
                    if txt[scan] == b'/' && glob_match_rec(pat, txt, next_pi, scan + 1, memo) {
                        matched = true;
                        break;
                    }
                    scan += 1;
                }
            }
            matched
        } else {
            glob_match_rec(pat, txt, next_pi, ti, memo)
                || (ti < txt.len() && glob_match_rec(pat, txt, pi, ti + 1, memo))
        }
    } else if pat[pi] == b'*' {
        // Single `*` does not cross path separators.
        glob_match_rec(pat, txt, pi + 1, ti, memo)
            || (ti < txt.len() && txt[ti] != b'/' && glob_match_rec(pat, txt, pi, ti + 1, memo))
    } else if pat[pi] == b'?' {
        ti < txt.len() && txt[ti] != b'/' && glob_match_rec(pat, txt, pi + 1, ti + 1, memo)
    } else if pat[pi] == b'\\' && pi + 1 < pat.len() {
        ti < txt.len() && txt[ti] == pat[pi + 1] && glob_match_rec(pat, txt, pi + 2, ti + 1, memo)
    } else if pat[pi] == b'[' {
        if let Some((matched_char, next_pi)) = match_char_class(pat, pi, txt.get(ti).copied()) {
            matched_char && glob_match_rec(pat, txt, next_pi, ti + 1, memo)
        } else {
            ti < txt.len() && txt[ti] == b'[' && glob_match_rec(pat, txt, pi + 1, ti + 1, memo)
        }
    } else {
        ti < txt.len() && txt[ti] == pat[pi] && glob_match_rec(pat, txt, pi + 1, ti + 1, memo)
    };

    memo[key] = Some(result);
    result
}

fn match_char_class(pat: &[u8], start: usize, ch: Option<u8>) -> Option<(bool, usize)> {
    let ch = ch?;
    if ch == b'/' {
        return None;
    }
    let mut i = start + 1;
    if i >= pat.len() {
        return None;
    }
    let negated = pat[i] == b'!' || pat[i] == b'^';
    if negated {
        i += 1;
    }

    let mut matched = false;
    let first_idx = i;
    while i < pat.len() {
        if pat[i] == b']' && i > first_idx {
            return Some((if negated { !matched } else { matched }, i + 1));
        }
        let lo = if pat[i] == b'\\' && i + 1 < pat.len() {
            i += 1;
            pat[i]
        } else {
            pat[i]
        };
        if i + 2 < pat.len() && pat[i + 1] == b'-' && pat[i + 2] != b']' {
            i += 2;
            let hi = if pat[i] == b'\\' && i + 1 < pat.len() {
                i += 1;
                pat[i]
            } else {
                pat[i]
            };
            if lo <= ch && ch <= hi {
                matched = true;
            }
        } else if ch == lo {
            matched = true;
        }
        i += 1;
    }
    None
}

fn walk_directory(req: &SearchRequest, evt_tx: &mpsc::Sender<SearchEvent>) {
    let initial_scopes = if req.respect_gitignore {
        Arc::new(load_initial_scopes(&req.root))
    } else {
        Arc::new(Vec::new())
    };

    let mut queue: VecDeque<(PathBuf, usize, Arc<Vec<GitignoreScope>>)> = VecDeque::new();
    queue.push_back((req.root.clone(), 0, initial_scopes));

    let mut cache = IdentityCache::new();
    let mut batch: Vec<SearchEntry> = Vec::with_capacity(STREAM_BATCH_SIZE);
    let mut emitted = 0_usize;
    let mut truncated = false;
    let mut last_flush = Instant::now();

    while let Some((dir, depth, parent_scopes)) = queue.pop_front() {
        if req.cancel.load(Ordering::Relaxed) {
            return;
        }

        let scopes = if req.respect_gitignore && depth > 0 {
            let gi = dir.join(".gitignore");
            if gi.is_file() {
                if let Some(new_scope) = load_gitignore_file(&dir, &gi) {
                    let mut cloned = (*parent_scopes).clone();
                    cloned.push(new_scope);
                    Arc::new(cloned)
                } else {
                    parent_scopes
                }
            } else {
                parent_scopes
            }
        } else {
            parent_scopes
        };

        let Ok(read_dir) = fs::read_dir(&dir) else {
            continue;
        };

        let mut children: Vec<(String, PathBuf)> = read_dir
            .filter_map(Result::ok)
            .map(|de| (de.file_name().to_string_lossy().into_owned(), de.path()))
            .collect();
        children.sort_by_key(|a| a.0.to_ascii_lowercase());

        for (name, path) in children {
            if req.cancel.load(Ordering::Relaxed) {
                return;
            }
            if name == ".git" {
                continue;
            }
            let Some(entry) = build_file_entry(name, path, &mut cache) else {
                continue;
            };
            if !req.show_hidden && entry.is_hidden {
                continue;
            }
            if req.respect_gitignore && is_ignored(&scopes, &entry.path, &entry.name, entry.is_dir)
            {
                continue;
            }

            let rel_path = entry
                .path
                .strip_prefix(&req.root)
                .map(normalize_rel_path)
                .unwrap_or_else(|_| entry.name.clone());
            let rel_dir = match rel_path.rfind('/') {
                Some(idx) => rel_path[..=idx].to_string(),
                None => String::new(),
            };

            let should_descend = entry.is_dir && !entry.is_symlink && depth + 1 < MAX_SEARCH_DEPTH;
            let child_dir = if should_descend {
                Some(entry.path.clone())
            } else {
                None
            };

            batch.push(SearchEntry {
                entry,
                rel_path,
                rel_dir,
            });
            emitted += 1;

            if let Some(sub) = child_dir {
                queue.push_back((sub, depth + 1, Arc::clone(&scopes)));
            }

            if batch.len() >= STREAM_BATCH_SIZE || last_flush.elapsed() >= STREAM_FLUSH_INTERVAL {
                if evt_tx
                    .send(SearchEvent::Batch {
                        generation: req.generation,
                        entries: std::mem::take(&mut batch),
                    })
                    .is_err()
                {
                    return;
                }
                last_flush = Instant::now();
            }

            if emitted >= MAX_SEARCH_ENTRIES {
                truncated = true;
                break;
            }
        }

        if truncated {
            break;
        }
    }

    if req.cancel.load(Ordering::Relaxed) {
        return;
    }

    if !batch.is_empty() {
        let _ = evt_tx.send(SearchEvent::Batch {
            generation: req.generation,
            entries: batch,
        });
    }
    let _ = evt_tx.send(SearchEvent::Finished {
        generation: req.generation,
        truncated,
    });
}

/// Scores how well `query` matches `item` using ranked substring + fuzzy matching.
///
/// Whitespace-separated terms must all match; returns `None` if any term fails.
/// Empty/whitespace-only queries return `Some(0)`.
pub fn score_match(query: &str, item: &SearchEntry) -> Option<i32> {
    let trimmed = query.trim();
    if trimmed.is_empty() {
        return Some(0);
    }

    let name_lower = item.entry.name.to_ascii_lowercase();
    let rel_lower = item.rel_path.to_ascii_lowercase();
    let name_start = rel_lower.len().saturating_sub(name_lower.len());

    let mut total = 0_i32;
    for term in trimmed.split_ascii_whitespace() {
        let term_lower = term.to_ascii_lowercase();
        let term_score = score_term(&term_lower, &name_lower, &rel_lower, name_start)?;
        total = total.saturating_add(term_score);
    }
    Some(total)
}

fn score_term(term: &str, name_lower: &str, rel_lower: &str, name_start: usize) -> Option<i32> {
    if name_lower == term {
        return Some(10_000);
    }
    if name_lower.starts_with(term) {
        let len_penalty = (name_lower.len() - term.len()).min(500) as i32;
        return Some(8_000 - len_penalty);
    }
    if let Some(pos) = name_lower.find(term) {
        let pos_penalty = (pos.min(200) * 8) as i32;
        let len_penalty = (name_lower.len() - term.len()).min(500) as i32;
        return Some(6_000 - pos_penalty - len_penalty);
    }
    if let Some(pos) = rel_lower.find(term) {
        let pos_penalty = (pos.min(200) * 4) as i32;
        let len_penalty = (rel_lower.len() - term.len()).min(500) as i32;
        return Some(4_000 - pos_penalty - len_penalty);
    }

    let rel_score = fuzzy_subsequence_score(term, rel_lower, name_start);
    let name_score = fuzzy_subsequence_score(term, name_lower, 0);
    match (rel_score, name_score) {
        (Some(a), Some(b)) => Some(a.max(b)),
        (Some(a), None) => Some(a),
        (None, Some(b)) => Some(b),
        (None, None) => None,
    }
}

fn fuzzy_subsequence_score(term: &str, text: &str, name_start: usize) -> Option<i32> {
    let t_bytes = term.as_bytes();
    let s_bytes = text.as_bytes();
    if t_bytes.is_empty() {
        return Some(0);
    }

    let mut ti = 0_usize;
    let mut prev_match: Option<usize> = None;
    let mut score = 1_000_i32;

    for (si, &sb) in s_bytes.iter().enumerate() {
        if sb != t_bytes[ti] {
            continue;
        }
        if let Some(prev) = prev_match {
            let gap = si - prev - 1;
            if gap == 0 {
                score += 15;
            } else {
                score -= (gap.min(50) * 2) as i32;
            }
        }
        let is_boundary = si == 0
            || matches!(
                s_bytes[si - 1],
                b'/' | b'\\' | b'_' | b'-' | b'.' | b' '
            );
        if is_boundary {
            score += 20;
        }
        if si >= name_start {
            score += 10;
        }
        prev_match = Some(si);
        ti += 1;
        if ti == t_bytes.len() {
            let extra = s_bytes.len().saturating_sub(t_bytes.len()).min(300) as i32;
            return Some(score - extra);
        }
    }

    None
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::time::SystemTime;

    fn make_search_entry(rel_path: &str, is_dir: bool) -> SearchEntry {
        let normalized = rel_path.replace('\\', "/");
        let (rel_dir, name) = match normalized.rfind('/') {
            Some(idx) => (normalized[..=idx].to_string(), normalized[idx + 1..].to_string()),
            None => (String::new(), normalized.clone()),
        };
        SearchEntry {
            entry: FileEntry {
                name,
                path: PathBuf::from(rel_path),
                is_dir,
                is_symlink: false,
                symlink_target: None,
                symlink_broken: false,
                is_executable: false,
                is_hidden: false,
                size: 0,
                mode: if is_dir { 0o040_755 } else { 0o100_644 },
                uid: 0,
                gid: 0,
                owner: "user".to_string(),
                group: "user".to_string(),
                modified: Some(SystemTime::UNIX_EPOCH),
                extension: String::new(),
            },
            rel_path: normalized,
            rel_dir,
        }
    }

    fn collect_walk(root: &Path, show_hidden: bool, respect_gitignore: bool) -> (Vec<String>, bool) {
        let (tx, rx) = mpsc::channel();
        let req = SearchRequest {
            generation: 1,
            root: root.to_path_buf(),
            show_hidden,
            respect_gitignore,
            cancel: Arc::new(AtomicBool::new(false)),
        };
        walk_directory(&req, &tx);

        let mut paths = Vec::new();
        let mut truncated = false;
        while let Ok(evt) = rx.try_recv() {
            match evt {
                SearchEvent::Batch { entries, .. } => {
                    paths.extend(entries.into_iter().map(|e| e.rel_path));
                }
                SearchEvent::Finished { truncated: t, .. } => {
                    truncated = t;
                }
            }
        }
        paths.sort();
        (paths, truncated)
    }

    #[test]
    fn score_match_ranks_exact_prefix_substring_path_and_fuzzy() {
        let exact = make_search_entry("src/pdf.rs", false);
        let prefix = make_search_entry("src/pdf_reader.rs", false);
        let name_sub = make_search_entry("src/my_pdf_tool.rs", false);
        let path_sub = make_search_entry("src/pdf_dir/mod.rs", false);
        let fuzzy = make_search_entry("src/p_d_file.rs", false);
        let no_match = make_search_entry("src/main.rs", false);

        let s_exact = score_match("pdf.rs", &exact).unwrap();
        let s_prefix = score_match("pdf", &make_search_entry("src/pdf_x", false)).unwrap();
        let s_exact_short = score_match("pdf", &make_search_entry("src/pdf", false)).unwrap();
        let s_name_sub = score_match("pdf", &name_sub).unwrap();
        let s_path_sub = score_match("pdf", &path_sub).unwrap();
        let s_fuzzy = score_match("pdf", &fuzzy).unwrap();

        assert_eq!(s_exact, 10_000);
        assert!(s_exact_short > s_prefix);
        assert!(s_prefix > s_name_sub);
        assert!(s_name_sub > s_path_sub);
        assert!(s_path_sub > s_fuzzy);
        assert!(score_match("pdf", &no_match).is_none());
        assert!(score_match("pdf", &prefix).unwrap() > s_name_sub);

        // Multi-term query requires all terms to match.
        let nested = make_search_entry("src/metadata/pdf.rs", false);
        assert!(score_match("meta pdf", &nested).is_some());
        assert!(score_match("meta nonexistent", &nested).is_none());
        assert_eq!(score_match("   ", &nested), Some(0));
    }

    #[test]
    fn gitignore_rules_and_nested_scopes_filter_correctly() {
        let base = std::env::temp_dir().join(format!("lsi_search_gi_{}", std::process::id()));
        let _ = fs::remove_dir_all(&base);
        fs::create_dir_all(base.join(".git/info")).unwrap();
        fs::create_dir_all(base.join("target/debug")).unwrap();
        fs::create_dir_all(base.join("src/gen")).unwrap();
        fs::create_dir_all(base.join("sub")).unwrap();

        fs::write(
            base.join(".gitignore"),
            "# comment\n*.log\n!important.log\ntarget/\n/root_only.txt\n**/gen/*.rs\n",
        )
        .unwrap();
        fs::write(base.join("sub/.gitignore"), "local.tmp\n").unwrap();

        fs::write(base.join("app.log"), "x").unwrap();
        fs::write(base.join("important.log"), "x").unwrap();
        fs::write(base.join("root_only.txt"), "x").unwrap();
        fs::write(base.join("sub/root_only.txt"), "x").unwrap();
        fs::write(base.join("sub/local.tmp"), "x").unwrap();
        fs::write(base.join("sub/keep.txt"), "x").unwrap();
        fs::write(base.join("target/debug/bin"), "x").unwrap();
        fs::write(base.join("src/gen/auto.rs"), "x").unwrap();
        fs::write(base.join("src/main.rs"), "x").unwrap();
        fs::write(base.join(".secret"), "x").unwrap();

        // With gitignore on and show_hidden off
        let (ignored_paths, truncated) = collect_walk(&base, false, true);
        assert!(!truncated);
        assert!(!ignored_paths.contains(&".git".to_string()));
        assert!(!ignored_paths.contains(&".secret".to_string()));
        assert!(!ignored_paths.contains(&"app.log".to_string()));
        assert!(ignored_paths.contains(&"important.log".to_string()));
        assert!(!ignored_paths.contains(&"root_only.txt".to_string()));
        assert!(ignored_paths.contains(&"sub/root_only.txt".to_string()));
        assert!(!ignored_paths.contains(&"sub/local.tmp".to_string()));
        assert!(ignored_paths.contains(&"sub/keep.txt".to_string()));
        assert!(!ignored_paths.contains(&"target".to_string()));
        assert!(!ignored_paths.contains(&"src/gen/auto.rs".to_string()));
        assert!(ignored_paths.contains(&"src/main.rs".to_string()));

        // With gitignore off and show_hidden on, .git is still excluded while ignored/hidden appear
        let (all_paths, _) = collect_walk(&base, true, false);
        assert!(!all_paths.contains(&".git".to_string()));
        assert!(all_paths.contains(&".secret".to_string()));
        assert!(all_paths.contains(&"app.log".to_string()));
        assert!(all_paths.contains(&"target/debug/bin".to_string()));
        assert!(all_paths.contains(&"src/gen/auto.rs".to_string()));

        let _ = fs::remove_dir_all(&base);
    }

    #[cfg(unix)]
    #[test]
    fn walker_does_not_loop_on_symlink_cycles() {
        let base = std::env::temp_dir().join(format!("lsi_search_loop_{}", std::process::id()));
        let _ = fs::remove_dir_all(&base);
        fs::create_dir_all(base.join("sub")).unwrap();
        fs::write(base.join("sub/file.txt"), "hi").unwrap();
        std::os::unix::fs::symlink(&base, base.join("sub/loop_back")).unwrap();

        let (paths, truncated) = collect_walk(&base, false, true);
        assert!(!truncated);
        assert!(paths.contains(&"sub/file.txt".to_string()));
        assert!(paths.contains(&"sub/loop_back".to_string()));

        let _ = fs::remove_dir_all(&base);
    }

    #[test]
    fn search_worker_streams_and_respects_cancellation() {
        let base = std::env::temp_dir().join(format!("lsi_search_worker_{}", std::process::id()));
        let _ = fs::remove_dir_all(&base);
        fs::create_dir_all(base.join("a/b")).unwrap();
        fs::write(base.join("a/b/needle.rs"), "fn main() {}").unwrap();

        let worker = SearchWorker::new();
        let cancelled = Arc::new(AtomicBool::new(true));
        worker.request(SearchRequest {
            generation: 1,
            root: base.clone(),
            show_hidden: false,
            respect_gitignore: true,
            cancel: cancelled,
        });

        let active_cancel = Arc::new(AtomicBool::new(false));
        worker.request(SearchRequest {
            generation: 2,
            root: base.clone(),
            show_hidden: false,
            respect_gitignore: true,
            cancel: active_cancel,
        });

        let deadline = Instant::now() + Duration::from_secs(3);
        let mut found = Vec::new();
        let mut finished = false;
        while Instant::now() < deadline && !finished {
            for evt in worker.drain_events() {
                match evt {
                    SearchEvent::Batch {
                        generation: 2,
                        entries,
                    } => {
                        found.extend(entries.into_iter().map(|e| e.rel_path));
                    }
                    SearchEvent::Finished { generation: 2, .. } => {
                        finished = true;
                    }
                    _ => {}
                }
            }
            if !finished {
                thread::sleep(Duration::from_millis(10));
            }
        }
        assert!(finished);
        assert!(found.contains(&"a/b/needle.rs".to_string()));

        let _ = fs::remove_dir_all(&base);
    }
}
