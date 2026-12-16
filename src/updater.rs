use std::cmp::Ordering;
use std::fs;
use std::io::{self, Write};
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};

use anyhow::{bail, Context, Result};

/// Compile-time crate version from `Cargo.toml`.
pub const CURRENT_VERSION: &str = env!("CARGO_PKG_VERSION");

const LATEST_RELEASE_URL: &str = "https://github.com/aissasell/lsi/releases/latest";
const RELEASE_TAG_PREFIX: &str = "https://github.com/aissasell/lsi/releases/tag/";
const RELEASE_DOWNLOAD_BASE: &str = "https://github.com/aissasell/lsi/releases/download";
const CARGO_INSTALL_CMD: &str = "cargo install --git https://github.com/aissasell/lsi.git --force";

fn random_hex_16() -> String {
    use std::collections::hash_map::RandomState;
    use std::hash::BuildHasher;

    let a = RandomState::new().hash_one(std::process::id());
    let nanos = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0_u128, |d| d.as_nanos());
    let b = RandomState::new().hash_one(nanos);
    format!("{a:016x}{b:016x}")
}

/// Detected installation origin used to decide between self-updating or showing package-manager instructions.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum InstallMethod {
    DnfRpm,
    AptDeb,
    Pacman,
    Homebrew,
    Nix,
    Cargo,
    LocalBuild,
    Standalone,
}

impl InstallMethod {
    fn label(self) -> &'static str {
        match self {
            Self::DnfRpm => "dnf/RPM",
            Self::AptDeb => "apt/dpkg",
            Self::Pacman => "pacman",
            Self::Homebrew => "Homebrew",
            Self::Nix => "Nix",
            Self::Cargo => "Cargo",
            Self::LocalBuild => "local source build",
            Self::Standalone => "standalone binary",
        }
    }

    /// Actionable update instruction printed when an update is available.
    pub const fn update_hint(self) -> &'static str {
        match self {
            Self::Standalone => "run 'lsi --update'",
            Self::DnfRpm => "run 'sudo dnf upgrade lsi'",
            Self::AptDeb => "run 'sudo apt update && sudo apt upgrade lsi'",
            Self::Pacman => "run 'sudo pacman -Syu lsi'",
            Self::Homebrew => "run 'brew upgrade lsi'",
            Self::Nix => "update via your Nix configuration/profile",
            Self::Cargo => "run 'cargo install --git https://github.com/aissasell/lsi.git --force'",
            Self::LocalBuild => "run 'git pull && cargo build --release'",
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
struct SemVer {
    major: u64,
    minor: u64,
    patch: u64,
    pre: Option<String>,
}

impl SemVer {
    fn parse(raw: &str) -> Option<Self> {
        let trimmed = raw.trim().strip_prefix('v').unwrap_or(raw.trim());
        let without_build = trimmed.split('+').next()?;
        let (core, pre) = match without_build.split_once('-') {
            Some((c, p)) if !p.is_empty() => (c, Some(p.to_string())),
            Some((c, _)) => (c, None),
            None => (without_build, None),
        };
        let mut parts = core.split('.');
        let major = parts.next()?.parse().ok()?;
        let minor = parts.next()?.parse().ok()?;
        let patch = parts.next()?.parse().ok()?;
        if parts.next().is_some() {
            return None;
        }
        Some(Self {
            major,
            minor,
            patch,
            pre,
        })
    }
}

impl Ord for SemVer {
    fn cmp(&self, other: &Self) -> Ordering {
        (self.major, self.minor, self.patch)
            .cmp(&(other.major, other.minor, other.patch))
            .then_with(|| compare_prerelease(self.pre.as_deref(), other.pre.as_deref()))
    }
}

impl PartialOrd for SemVer {
    fn partial_cmp(&self, other: &Self) -> Option<Ordering> {
        Some(self.cmp(other))
    }
}

fn compare_prerelease(a: Option<&str>, b: Option<&str>) -> Ordering {
    match (a, b) {
        (None, None) => Ordering::Equal,
        (None, Some(_)) => Ordering::Greater,
        (Some(_), None) => Ordering::Less,
        (Some(pa), Some(pb)) => {
            let mut ia = pa.split('.');
            let mut ib = pb.split('.');
            loop {
                match (ia.next(), ib.next()) {
                    (None, None) => return Ordering::Equal,
                    (None, Some(_)) => return Ordering::Less,
                    (Some(_), None) => return Ordering::Greater,
                    (Some(sa), Some(sb)) => {
                        let ord = match (sa.parse::<u64>(), sb.parse::<u64>()) {
                            (Ok(na), Ok(nb)) => na.cmp(&nb),
                            (Ok(_), Err(_)) => Ordering::Less,
                            (Err(_), Ok(_)) => Ordering::Greater,
                            (Err(_), Err(_)) => sa.cmp(sb),
                        };
                        if ord != Ordering::Equal {
                            return ord;
                        }
                    }
                }
            }
        }
    }
}

struct ReleaseTarget {
    triple: &'static str,
    archive_ext: &'static str,
    binary_name: &'static str,
}

const fn current_release_target() -> Option<ReleaseTarget> {
    if cfg!(all(target_os = "linux", target_arch = "x86_64")) {
        Some(ReleaseTarget {
            triple: "x86_64-unknown-linux-gnu",
            archive_ext: "tar.xz",
            binary_name: "lsi",
        })
    } else if cfg!(all(target_os = "linux", target_arch = "aarch64")) {
        Some(ReleaseTarget {
            triple: "aarch64-unknown-linux-gnu",
            archive_ext: "tar.xz",
            binary_name: "lsi",
        })
    } else if cfg!(all(target_os = "macos", target_arch = "x86_64")) {
        Some(ReleaseTarget {
            triple: "x86_64-apple-darwin",
            archive_ext: "tar.xz",
            binary_name: "lsi",
        })
    } else if cfg!(all(target_os = "macos", target_arch = "aarch64")) {
        Some(ReleaseTarget {
            triple: "aarch64-apple-darwin",
            archive_ext: "tar.xz",
            binary_name: "lsi",
        })
    } else if cfg!(all(target_os = "windows", target_arch = "x86_64")) {
        Some(ReleaseTarget {
            triple: "x86_64-pc-windows-msvc",
            archive_ext: "zip",
            binary_name: "lsi.exe",
        })
    } else {
        None
    }
}

struct TempDirGuard {
    path: PathBuf,
}

impl TempDirGuard {
    fn create(prefix: &str) -> Result<Self> {
        let base = std::env::temp_dir();
        for _ in 0..16 {
            let path = base.join(format!("{prefix}_{}_{}", std::process::id(), random_hex_16()));
            let mut builder = fs::DirBuilder::new();
            #[cfg(unix)]
            {
                use std::os::unix::fs::DirBuilderExt;
                builder.mode(0o700);
            }
            match builder.create(&path) {
                Ok(()) => return Ok(Self { path }),
                Err(err) if err.kind() == io::ErrorKind::AlreadyExists => continue,
                Err(err) => {
                    return Err(err).with_context(|| {
                        format!("Failed to create temporary directory {}", path.display())
                    });
                }
            }
        }
        bail!(
            "Failed to create unique temporary directory in {}",
            base.display()
        )
    }
}

impl Drop for TempDirGuard {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.path);
    }
}

/// Prints `lsi <version>` and silently checks for a newer GitHub release (3s timeout).
pub fn run_version() -> Result<()> {
    println!("lsi {CURRENT_VERSION}");
    let _ = io::stdout().flush();

    if let Ok(latest_tag) = fetch_latest_tag(3) {
        let latest_clean = latest_tag.trim_start_matches('v');
        if let (Some(current_ver), Some(latest_ver)) = (
            SemVer::parse(CURRENT_VERSION),
            SemVer::parse(latest_clean),
        ) {
            if latest_ver > current_ver {
                let method = std::env::current_exe()
                    .ok()
                    .map(|p| detect_install_method(&p))
                    .unwrap_or(InstallMethod::Standalone);
                println!(
                    "Update available: {CURRENT_VERSION} -> {latest_clean} ({})",
                    method.update_hint()
                );
            }
        }
    }

    Ok(())
}

/// Updates `lsi` to the latest release for standalone installs, or prints package-manager guidance otherwise.
pub fn run_update() -> Result<()> {
    let exe_path = std::env::current_exe().context("Failed to locate current executable")?;
    let method = detect_install_method(&exe_path);

    let latest_tag =
        fetch_latest_tag(15).context("Failed to check latest release on GitHub")?;
    if !is_valid_release_tag(&latest_tag) {
        bail!("Refusing invalid release tag '{latest_tag}'");
    }
    let latest_clean = latest_tag.trim_start_matches('v');

    let current_ver = SemVer::parse(CURRENT_VERSION)
        .with_context(|| format!("Invalid built-in version '{CURRENT_VERSION}'"))?;
    let latest_ver = SemVer::parse(latest_clean)
        .with_context(|| format!("Unrecognized remote release tag '{latest_tag}'"))?;

    if latest_ver <= current_ver {
        println!("lsi {CURRENT_VERSION} is already up to date (latest: {latest_clean}).");
        return Ok(());
    }

    if method != InstallMethod::Standalone {
        println!("Update available: {CURRENT_VERSION} -> {latest_clean}");
        println!(
            "lsi ({}) appears to be managed via {}.",
            exe_path.display(),
            method.label()
        );
        println!("To update cleanly, {}.", method.update_hint());
        return Ok(());
    }

    let Some(target) = current_release_target() else {
        bail!(
            "No prebuilt release archive matches {}/{}. Update from source via: {CARGO_INSTALL_CMD}",
            std::env::consts::OS,
            std::env::consts::ARCH
        );
    };

    let archive_name = format!("lsi-{}.{}", target.triple, target.archive_ext);
    let archive_url = format!("{RELEASE_DOWNLOAD_BASE}/{latest_tag}/{archive_name}");
    let checksum_url = format!("{archive_url}.sha256");

    println!("Updating lsi {CURRENT_VERSION} -> {latest_clean} ({})...", target.triple);

    let work = TempDirGuard::create("lsi_self_update")?;
    let archive_path = work.path.join(&archive_name);
    let checksum_path = work.path.join(format!("{archive_name}.sha256"));
    let extract_dir = work.path.join("extracted");
    fs::create_dir_all(&extract_dir)?;

    download_file(&checksum_url, &checksum_path)
        .with_context(|| format!("Failed to download checksum {checksum_url}"))?;
    let checksum_raw = fs::read_to_string(&checksum_path)
        .with_context(|| format!("Failed to read {}", checksum_path.display()))?;
    let expected_sha256 = parse_sha256_file(&checksum_raw)
        .with_context(|| format!("Malformed SHA-256 checksum file from {checksum_url}"))?;

    download_file(&archive_url, &archive_path)
        .with_context(|| format!("Failed to download archive {archive_url}"))?;
    let archive_bytes = fs::read(&archive_path)
        .with_context(|| format!("Failed to read downloaded archive {}", archive_path.display()))?;
    let actual_sha256 = sha256_hex(&archive_bytes);

    if actual_sha256 != expected_sha256 {
        bail!(
            "SHA-256 verification failed for {archive_name} (expected {expected_sha256}, got {actual_sha256})"
        );
    }

    let extracted_bin = extract_binary(
        &archive_path,
        target.archive_ext,
        target.binary_name,
        &extract_dir,
    )?;

    replace_executable(&extracted_bin, &exe_path)?;
    println!(
        "Updated lsi {CURRENT_VERSION} -> {latest_clean} ({})",
        exe_path.display()
    );
    Ok(())
}

fn is_valid_release_tag(tag: &str) -> bool {
    !tag.is_empty()
        && tag.len() <= 64
        && tag != "."
        && !tag.contains("..")
        && tag
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'.' | b'_' | b'-'))
        && SemVer::parse(tag).is_some()
}

/// Extracts and validates the release tag from a redirected GitHub `/releases/tag/<tag>` URL.
pub fn extract_tag_from_release_url(url: &str) -> Option<String> {
    let rest = url.trim().strip_prefix(RELEASE_TAG_PREFIX)?;
    let tag = rest.split(['?', '#']).next()?.trim_end_matches('/').trim();
    if is_valid_release_tag(tag) {
        Some(tag.to_string())
    } else {
        None
    }
}

/// Parses the lowercase 64-character SHA-256 hex digest from a `.sha256` checksum file.
pub fn parse_sha256_file(content: &str) -> Option<String> {
    let token = content.split_whitespace().next()?;
    if token.len() == 64 && token.bytes().all(|b| b.is_ascii_hexdigit()) {
        Some(token.to_ascii_lowercase())
    } else {
        None
    }
}

/// Classifies an executable path using filesystem layout heuristics (`Nix`, `Homebrew`, `Cargo`, `LocalBuild`).
pub fn classify_install_path(
    exe_path: &Path,
    cargo_home: Option<&Path>,
    home_dir: Option<&Path>,
) -> Option<InstallMethod> {
    let normalized = exe_path.to_string_lossy().replace('\\', "/");

    if normalized.starts_with("/nix/store/") {
        return Some(InstallMethod::Nix);
    }
    if normalized.starts_with("/opt/homebrew/")
        || normalized.starts_with("/usr/local/Cellar/")
        || normalized.starts_with("/home/linuxbrew/.linuxbrew/")
    {
        return Some(InstallMethod::Homebrew);
    }

    if let Some(cargo_bin) = cargo_home.map(|p| p.join("bin")) {
        if exe_path.parent() == Some(cargo_bin.as_path()) {
            return Some(InstallMethod::Cargo);
        }
    }
    if let Some(default_cargo_bin) = home_dir.map(|h| h.join(".cargo").join("bin")) {
        if exe_path.parent() == Some(default_cargo_bin.as_path()) {
            return Some(InstallMethod::Cargo);
        }
    }

    if let Some(profile_dir) = exe_path.parent() {
        let profile_name = profile_dir.file_name().and_then(|n| n.to_str());
        if matches!(profile_name, Some("debug" | "release")) {
            if let Some(target_dir) = profile_dir.parent() {
                if target_dir.file_name().and_then(|n| n.to_str()) == Some("target") {
                    if let Some(repo_root) = target_dir.parent() {
                        if repo_root.join("Cargo.toml").is_file() {
                            return Some(InstallMethod::LocalBuild);
                        }
                    }
                }
            }
        }
    }

    None
}

/// Detects how the running `lsi` binary was installed.
pub fn detect_install_method(exe_path: &Path) -> InstallMethod {
    let cargo_home = std::env::var_os("CARGO_HOME")
        .filter(|v| !v.is_empty())
        .map(PathBuf::from);
    let home_dir = std::env::var_os("HOME")
        .filter(|v| !v.is_empty())
        .or_else(|| std::env::var_os("USERPROFILE").filter(|v| !v.is_empty()))
        .map(PathBuf::from);

    if let Some(method) =
        classify_install_path(exe_path, cargo_home.as_deref(), home_dir.as_deref())
    {
        return method;
    }

    let canonical = fs::canonicalize(exe_path).ok();
    if let Some(ref canon) = canonical {
        if let Some(method) =
            classify_install_path(canon, cargo_home.as_deref(), home_dir.as_deref())
        {
            return method;
        }
    }

    #[cfg(target_os = "linux")]
    {
        let mut candidates = vec![exe_path];
        if let Some(ref canon) = canonical {
            if canon.as_path() != exe_path {
                candidates.push(canon.as_path());
            }
        }
        for candidate in candidates {
            if command_succeeds("rpm", &[std::ffi::OsStr::new("-qf"), candidate.as_os_str()]) {
                return InstallMethod::DnfRpm;
            }
            if command_succeeds(
                "dpkg-query",
                &[std::ffi::OsStr::new("-S"), candidate.as_os_str()],
            ) {
                return InstallMethod::AptDeb;
            }
            if command_succeeds(
                "pacman",
                &[std::ffi::OsStr::new("-Qo"), candidate.as_os_str()],
            ) {
                return InstallMethod::Pacman;
            }
        }
    }

    InstallMethod::Standalone
}

#[cfg(target_os = "linux")]
fn command_succeeds(program: &str, args: &[&std::ffi::OsStr]) -> bool {
    Command::new(program)
        .args(args)
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .status()
        .is_ok_and(|s| s.success())
}

fn fetch_latest_tag(timeout_secs: u64) -> Result<String> {
    let timeout_str = timeout_secs.to_string();

    #[cfg(not(windows))]
    {
        let output = Command::new("curl")
            .args([
                "-fsSL",
                "--globoff",
                "--proto",
                "=https",
                "--proto-redir",
                "=https",
                "--tlsv1.2",
                "--max-redirs",
                "5",
                "--connect-timeout",
                &timeout_str,
                "--max-time",
                &timeout_str,
                "-o",
                "/dev/null",
                "-w",
                "%{url_effective}",
                "--",
                LATEST_RELEASE_URL,
            ])
            .stdin(Stdio::null())
            .stderr(Stdio::piped())
            .output()
            .context("Failed to execute 'curl' to check latest release")?;

        if !output.status.success() {
            let stderr = String::from_utf8_lossy(&output.stderr);
            bail!("curl exited with {}: {}", output.status, stderr.trim());
        }
        let final_url = String::from_utf8_lossy(&output.stdout);
        extract_tag_from_release_url(&final_url)
            .with_context(|| format!("Unexpected redirect URL from GitHub: {}", final_url.trim()))
    }

    #[cfg(windows)]
    {
        if let Ok(output) = Command::new("curl.exe")
            .args([
                "-fsSL",
                "--globoff",
                "--proto",
                "=https",
                "--proto-redir",
                "=https",
                "--tlsv1.2",
                "--max-redirs",
                "5",
                "--connect-timeout",
                &timeout_str,
                "--max-time",
                &timeout_str,
                "-o",
                "NUL",
                "-w",
                "%{url_effective}",
                "--",
                LATEST_RELEASE_URL,
            ])
            .stdin(Stdio::null())
            .output()
        {
            if output.status.success() {
                let final_url = String::from_utf8_lossy(&output.stdout);
                if let Some(tag) = extract_tag_from_release_url(&final_url) {
                    return Ok(tag);
                }
            }
        }

        let script = format!(
            "[Net.ServicePointManager]::SecurityProtocol = [Net.SecurityProtocolType]::Tls12; \
             $r = Invoke-WebRequest -UseBasicParsing -TimeoutSec {timeout_secs} -MaximumRedirection 5 -Uri $env:LSI_UPDATE_URL; \
             $r.BaseResponse.ResponseUri.AbsoluteUri"
        );
        let output = Command::new("powershell")
            .args(["-NoProfile", "-NonInteractive", "-Command", &script])
            .env("LSI_UPDATE_URL", LATEST_RELEASE_URL)
            .stdin(Stdio::null())
            .output()
            .context("Failed to execute PowerShell to check latest release")?;
        if !output.status.success() {
            let stderr = String::from_utf8_lossy(&output.stderr);
            bail!("PowerShell request failed: {}", stderr.trim());
        }
        let final_url = String::from_utf8_lossy(&output.stdout);
        extract_tag_from_release_url(&final_url)
            .with_context(|| format!("Unexpected redirect URL from GitHub: {}", final_url.trim()))
    }
}

fn download_file(url: &str, dest: &Path) -> Result<()> {
    #[cfg(not(windows))]
    {
        let output = Command::new("curl")
            .args([
                "-fsSL",
                "--globoff",
                "--proto",
                "=https",
                "--proto-redir",
                "=https",
                "--tlsv1.2",
                "--max-redirs",
                "5",
                "--connect-timeout",
                "15",
                "--max-time",
                "120",
                "-o",
            ])
            .arg(dest)
            .arg("--")
            .arg(url)
            .stdin(Stdio::null())
            .stderr(Stdio::piped())
            .output()
            .with_context(|| format!("Failed to execute 'curl' for {url}"))?;
        if !output.status.success() {
            let stderr = String::from_utf8_lossy(&output.stderr);
            bail!("curl exited with {}: {}", output.status, stderr.trim());
        }
        Ok(())
    }

    #[cfg(windows)]
    {
        if let Ok(status) = Command::new("curl.exe")
            .args([
                "-fsSL",
                "--globoff",
                "--proto",
                "=https",
                "--proto-redir",
                "=https",
                "--tlsv1.2",
                "--max-redirs",
                "5",
                "--connect-timeout",
                "15",
                "--max-time",
                "120",
                "-o",
            ])
            .arg(dest)
            .arg("--")
            .arg(url)
            .stdin(Stdio::null())
            .status()
        {
            if status.success() {
                return Ok(());
            }
        }

        let script = "[Net.ServicePointManager]::SecurityProtocol = [Net.SecurityProtocolType]::Tls12; \
             Invoke-WebRequest -UseBasicParsing -TimeoutSec 120 -MaximumRedirection 5 -Uri $env:LSI_UPDATE_URL -OutFile $env:LSI_UPDATE_DEST";
        let output = Command::new("powershell")
            .args(["-NoProfile", "-NonInteractive", "-Command", script])
            .env("LSI_UPDATE_URL", url)
            .env("LSI_UPDATE_DEST", dest)
            .stdin(Stdio::null())
            .output()
            .with_context(|| format!("Failed to execute PowerShell download for {url}"))?;
        if !output.status.success() {
            let stderr = String::from_utf8_lossy(&output.stderr);
            bail!("PowerShell download failed: {}", stderr.trim());
        }
        Ok(())
    }
}

fn extract_binary(
    archive: &Path,
    archive_ext: &str,
    binary_name: &str,
    extract_dir: &Path,
) -> Result<PathBuf> {
    match archive_ext {
        "tar.xz" => {
            let output = Command::new("tar")
                .args(["--no-same-owner", "--no-same-permissions", "-xJf"])
                .arg(archive)
                .arg("-C")
                .arg(extract_dir)
                .stdin(Stdio::null())
                .stderr(Stdio::piped())
                .output()
                .context("Failed to execute 'tar' to extract release archive")?;
            if !output.status.success() {
                let stderr = String::from_utf8_lossy(&output.stderr);
                bail!("tar extraction failed: {}", stderr.trim());
            }
        }
        "zip" => {
            #[cfg(windows)]
            {
                let script = "Expand-Archive -LiteralPath $env:LSI_UPDATE_ARCHIVE -DestinationPath $env:LSI_UPDATE_EXTRACT_DIR -Force";
                let output = Command::new("powershell")
                    .args(["-NoProfile", "-NonInteractive", "-Command", script])
                    .env("LSI_UPDATE_ARCHIVE", archive)
                    .env("LSI_UPDATE_EXTRACT_DIR", extract_dir)
                    .stdin(Stdio::null())
                    .output()
                    .context("Failed to execute PowerShell Expand-Archive")?;
                if !output.status.success() {
                    let stderr = String::from_utf8_lossy(&output.stderr);
                    bail!("zip extraction failed: {}", stderr.trim());
                }
            }
            #[cfg(not(windows))]
            bail!("ZIP release archives are only used on Windows targets");
        }
        other => bail!("Unsupported archive format '{other}'"),
    }

    find_file_recursive(extract_dir, binary_name).with_context(|| {
        format!(
            "Could not find '{}' inside extracted archive {}",
            binary_name,
            archive.display()
        )
    })
}

fn find_file_recursive(dir: &Path, target_name: &str) -> Option<PathBuf> {
    let root_canon = fs::canonicalize(dir).ok()?;
    find_file_recursive_bounded(&root_canon, &root_canon, target_name, 0)
}

fn find_file_recursive_bounded(
    root_canon: &Path,
    dir: &Path,
    target_name: &str,
    depth: usize,
) -> Option<PathBuf> {
    if depth > 8 {
        return None;
    }
    let entries = fs::read_dir(dir).ok()?;
    for entry in entries.flatten() {
        let Ok(ft) = entry.file_type() else {
            continue;
        };
        if ft.is_symlink() {
            continue;
        }
        let path = entry.path();
        if ft.is_file() && entry.file_name().to_str() == Some(target_name) {
            let Ok(canon) = fs::canonicalize(&path) else {
                continue;
            };
            if canon.starts_with(root_canon) {
                return Some(path);
            }
        }
        if ft.is_dir() {
            if let Some(found) =
                find_file_recursive_bounded(root_canon, &path, target_name, depth + 1)
            {
                return Some(found);
            }
        }
    }
    None
}

/// Replaces `target_exe` cleanly with `new_binary` (atomic rename on Unix; `.old` swap on Windows).
pub fn replace_executable(new_binary: &Path, target_exe: &Path) -> Result<()> {
    let parent = target_exe
        .parent()
        .context("Target executable has no parent directory")?;
    let file_name = target_exe
        .file_name()
        .and_then(|n| n.to_str())
        .unwrap_or("lsi");

    #[cfg(unix)]
    {
        use std::os::unix::fs::{OpenOptionsExt, PermissionsExt};

        let mut staged_opt = None;
        for _ in 0..16 {
            let candidate = parent.join(format!(
                ".{file_name}.update.{}.{}",
                std::process::id(),
                random_hex_16()
            ));
            match fs::OpenOptions::new()
                .write(true)
                .create_new(true)
                .mode(0o700)
                .open(&candidate)
            {
                Ok(file) => {
                    staged_opt = Some((candidate, file));
                    break;
                }
                Err(err) if err.kind() == io::ErrorKind::AlreadyExists => continue,
                Err(err) if err.kind() == io::ErrorKind::PermissionDenied => {
                    bail!(
                        "Permission denied writing to {}. Re-run with appropriate privileges or update manually.",
                        parent.display()
                    );
                }
                Err(err) => {
                    return Err(err).with_context(|| {
                        format!("Failed to create staging binary at {}", candidate.display())
                    });
                }
            }
        }

        let Some((staged, mut dst)) = staged_opt else {
            bail!(
                "Failed to allocate unique staging filename in {}",
                parent.display()
            );
        };

        let copy_res = (|| -> Result<()> {
            let mut src = crate::fs_ops::open_regular_file(new_binary).with_context(|| {
                format!("Failed to open new binary {}", new_binary.display())
            })?;
            io::copy(&mut src, &mut dst)
                .with_context(|| format!("Failed to stage binary at {}", staged.display()))?;
            dst.set_permissions(fs::Permissions::from_mode(0o755))
                .context("Failed to set executable permissions on updated binary")?;
            dst.sync_all()
                .with_context(|| format!("Failed to flush staged binary at {}", staged.display()))?;
            Ok(())
        })();

        drop(dst);
        if let Err(err) = copy_res {
            let _ = fs::remove_file(&staged);
            return Err(err);
        }

        if let Err(err) = fs::rename(&staged, target_exe) {
            let _ = fs::remove_file(&staged);
            if err.kind() == io::ErrorKind::PermissionDenied {
                bail!(
                    "Permission denied replacing {}. Re-run with appropriate privileges or update manually.",
                    target_exe.display()
                );
            }
            return Err(err)
                .with_context(|| format!("Failed to replace {}", target_exe.display()));
        }

        Ok(())
    }

    #[cfg(windows)]
    {
        let backup = parent.join(format!(
            ".{file_name}.old.{}.{}",
            std::process::id(),
            random_hex_16()
        ));
        let _ = fs::remove_file(&backup);

        fs::rename(target_exe, &backup)
            .with_context(|| format!("Failed to move existing {} to backup", target_exe.display()))?;
        if let Err(err) = fs::copy(new_binary, target_exe) {
            let _ = fs::rename(&backup, target_exe);
            return Err(err)
                .with_context(|| format!("Failed to copy new binary to {}", target_exe.display()));
        }
        let _ = fs::remove_file(&backup);
        Ok(())
    }
}

/// Computes the lowercase hex FIPS 180-4 SHA-256 digest of `data`.
pub fn sha256_hex(data: &[u8]) -> String {
    const K: [u32; 64] = [
        0x428a2f98, 0x71374491, 0xb5c0fbcf, 0xe9b5dba5, 0x3956c25b, 0x59f111f1, 0x923f82a4, 0xab1c5ed5,
        0xd807aa98, 0x12835b01, 0x243185be, 0x550c7dc3, 0x72be5d74, 0x80deb1fe, 0x9bdc06a7, 0xc19bf174,
        0xe49b69c1, 0xefbe4786, 0x0fc19dc6, 0x240ca1cc, 0x2de92c6f, 0x4a7484aa, 0x5cb0a9dc, 0x76f988da,
        0x983e5152, 0xa831c66d, 0xb00327c8, 0xbf597fc7, 0xc6e00bf3, 0xd5a79147, 0x06ca6351, 0x14292967,
        0x27b70a85, 0x2e1b2138, 0x4d2c6dfc, 0x53380d13, 0x650a7354, 0x766a0abb, 0x81c2c92e, 0x92722c85,
        0xa2bfe8a1, 0xa81a664b, 0xc24b8b70, 0xc76c51a3, 0xd192e819, 0xd6990624, 0xf40e3585, 0x106aa070,
        0x19a4c116, 0x1e376c08, 0x2748774c, 0x34b0bcb5, 0x391c0cb3, 0x4ed8aa4a, 0x5b9cca4f, 0x682e6ff3,
        0x748f82ee, 0x78a5636f, 0x84c87814, 0x8cc70208, 0x90befffa, 0xa4506ceb, 0xbef9a3f7, 0xc67178f2,
    ];

    let mut h: [u32; 8] = [
        0x6a09e667, 0xbb67ae85, 0x3c6ef372, 0xa54ff53a, 0x510e527f, 0x9b05688c, 0x1f83d9ab, 0x5be0cd19,
    ];

    let bit_len = (data.len() as u64).wrapping_mul(8);
    let mut padded = data.to_vec();
    padded.push(0x80);
    while (padded.len() % 64) != 56 {
        padded.push(0);
    }
    padded.extend_from_slice(&bit_len.to_be_bytes());

    for chunk in padded.chunks_exact(64) {
        let mut w = [0u32; 64];
        for (slot, bytes) in w[..16].iter_mut().zip(chunk.chunks_exact(4)) {
            *slot = u32::from_be_bytes([bytes[0], bytes[1], bytes[2], bytes[3]]);
        }
        for i in 16..64 {
            let s0 = w[i - 15].rotate_right(7) ^ w[i - 15].rotate_right(18) ^ (w[i - 15] >> 3);
            let s1 = w[i - 2].rotate_right(17) ^ w[i - 2].rotate_right(19) ^ (w[i - 2] >> 10);
            w[i] = w[i - 16]
                .wrapping_add(s0)
                .wrapping_add(w[i - 7])
                .wrapping_add(s1);
        }

        let [mut a, mut b, mut c, mut d, mut e, mut f, mut g, mut hh] = h;
        for i in 0..64 {
            let s1 = e.rotate_right(6) ^ e.rotate_right(11) ^ e.rotate_right(25);
            let ch = (e & f) ^ ((!e) & g);
            let temp1 = hh
                .wrapping_add(s1)
                .wrapping_add(ch)
                .wrapping_add(K[i])
                .wrapping_add(w[i]);
            let s0 = a.rotate_right(2) ^ a.rotate_right(13) ^ a.rotate_right(22);
            let maj = (a & b) ^ (a & c) ^ (b & c);
            let temp2 = s0.wrapping_add(maj);

            hh = g;
            g = f;
            f = e;
            e = d.wrapping_add(temp1);
            d = c;
            c = b;
            b = a;
            a = temp1.wrapping_add(temp2);
        }

        h[0] = h[0].wrapping_add(a);
        h[1] = h[1].wrapping_add(b);
        h[2] = h[2].wrapping_add(c);
        h[3] = h[3].wrapping_add(d);
        h[4] = h[4].wrapping_add(e);
        h[5] = h[5].wrapping_add(f);
        h[6] = h[6].wrapping_add(g);
        h[7] = h[7].wrapping_add(hh);
    }

    let mut out = String::with_capacity(64);
    for word in h {
        use std::fmt::Write;
        let _ = write!(out, "{word:08x}");
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn sha256_matches_nist_test_vectors() {
        assert_eq!(
            sha256_hex(b""),
            "e3b0c44298fc1c149afbf4c8996fb92427ae41e4649b934ca495991b7852b855"
        );
        assert_eq!(
            sha256_hex(b"abc"),
            "ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad"
        );
        assert_eq!(
            sha256_hex(b"abcdbcdecdefdefgefghfghighijhijkijkljklmklmnlmnomnopnopq"),
            "248d6a61d20638b8e5c026930c3e6039a33ce45964ff2167f6ecedd419db06c1"
        );
    }

    #[test]
    fn parses_sha256_files_and_github_release_tags() {
        assert_eq!(
            parse_sha256_file("BA7816BF8F01CFEA414140DE5DAE2223B00361A396177A9CB410FF61F20015AD  lsi-x86_64-unknown-linux-gnu.tar.xz\n").as_deref(),
            Some("ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad")
        );
        assert!(parse_sha256_file("short").is_none());
        assert!(parse_sha256_file("zzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzz").is_none());

        assert_eq!(
            extract_tag_from_release_url("https://github.com/aissasell/lsi/releases/tag/1.7.1").as_deref(),
            Some("1.7.1")
        );
        assert_eq!(
            extract_tag_from_release_url("https://github.com/aissasell/lsi/releases/tag/v1.8.0/").as_deref(),
            Some("v1.8.0")
        );
        assert!(extract_tag_from_release_url("https://github.com/aissasell/lsi/releases").is_none());
        assert!(extract_tag_from_release_url("https://evil.example/aissasell/lsi/releases/tag/9.9.9").is_none());
        assert!(extract_tag_from_release_url("https://github.com/evil/lsi/releases/tag/9.9.9").is_none());
        assert!(extract_tag_from_release_url("https://github.com/aissasell/lsi/releases/tag/9.9.9+../../../evil").is_none());
    }

    #[test]
    fn semver_ordering_handles_v_prefix_prerelease_and_multidigit() {
        let v1_7_1 = SemVer::parse("1.7.1").unwrap();
        let v1_8_0_rc1 = SemVer::parse("v1.8.0-rc.1").unwrap();
        let v1_8_0_rc2 = SemVer::parse("1.8.0-rc.2").unwrap();
        let v1_8_0 = SemVer::parse("v1.8.0").unwrap();
        let v1_10_0 = SemVer::parse("1.10.0").unwrap();

        assert!(v1_7_1 < v1_8_0_rc1);
        assert!(v1_8_0_rc1 < v1_8_0_rc2);
        assert!(v1_8_0_rc2 < v1_8_0);
        assert!(v1_8_0 < v1_10_0);
        assert_eq!(SemVer::parse("v1.7.1"), SemVer::parse("1.7.1+build.4"));
        assert!(SemVer::parse("1.7").is_none());
    }

    #[test]
    fn classifies_install_paths_accurately() {
        let home = PathBuf::from("/home/alice");
        let custom_cargo = PathBuf::from("/opt/cargo");

        assert_eq!(
            classify_install_path(
                Path::new("/nix/store/abc123-lsi-1.7.1/bin/lsi"),
                None,
                Some(&home),
            ),
            Some(InstallMethod::Nix)
        );
        assert_eq!(
            classify_install_path(
                Path::new("/opt/homebrew/Cellar/lsi/1.7.1/bin/lsi"),
                None,
                Some(&home),
            ),
            Some(InstallMethod::Homebrew)
        );
        assert_eq!(
            classify_install_path(
                Path::new("/home/linuxbrew/.linuxbrew/Cellar/lsi/1.7.1/bin/lsi"),
                None,
                Some(&home),
            ),
            Some(InstallMethod::Homebrew)
        );
        assert_eq!(
            classify_install_path(
                Path::new("/home/alice/.cargo/bin/lsi"),
                None,
                Some(&home),
            ),
            Some(InstallMethod::Cargo)
        );
        assert_eq!(
            classify_install_path(
                Path::new("/opt/cargo/bin/lsi"),
                Some(&custom_cargo),
                Some(&home),
            ),
            Some(InstallMethod::Cargo)
        );
        assert_eq!(
            classify_install_path(
                Path::new("/home/alice/.local/bin/lsi"),
                None,
                Some(&home),
            ),
            None
        );

        let temp_repo = TempDirGuard::create("lsi_local_build_detect").unwrap();
        fs::write(temp_repo.path.join("Cargo.toml"), "[package]\nname = \"lsi\"\n").unwrap();
        let release_dir = temp_repo.path.join("target").join("release");
        fs::create_dir_all(&release_dir).unwrap();
        let built_exe = release_dir.join("lsi");
        fs::write(&built_exe, b"bin").unwrap();
        assert_eq!(
            classify_install_path(&built_exe, None, Some(&home)),
            Some(InstallMethod::LocalBuild)
        );
    }

    #[test]
    fn replace_executable_replaces_atomically_and_sets_executable_bit() {
        let dir = TempDirGuard::create("lsi_replace_exe").unwrap();
        let target_exe = dir.path.join("lsi");
        let new_bin = dir.path.join("new_lsi");
        fs::write(&target_exe, b"old binary").unwrap();
        fs::write(&new_bin, b"new binary v1.8.0").unwrap();

        replace_executable(&new_bin, &target_exe).unwrap();
        assert_eq!(fs::read(&target_exe).unwrap(), b"new binary v1.8.0");

        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            let mode = fs::metadata(&target_exe).unwrap().permissions().mode() & 0o777;
            assert_eq!(mode, 0o755);

            let dir_mode = fs::metadata(&dir.path).unwrap().permissions().mode() & 0o777;
            assert_eq!(dir_mode, 0o700);
        }
    }

    #[cfg(unix)]
    #[test]
    fn find_file_recursive_ignores_symlinks_escaping_extract_dir() {
        let dir = TempDirGuard::create("lsi_extract_symlink").unwrap();
        let outside = TempDirGuard::create("lsi_outside").unwrap();
        let outside_bin = outside.path.join("real_lsi");
        fs::write(&outside_bin, b"malicious").unwrap();

        let extract_dir = dir.path.join("extracted");
        fs::create_dir(&extract_dir).unwrap();
        let link_path = extract_dir.join("lsi");
        std::os::unix::fs::symlink(&outside_bin, &link_path).unwrap();

        assert!(find_file_recursive(&extract_dir, "lsi").is_none());
    }
}
