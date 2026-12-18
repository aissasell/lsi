use std::io::{self, IsTerminal, Write};
use std::path::Path;

fn percent_encode_uri_bytes(bytes: &[u8], keep_colon: bool) -> String {
    const HEX: &[u8; 16] = b"0123456789ABCDEF";
    let mut out = String::with_capacity(bytes.len());
    for &b in bytes {
        let keep = b.is_ascii_alphanumeric()
            || matches!(b, b'-' | b'_' | b'.' | b'~' | b'/')
            || (keep_colon && b == b':');
        if keep {
            out.push(b as char);
        } else {
            out.push('%');
            out.push(HEX[(b >> 4) as usize] as char);
            out.push(HEX[(b & 0x0f) as usize] as char);
        }
    }
    out
}

#[cfg_attr(not(windows), allow(dead_code))]
pub(crate) fn clean_windows_path(raw: &str) -> String {
    if let Some(unc) = raw.strip_prefix(r"\\?\UNC\") {
        format!(r"\\{unc}")
    } else if let Some(stripped) = raw.strip_prefix(r"\\?\") {
        stripped.to_string()
    } else {
        raw.to_string()
    }
}

#[cfg_attr(windows, allow(dead_code))]
fn sanitize_hostname(hostname: Option<&str>) -> &str {
    match hostname.map(str::trim) {
        Some(h)
            if !h.is_empty()
                && h.bytes()
                    .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'-' | b'.' | b'_')) =>
        {
            h
        }
        _ => "",
    }
}

#[cfg_attr(not(windows), allow(dead_code))]
fn sanitize_osc_param(raw: &str) -> String {
    raw.chars().filter(|c| !c.is_control()).collect()
}

#[cfg_attr(windows, allow(dead_code))]
fn format_osc7_unix(path_bytes: &[u8], hostname: Option<&str>, in_tmux: bool) -> String {
    let mut encoded = percent_encode_uri_bytes(path_bytes, false);
    if !encoded.starts_with('/') {
        encoded.insert(0, '/');
    }
    let host = sanitize_hostname(hostname);
    if in_tmux {
        format!("\x1bPtmux;\x1b\x1b]7;file://{host}{encoded}\x1b\x1b\\\x1b\\")
    } else {
        format!("\x1b]7;file://{host}{encoded}\x1b\\")
    }
}

#[cfg_attr(not(windows), allow(dead_code))]
fn format_windows_cwd_sequences(raw_path: &str) -> String {
    let cleaned = clean_windows_path(raw_path);
    let osc9_path = sanitize_osc_param(&cleaned);
    let forward = cleaned.replace('\\', "/");
    let encoded = percent_encode_uri_bytes(forward.as_bytes(), true);
    let leading_slash = if encoded.starts_with('/') { "" } else { "/" };
    format!("\x1b]9;9;{osc9_path}\x1b\\\x1b]7;file://{leading_slash}{encoded}\x1b\\")
}

#[cfg_attr(windows, allow(dead_code))]
fn local_hostname() -> Option<String> {
    #[cfg(unix)]
    {
        let mut buf = [0_u8; 256];
        // SAFETY: `gethostname` writes a NUL-terminated string up to `buf.len()` bytes.
        let rc = unsafe { libc::gethostname(buf.as_mut_ptr().cast::<libc::c_char>(), buf.len()) };
        if rc != 0 {
            return None;
        }
        buf[buf.len() - 1] = 0;
        let len = buf.iter().position(|&b| b == 0).unwrap_or(buf.len());
        let host = std::str::from_utf8(&buf[..len]).ok()?.trim();
        (!host.is_empty()).then(|| host.to_string())
    }
    #[cfg(not(unix))]
    {
        None
    }
}

/// Writes an invisible terminal working-directory escape sequence (OSC 7; plus OSC 9;9 on Windows).
pub fn write_cwd_osc<W: Write>(out: &mut W, path: &Path) -> io::Result<()> {
    #[cfg(windows)]
    {
        let seq = format_windows_cwd_sequences(&path.to_string_lossy());
        out.write_all(seq.as_bytes())?;
        out.flush()
    }
    #[cfg(not(windows))]
    {
        let host = local_hostname();
        let in_tmux = std::env::var_os("TMUX").is_some_and(|v| !v.is_empty());
        #[cfg(unix)]
        let seq = {
            use std::os::unix::ffi::OsStrExt;
            format_osc7_unix(path.as_os_str().as_bytes(), host.as_deref(), in_tmux)
        };
        #[cfg(not(unix))]
        let seq = format_osc7_unix(
            path.to_string_lossy().as_bytes(),
            host.as_deref(),
            in_tmux,
        );
        out.write_all(seq.as_bytes())?;
        out.flush()
    }
}

/// Emits the terminal working-directory escape sequence to stdout only when stdout is a TTY.
pub fn emit_cwd_osc_to_stdout(path: &Path) {
    if !io::stdout().is_terminal() {
        return;
    }
    let mut stdout = io::stdout().lock();
    let _ = write_cwd_osc(&mut stdout, path);
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn formats_unix_osc7_with_encoding_hostname_and_tmux_passthrough() {
        assert_eq!(
            format_osc7_unix(b"/home/alice/projects", Some("workstation"), false),
            "\x1b]7;file://workstation/home/alice/projects\x1b\\"
        );
        assert_eq!(
            format_osc7_unix(b"/tmp/My Dir/#1?a=100%", None, false),
            "\x1b]7;file:///tmp/My%20Dir/%231%3Fa%3D100%25\x1b\\"
        );
        assert_eq!(
            format_osc7_unix("café".as_bytes(), Some("box"), false),
            "\x1b]7;file://box/caf%C3%A9\x1b\\"
        );
        assert_eq!(
            format_osc7_unix(b"/srv/app", Some("host"), true),
            "\x1bPtmux;\x1b\x1b]7;file://host/srv/app\x1b\x1b\\\x1b\\"
        );
    }

    #[test]
    fn cleans_windows_paths_and_formats_osc9_and_osc7() {
        assert_eq!(
            clean_windows_path(r"\\?\C:\Users\Alice\My Dir"),
            r"C:\Users\Alice\My Dir"
        );
        assert_eq!(
            clean_windows_path(r"\\?\UNC\server\share\dir"),
            r"\\server\share\dir"
        );
        assert_eq!(
            format_windows_cwd_sequences(r"\\?\C:\Users\Alice\My Dir"),
            "\x1b]9;9;C:\\Users\\Alice\\My Dir\x1b\\\x1b]7;file:///C:/Users/Alice/My%20Dir\x1b\\"
        );
    }

    #[test]
    fn write_cwd_osc_writes_expected_sequence_to_buffer() {
        let mut buf = Vec::new();
        let sample = Path::new("/tmp/lsi osc test");
        write_cwd_osc(&mut buf, sample).unwrap();
        let output = String::from_utf8(buf).expect("valid utf8 osc sequence");
        assert!(output.contains("]7;file://"));
        assert!(output.ends_with('\x1b'.to_string().as_str()) || output.ends_with("\x1b\\"));
    }

    #[test]
    fn sanitizes_malicious_hostnames_and_osc_control_chars() {
        assert_eq!(
            format_osc7_unix(b"/tmp/safe", Some("box\x1b]0;pwn\x07"), false),
            "\x1b]7;file:///tmp/safe\x1b\\"
        );
        assert_eq!(
            format_osc7_unix(b"/tmp/safe", Some("bad/host?q=1"), true),
            "\x1bPtmux;\x1b\x1b]7;file:///tmp/safe\x1b\x1b\\\x1b\\"
        );
        let win_seq = format_windows_cwd_sequences("C:\\dir\x1b]0;pwn\x07\\sub\u{009c}");
        assert_eq!(
            win_seq,
            "\x1b]9;9;C:\\dir]0;pwn\\sub\x1b\\\x1b]7;file:///C:/dir%1B%5D0%3Bpwn%07/sub%C2%9C\x1b\\"
        );
    }
}
