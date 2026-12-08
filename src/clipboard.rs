use std::io::{self, IsTerminal, Write};
use std::path::Path;
use std::process::{Command, Stdio};

fn base64_encode(bytes: &[u8]) -> String {
    const TABLE: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";
    let mut out = String::with_capacity(bytes.len().div_ceil(3) * 4);
    for chunk in bytes.chunks(3) {
        let b0 = chunk[0];
        let b1 = chunk.get(1).copied().unwrap_or(0);
        let b2 = chunk.get(2).copied().unwrap_or(0);
        let triple = (u32::from(b0) << 16) | (u32::from(b1) << 8) | u32::from(b2);

        out.push(TABLE[((triple >> 18) & 0x3f) as usize] as char);
        out.push(TABLE[((triple >> 12) & 0x3f) as usize] as char);
        out.push(if chunk.len() > 1 {
            TABLE[((triple >> 6) & 0x3f) as usize] as char
        } else {
            '='
        });
        out.push(if chunk.len() > 2 {
            TABLE[(triple & 0x3f) as usize] as char
        } else {
            '='
        });
    }
    out
}

fn format_osc52(text: &str, in_tmux: bool) -> String {
    let encoded = base64_encode(text.as_bytes());
    if in_tmux {
        format!("\x1bPtmux;\x1b\x1b]52;c;{encoded}\x1b\x1b\\\x1b\\")
    } else {
        format!("\x1b]52;c;{encoded}\x1b\\")
    }
}

fn write_osc52<W: Write>(out: &mut W, text: &str, in_tmux: bool) -> io::Result<()> {
    let seq = format_osc52(text, in_tmux);
    out.write_all(seq.as_bytes())?;
    out.flush()
}

fn copy_via_osc52(text: &str) -> Result<(), String> {
    if !io::stdout().is_terminal() {
        return Err("stdout is not a terminal".to_string());
    }
    let in_tmux = std::env::var_os("TMUX").is_some_and(|v| !v.is_empty());
    let mut stdout = io::stdout().lock();
    write_osc52(&mut stdout, text, in_tmux).map_err(|err| err.to_string())
}

fn copy_via_command(program: &str, args: &[&str], text: &str) -> io::Result<()> {
    let mut child = Command::new(program)
        .args(args)
        .stdin(Stdio::piped())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .spawn()?;

    if let Some(mut stdin) = child.stdin.take() {
        stdin.write_all(text.as_bytes())?;
        // Dropping `stdin` closes the pipe so the clipboard utility receives EOF.
    }

    let status = child.wait()?;
    if status.success() {
        Ok(())
    } else {
        Err(io::Error::other(format!(
            "{program} exited with status {status}"
        )))
    }
}

fn try_commands(candidates: &[(&str, &[&str])], text: &str) -> bool {
    candidates
        .iter()
        .any(|(prog, args)| copy_via_command(prog, args, text).is_ok())
}

/// Formats `path` cleanly for clipboard pasting (strips Windows `\\?\` verbatim prefixes).
pub fn format_path_for_clipboard(path: &Path) -> String {
    let raw = path.to_string_lossy();
    #[cfg(windows)]
    {
        if let Some(unc) = raw.strip_prefix(r"\\?\UNC\") {
            return format!(r"\\{unc}");
        }
        if let Some(stripped) = raw.strip_prefix(r"\\?\") {
            return stripped.to_string();
        }
    }
    raw.into_owned()
}

/// Copies `text` to the system clipboard using native tools, with OSC 52 fallback for TTY/SSH.
pub fn copy_text(text: &str) -> Result<(), String> {
    let in_ssh = std::env::var_os("SSH_CONNECTION").is_some()
        || std::env::var_os("SSH_TTY").is_some();

    if in_ssh && copy_via_osc52(text).is_ok() {
        return Ok(());
    }

    #[cfg(target_os = "macos")]
    {
        if try_commands(&[("pbcopy", &[])], text) {
            return Ok(());
        }
    }

    #[cfg(windows)]
    {
        const PS_CLIP_CMD: &str = "[Console]::InputEncoding = [System.Text.Encoding]::UTF8; Set-Clipboard -Value ([Console]::In.ReadToEnd())";
        let candidates: &[(&str, &[&str])] = if text.is_ascii() {
            &[
                ("clip", &[]),
                (
                    "powershell",
                    &["-NoProfile", "-NonInteractive", "-Command", PS_CLIP_CMD],
                ),
            ]
        } else {
            &[
                (
                    "powershell",
                    &["-NoProfile", "-NonInteractive", "-Command", PS_CLIP_CMD],
                ),
                ("clip", &[]),
            ]
        };
        if try_commands(candidates, text) {
            return Ok(());
        }
    }

    #[cfg(all(unix, not(target_os = "macos")))]
    {
        let has_wayland = std::env::var_os("WAYLAND_DISPLAY").is_some_and(|v| !v.is_empty());
        let has_x11 = std::env::var_os("DISPLAY").is_some_and(|v| !v.is_empty());
        let is_wsl = std::env::var_os("WSL_DISTRO_NAME").is_some_and(|v| !v.is_empty());

        let candidates: &[(&str, &[&str])] = if has_wayland {
            &[
                ("wl-copy", &[]),
                ("xclip", &["-selection", "clipboard"]),
                ("xsel", &["--clipboard", "--input"]),
            ]
        } else if has_x11 {
            &[
                ("xclip", &["-selection", "clipboard"]),
                ("xsel", &["--clipboard", "--input"]),
                ("wl-copy", &[]),
            ]
        } else if is_wsl {
            &[("clip.exe", &[])]
        } else {
            &[
                ("wl-copy", &[]),
                ("xclip", &["-selection", "clipboard"]),
                ("xsel", &["--clipboard", "--input"]),
            ]
        };

        if try_commands(candidates, text) {
            return Ok(());
        }
    }

    if !in_ssh && copy_via_osc52(text).is_ok() {
        return Ok(());
    }

    #[cfg(all(unix, not(target_os = "macos")))]
    {
        Err("No clipboard utility found (install wl-copy, xclip, or xsel)".to_string())
    }
    #[cfg(not(all(unix, not(target_os = "macos"))))]
    {
        Err("Clipboard unavailable".to_string())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn base64_matches_rfc4648_test_vectors_and_utf8() {
        let vectors = [
            ("", ""),
            ("f", "Zg=="),
            ("fo", "Zm8="),
            ("foo", "Zm9v"),
            ("foob", "Zm9vYg=="),
            ("fooba", "Zm9vYmE="),
            ("foobar", "Zm9vYmFy"),
            ("café", "Y2Fmw6k="),
        ];
        for (input, expected) in vectors {
            assert_eq!(base64_encode(input.as_bytes()), expected);
        }
    }

    #[test]
    fn formats_osc52_plain_and_tmux_passthrough() {
        assert_eq!(
            format_osc52("/tmp/foo", false),
            "\x1b]52;c;L3RtcC9mb28=\x1b\\"
        );
        assert_eq!(
            format_osc52("/tmp/foo", true),
            "\x1bPtmux;\x1b\x1b]52;c;L3RtcC9mb28=\x1b\x1b\\\x1b\\"
        );

        let mut buf = Vec::new();
        write_osc52(&mut buf, "/tmp/foo", false).unwrap();
        assert_eq!(buf, b"\x1b]52;c;L3RtcC9mb28=\x1b\\");
    }

    #[cfg(unix)]
    #[test]
    fn copy_via_command_pipes_stdin_and_checks_status() {
        use std::fs;
        use std::os::unix::fs::PermissionsExt;

        let dir = std::env::temp_dir().join(format!("lsi_clip_test_{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).unwrap();

        let captured = dir.join("captured.txt");
        let ok_script = dir.join("mock_clip.sh");
        fs::write(&ok_script, format!("#!/bin/sh\ncat > '{}'\n", captured.display())).unwrap();
        fs::set_permissions(&ok_script, fs::Permissions::from_mode(0o755)).unwrap();

        copy_via_command(ok_script.to_str().unwrap(), &[], "/a/b\n/c/d").unwrap();
        assert_eq!(fs::read_to_string(&captured).unwrap(), "/a/b\n/c/d");

        let fail_script = dir.join("fail_clip.sh");
        fs::write(&fail_script, "#!/bin/sh\nexit 1\n").unwrap();
        fs::set_permissions(&fail_script, fs::Permissions::from_mode(0o755)).unwrap();
        assert!(copy_via_command(fail_script.to_str().unwrap(), &[], "x").is_err());

        assert!(copy_via_command("__nonexistent_clipboard_bin__", &[], "x").is_err());

        let _ = fs::remove_dir_all(&dir);
    }
}
