---
title: Getting Started
description: Install lsi, configure a Nerd Font, and launch your first interactive inline directory listing.
---

`lsi` is an interactive `eza`-inspired terminal file explorer written in Rust for Linux, macOS, and Windows. Unlike `ls` or `eza` (which print static text and exit) or fullscreen file managers (which take over your entire terminal window), `lsi` renders an interactive table **inline directly below your shell prompt**.

When you exit, your terminal scrollback remains intact—and with [Shell Integration](/lsi/guides/shell-integration/) you can change your shell's working directory to the folder you browsed to.

## Prerequisites

- **Rust toolchain** (Rust 1.88+ and Cargo) if building from source
- **A Nerd Font** configured in your terminal emulator to render file and folder glyphs (or pass `--no-icons` / toggle `i` at runtime)
- **Optional video tools (`ffmpegthumbnailer` or `ffmpeg` / `ffprobe`)** for extracting uncached video thumbnails and probing stream metadata (falls back to cached thumbnails or basic file metadata if absent)

## Installation

### Linux & macOS (Recommended)

```sh
curl -fsSL https://aissasell.github.io/lsi/install.sh | sh
```

On standard Fedora, Debian/Ubuntu, and Arch Linux systems (with `sudo`), this configures the Copr (`dnf`), APT (`apt`), or Pacman (`pacman`) repository automatically so `lsi` updates alongside your OS packages. On macOS, other Linux distributions, non-root shells, or when forcing standalone mode (`curl -fsSL https://aissasell.github.io/lsi/install.sh | sh -s -- --standalone`), it installs the prebuilt standalone binary into `~/.local/bin`.

### Prebuilt Standalone Binaries

**Linux & macOS (Standalone Shell):**

```sh
curl --proto '=https' --tlsv1.2 -LsSf https://github.com/aissasell/lsi/releases/latest/download/lsi-installer.sh | sh
```

**Windows (PowerShell):**

```powershell
powershell -ExecutionPolicy Bypass -c "irm https://github.com/aissasell/lsi/releases/latest/download/lsi-installer.ps1 | iex"
```

### Debian & Ubuntu (APT)

```bash
sudo install -d -m 0755 /etc/apt/keyrings
sudo curl -fsSL https://aissasell.github.io/apt/pubkey.gpg -o /etc/apt/keyrings/aissasell.asc && sudo chmod 0644 /etc/apt/keyrings/aissasell.asc
echo "deb [signed-by=/etc/apt/keyrings/aissasell.asc] https://aissasell.github.io/apt stable main" | sudo tee /etc/apt/sources.list.d/aissasell.list
sudo apt update && sudo apt install lsi
```

### Fedora (Copr)

```bash
sudo dnf copr enable aissasell/lsi
sudo dnf install lsi
```

### Arch Linux (Pacman)

```bash
curl -fsSL https://aissasell.github.io/arch/pubkey.gpg | sudo pacman-key --add -
sudo pacman-key --lsign-key aissasell@gmail.com
printf '\n[aissasell]\nServer = https://aissasell.github.io/arch/$arch\n' | sudo tee -a /etc/pacman.conf
sudo pacman -Syu lsi
```

Or build from source natively on Arch Linux using the included [`packaging/arch/PKGBUILD`](https://github.com/aissasell/lsi/blob/main/packaging/arch/PKGBUILD):

```bash
git clone https://github.com/aissasell/lsi.git
cd lsi/packaging/arch
makepkg -si
```

### Install from Source with Cargo

Install directly from Git using Cargo:

```bash
cargo install --git https://github.com/aissasell/lsi.git
```

To build a minimal binary without syntax highlighting or image/video decoding:

```bash
cargo install --git https://github.com/aissasell/lsi.git --no-default-features
```

### Build from a Local Clone

```bash
git clone https://github.com/aissasell/lsi.git
cd lsi
cargo build --release
```

The release binary is placed at `target/release/lsi`. You can also install it into `~/.cargo/bin`:

```bash
cargo install --path .
```

## First Launch

Run `lsi` in any directory to open an interactive inline listing:

```bash
# Explore the current directory inline
lsi

# Show hidden files and full long metadata (permissions, owner/group, modified time, size)
lsi -la

# Start with the side-by-side preview pane open and cap inline height to 25 rows
lsi -l --preview -n 25

# Open in a specific directory with a theme and sort order
lsi --theme catppuccin --sort modified --reverse ~/Projects
```

Passing a file path (for example `lsi src/main.rs`) opens `lsi` in that file's parent directory with the file pre-selected.

## Updating `lsi`

Check your installed version and whether a newer GitHub release is available:

```sh
lsi --version
```

Update `lsi` in place (for standalone/script installations, with SHA-256 checksum verification):

```sh
lsi --update
```

If `lsi` is managed by a package manager (`dnf`, `apt`, `pacman`, Homebrew, Nix) or installed via Cargo / a local source build, `lsi --update` refuses to overwrite managed files and prints the exact update command for your environment (`sudo dnf upgrade lsi`, `sudo apt update && sudo apt upgrade lsi`, `brew upgrade lsi`, etc.).

## Next Steps

- Learn tree navigation, history, previews, and toggles in [Navigation & Usage](/lsi/guides/usage/).
- Set up `cd` on exit in [Shell Integration](/lsi/guides/shell-integration/).
- Customize defaults, shortcuts, and colors in [Configuration (`config.toml`)](/lsi/reference/configuration/), [Keybindings (`keybinds.toml`)](/lsi/reference/keybindings/), and [Themes & Custom Palette](/lsi/guides/themes/).
