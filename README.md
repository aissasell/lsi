<div align="center">
  <img src="assets/logo.svg" alt="lsi logo" width="96" />
  <h1><code>lsi</code> — Interactive <code>eza</code>-style Terminal File Explorer</h1>
  <p>
    <a href="https://aissasell.github.io/lsi/">Documentation</a> •
    <a href="https://aissasell.github.io/lsi/guides/getting-started/">Getting Started</a> •
    <a href="https://github.com/aissasell/lsi/releases/latest">Releases</a>
  </p>
</div>

`lsi` is an interactive directory listing tool written in Rust for Linux, macOS, and Windows. Inspired by `eza`, it renders inline directly below your shell prompt with Nerd Font icons, metadata columns, file operations, and a live preview pane.

<https://github.com/user-attachments/assets/68f05969-d8f0-4a57-b392-d1c0fecd0b5d>

## Highlights

- **Inline viewport**: Renders below your prompt without taking over the alternate screen, dynamically scaling up to `--max-rows` (with configurable `on_exit = "keep" | "list" | "clear"` in `config.toml`, `--list-on-exit`, and `Ctrl+l` to quit, `cd`, and print the directory listing).
- **`eza`-style metadata & Nerd Font icons**: Colorized permissions, human-readable sizes, ownership, human-readable timestamps (relative up to 5 days, then `eza`-style dates), and semantic file/folder icons.
- **Fast navigation & live search**: Step through directories with cyclic vertical wrapping, jump back/forward in history, sort, filter the current folder live with `/`, and search recursively across subfolders with `f` (fuzzy + substring ranking, `.gitignore`-aware).
- **File operations**: Multi-select, copy/cut/paste, copy full path(s) to clipboard (`Y`, with inline `✓ path copied` feedback), move to Trash or permanently delete, create, and inline rename.
- **Side-by-side previews & metadata pane**: Asynchronous syntax highlighting, inline images (Kitty, iTerm2, Sixel, half-blocks), video thumbnails, directory listings, and a configurable type-aware Metadata Pane for files, images/EXIF, PDFs, Office/OpenDocument files, and videos (`60%` / `40%` split, expanding to `40%` / `60%` when metadata columns are hidden).
- **Custom openers, editor & shell integration**: Configure Yazi-style `[opener]` / `[open]` rules in `config.toml`, choose openers via the interactive **Open with…** modal, and use Fish, Bash, Zsh, or PowerShell `--cwd-file` wrappers to `cd` on exit.
- **Customizable**: 7 built-in UI themes, 32 built-in syntax highlighting themes, plus optional `config.toml`, `themes/*.toml` (with customizable entry & selection text styles and inline `message_success` / `message_alert` colors), `themes/*.tmTheme`, and `keybinds.toml`.

## Prerequisites

- **Rust toolchain** (**Rust 1.88+** and **Cargo**) if building from source
- **A Nerd Font** configured in your terminal emulator to render file and folder glyphs (or pass `--no-icons` / toggle `i` at runtime)
- Optional video tools (**ffmpegthumbnailer** or **ffmpeg** / **ffprobe**) for extracting uncached video thumbnails and probing stream metadata (falls back to cached thumbnails or basic file metadata if absent)

## Installation

**Linux & macOS (Shell):**

```sh
curl -fsSL https://aissasell.github.io/lsi/install.sh | sh
```

_(Automatically configures Copr on Fedora, APT on Debian/Ubuntu, and Pacman on Arch Linux for native `dnf` / `apt` / `pacman` updates, or falls back to the standalone binary in `~/.local/bin` on macOS, other distros, non-root environments, or when run with `sh -s -- --standalone`.)_

**Windows (PowerShell):**

```powershell
powershell -ExecutionPolicy Bypass -c "irm https://github.com/aissasell/lsi/releases/latest/download/lsi-installer.ps1 | iex"
```

**Debian & Ubuntu (APT):**

```sh
sudo install -d -m 0755 /etc/apt/keyrings
sudo curl -fsSL https://aissasell.github.io/apt/pubkey.gpg -o /etc/apt/keyrings/aissasell.asc && sudo chmod 0644 /etc/apt/keyrings/aissasell.asc
echo "deb [signed-by=/etc/apt/keyrings/aissasell.asc] https://aissasell.github.io/apt stable main" | sudo tee /etc/apt/sources.list.d/aissasell.list
sudo apt update && sudo apt install lsi
```

**Fedora (Copr):**

```sh
sudo dnf copr enable aissasell/lsi
sudo dnf install lsi
```

**Arch Linux (Pacman):**

```sh
curl -fsSL https://aissasell.github.io/arch/pubkey.gpg | sudo pacman-key --add -
sudo pacman-key --lsign-key aissasell@gmail.com
printf '\n[aissasell]\nServer = https://aissasell.github.io/arch/$arch\n' | sudo tee -a /etc/pacman.conf
sudo pacman -Syu lsi
```

Or build natively from the included PKGBUILD: `cd packaging/arch && makepkg -si`.

**From source (Cargo):**

```sh
cargo install --git https://github.com/aissasell/lsi.git
```

A [Nerd Font](https://www.nerdfonts.com/) is recommended for icons (or pass `--no-icons`). See [Getting Started](https://aissasell.github.io/lsi/guides/getting-started/) for prerequisites, minimal builds, and optional video preview tools.

## Quick Start

```sh
lsi                    # explore the current directory inline
lsi -la                # show hidden files and full metadata
lsi -l --preview -n 25 # open with the preview pane, max 25 rows
```

Press `?` inside `lsi` to view and scroll active keybindings (`j`/`k`, arrows, PageUp/PageDown, or mouse wheel), run `lsi --help` for CLI flags, `lsi --version` (`-V`) to check for newer releases, or `lsi --update` to self-update standalone installs cleanly.

## Documentation

Full guides and references are available at **[aissasell.github.io/lsi](https://aissasell.github.io/lsi/)**:

- [Getting Started](https://aissasell.github.io/lsi/guides/getting-started/) — installation, prerequisites, and first launch
- [Navigation & Usage](https://aissasell.github.io/lsi/guides/usage/) — tree navigation, file manipulation, search, and previews
- [Shell Integration](https://aissasell.github.io/lsi/guides/shell-integration/) — Fish, Bash, Zsh, and PowerShell wrappers to `cd` on exit
- [Configuration (`config.toml`)](https://aissasell.github.io/lsi/reference/configuration/) — defaults, custom openers, and preview settings
- [Keybindings (`keybinds.toml`)](https://aissasell.github.io/lsi/reference/keybindings/) — default shortcuts and custom remapping
- [Themes](https://aissasell.github.io/lsi/guides/themes/) & [Theme Reference (`themes/*.toml`)](https://aissasell.github.io/lsi/reference/theme-toml/) — built-in themes and custom palettes
- [CLI Options](https://aissasell.github.io/lsi/reference/cli/) — complete flag reference
- [Changelog](https://aissasell.github.io/lsi/changelog/) — release history

## License

Licensed under the [MIT License](LICENSE). Support this project [Buymeacoffee ❤️](https://buymeacoffee.com/coffeeandlaptop)
