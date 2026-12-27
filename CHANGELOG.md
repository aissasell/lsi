# Changelog

All notable changes to `lsi` are documented in this file.

The format is based on [Keep a Changelog](https://keepachangelog.com/en/1.1.0/),
and this project adheres to [Semantic Versioning](https://semver.org/spec/v2.0.0.html).

## [1.10.0] - 2026-12-27

### Added

- **Recursive folder & subfolder search (`src/search.rs`, `src/app.rs`, `src/ui.rs`, `src/keybinds.rs`, `src/fs_entry.rs`, `src/main.rs`)**: Added non-blocking recursive search via `f` (`find`) that streams breadth-first matches from the current folder and all subfolders directly into the main table (showing dimmed relative parent paths alongside full Preview/Metadata side panes and file operations). Features ranked substring + fuzzy multi-term scoring, live `Alt+i` (`find_toggle_ignore`) toggling of `.gitignore` filtering, `show_hidden` (`.`) support, `.git` exclusion, symlink-cycle safety, `Enter` to lock results, and `Esc` to clear.

## [1.9.3] - 2026-12-22

### Changed

- **Current directory in footer status bar (`src/ui.rs`)**: Replaced the selected entry's permissions, size, ownership, and modified timestamp in the footer status line with the current directory path (shortening `$HOME` / `%USERPROFILE%` prefixes to `~` and left-truncating long paths to `…/subdir/leaf` so the active folder stays visible), while preserving action notifications and status badges.
- **Auto-clearing footer notifications & yank/cut cleanup (`src/app.rs`, `src/main.rs`)**: Added a 3-second TTL (`STATUS_MESSAGE_TTL`) so transient footer status notifications automatically clear back to the current directory path (keeping startup config warnings visible), and removed redundant `"Yanked N item(s)"` / `"Cut N item(s)"` footer status messages since inline `+`/`✂` markers and `[N yanked]`/`[N cut]` badges already indicate clipboard state.

### Fixed

- **Windows verbatim path cleanup for shell integration & footer (`src/app.rs`, `src/ui.rs`, `src/term_cwd.rs`)**: Stripped `\\?\` and `\\?\UNC\` canonicalized prefixes on Windows when writing `--cwd-file` (for PowerShell `Set-Location` integration) and formatting the footer current-directory path.
- **Footer toggle omitted from status message (`src/app.rs`)**: Toggling the footer (`F`) no longer overwrites the footer status line with `Footer: shown`, allowing the current directory path to display immediately.

## [1.9.2] - 2026-12-16

### Changed

- **Dynamic side-pane split ratio (`src/ui.rs`, `src/app.rs`)**: Automatically switches the horizontal table/side-pane split from `60% / 40%` to `40% / 60%` when a Preview (`v`) or Metadata (`m`) pane is open at terminal width `>= 60` and all metadata columns (`Permissions`, `Size`, `User`/`Group`, `Date Modified`) are hidden (e.g. via `L` or `--no-size`).

## [1.9.1] - 2026-12-16

### Fixed

- **Theme luminance overflow & multi-byte hex parsing (`src/theme.rs`)**: Widened `Theme::is_light()` luminance math to `u32` so bright RGB palettes (including `SolarizedLight`) no longer overflow, and validated ASCII hex digits in `parse_hex_rgb()` before slicing to avoid UTF-8 boundary panics.
- **Regular-file guards against FIFOs and special files (`src/fs_ops.rs`, `src/preview.rs`, `src/video_preview.rs`, `src/metadata/`, `src/openers.rs`)**: Added `open_regular_file()` and `is_file()` checks across preview, metadata, MIME probing, and recursive copy paths so FIFOs, sockets, and device nodes cannot stall the UI or worker threads.
- **Metadata parser bounds & OLE2 v4 support (`src/metadata/pdf.rs`, `src/metadata/document.rs`, `src/metadata/image.rs`, `src/metadata/mod.rs`)**: Replaced unbounded `fs::read()` calls with single-handle bounded reads, eliminated quadratic PDF indirect-object scans on unclosed `obj` markers, enforced monotonic `/ObjStm` offsets and an aggregate 16 MiB decompression budget, wired cancellation into PDF collection, guarded OLE2 DIFAT chains against cycles and fixed v4 4096-byte sector offsets, and enforced the 256 KiB scan cap inside JPEG `0xFF` fill-byte loops with checked offset arithmetic.
- **Context-aware opener shell quoting & Windows `cmd` escaping (`src/openers.rs`)**: Tracked active single/double-quote context in `expand_single_invocation` to prevent quote-cancellation injection on Unix and Windows, escaped `%VAR%` expansion and trailing backslashes cleanly for Windows paths, and switched Windows shell launches to `cmd /S /C` via `raw_arg`.
- **Self-updater hardening (`src/updater.rs`)**: Switched staging temp dirs to randomized `0o700` paths and exclusive `create_new` staging files, restricted release redirects to `https://github.com/aissasell/lsi/releases/tag/` with strict SemVer tag validation, passed PowerShell arguments via environment variables, added `curl --globoff --proto-redir =https --max-redirs 5`, used `--no-same-owner --no-same-permissions` with `tar`, and ignored symlinks when locating the extracted binary.
- **TUI state sync, Kitty graphics cleanup & Help modal scrolling (`src/app.rs`, `src/ui.rs`, `src/main.rs`, `src/preview.rs`)**: Pruned stale multi-selection paths when changing or reloading directories, refreshed the Metadata pane after deleting/trashing items, cleared Kitty graphics overlays cleanly when switching away from images or opening modals/resizing/failing, added vertical scrolling (`j`/`k`, arrows, PageUp/PageDown, `g`/`G`, mouse wheel) with scroll indicators to the Help modal, switched `run_event_loop` to dirty-tracked redraws, avoided cancelling active previews on cache/picker control commands, and surfaced worker disconnects without hanging.
- **OSC CWD sanitization & video temp-file hardening (`src/term_cwd.rs`, `src/video_preview.rs`)**: Sanitized hostnames and stripped control characters before emitting OSC 7 / OSC 9;9 sequences, switched `ffprobe` metadata capture from shared `/tmp` files to bounded piped stdout, and isolated temporary video thumbnails with randomized `0o700` directories and `0o600` `create_new` files.
- **Timestamp safety, Trash permissions & parser accuracy (`src/fs_entry.rs`, `src/fs_ops.rs`, `src/metadata/`, `Cargo.toml`)**: Replaced infallible `SystemTime` conversions with fallible `system_time_to_local()` (`"-"` fallback on out-of-range dates), enforced `0o700`/`0o600` permissions on newly created Trash directories and `.trashinfo` files, made `create_entry()` directory leaf creation atomic via `create_dir()`, enforced PDF dictionary key/token delimiters so `/Title` does not match prefix keys like `/TitleFont`, detected cyclic OLE2 FAT and mini-FAT chains, scoped `libc` to Unix targets, and unified `flate2` on `rust_backend`.

## [1.9.0] - 2026-12-15

### Added

- **Configurable, type-aware Metadata Pane (`src/metadata/`, `src/app.rs`, `src/ui.rs`, `src/config.rs`, `src/cli.rs`, `src/keybinds.rs`)**: Added a dedicated right-hand Metadata Pane toggled via `m` (`toggle_metadata`) or launched with `--metadata` / `show_metadata = true`. Classifies entries (`Directory`, `Symlink`, `Image`, `Video`, `Pdf`, `.doc`/`.docx`/`.odt`, `Text`, `Binary`) and collects only fields enabled under `[metadata]` in `config.toml` using a fast synchronous Tier 1 pass plus a cancellable async LRU worker for deep inspection (image headers & optional EXIF, PDF Info Dictionary + XMP + encryption, Office/OpenDocument properties + encryption, directory counts, and `ffprobe` video streams). Gated heavy format parsers behind the default `rich-metadata` Cargo feature so `--no-default-features` remains minimal.

## [1.8.0] - 2026-12-11

### Added

- **Built-in self-updater & update-aware `--version` (`src/updater.rs`, `src/cli.rs`, `src/main.rs`)**: Added `lsi --update` with runtime install-method detection (`dnf`, `apt`, `pacman`, Homebrew, Nix, Cargo, local source build, standalone), pure-Rust SHA-256 verification against release checksums, and atomic binary replacement for standalone installs (printing native package-manager commands instead of overwriting managed files). Updated `lsi --version` (`-V`) to print the current version and notify when a newer release is available.

## [1.7.1] - 2026-12-09

### Added

- **Cancel yank/cut via `Esc` (`src/app.rs`, `src/ui.rs`)**: Pressing `Esc` in Normal mode now clears pending copy (`y`) or cut (`x`) clipboard items (`"Yank cancelled"` / `"Cut cancelled"`) after clearing multi-selection and active search filters, before exiting.

## [1.7.0] - 2026-12-09

### Added

- **On-demand list exit keybinding (`src/keybinds.rs`, `src/app.rs`, `src/ui.rs`, `src/main.rs`)**: Added customizable `exit_list` action (default `Ctrl+l` in Normal and Help modes) to quit, write `current_dir` to `--cwd-file` (`cd`), clear the UI, and print the full directory listing regardless of the configured `on_exit` mode.

### Changed

- **Three-state `on_exit` config option (`src/config.rs`, `src/cli.rs`, `src/app.rs`, `src/main.rs`)**: Replaced the boolean `list_on_exit` key in `config.toml` with `on_exit = "keep" | "list" | "clear"` (default `"keep"`). `"clear"` erases the entire inline viewport cleanly on exit without printing a listing, while `--list-on-exit` (`list`) and `--no-list-on-exit` (`keep`) CLI overrides remain supported.

## [1.6.1] - 2026-12-08

### Fixed

- **Dynamic `Date Modified` column width (`src/ui.rs`)**: Sized the `Date Modified` column dynamically to fit its header and visible human-readable timestamps (matching `Size`, `User`, and `Group`) so `Date Modified` and `Name` share the same 1-space inter-column gap as all other columns in both the live TUI and `--list-on-exit` output.

## [1.6.0] - 2026-12-07

### Added

- **Terminal working-directory sync for blocking openers (`src/term_cwd.rs`, `src/main.rs`, `src/openers.rs`)**: When launching a blocking opener (built-in `$EDITOR` or `[opener.*]` with `block = true`), `lsi` now sets the child process working directory to `current_dir` and emits an invisible TTY-guarded OSC 7 sequence (plus OSC 9;9 on Windows, with tmux DCS passthrough when `$TMUX` is set) to `stdout` so new terminal split panes open in the browsed folder. `orphan` and non-blocking openers do not emit it, and exiting without changing directory (`Q`, `Esc`, `Ctrl+c`, or without `--cwd-file`) restores OSC 7 to the original launch directory.
- **Copy file path shortcut (`src/clipboard.rs`, `src/keybinds.rs`, `src/app.rs`, `src/ui.rs`)**: Added customizable `copy_path` action (default `Y`) to copy selected item full path(s) (newline-separated when multi-selected, or `current_dir` when empty) to the system clipboard via `wl-copy`/`xclip`/`xsel`/`pbcopy`/`clip`/PowerShell with OSC 52 fallback for SSH and TTY sessions.
- **Modular inline entry notifications & theme colors (`src/app.rs`, `src/ui.rs`, `src/theme.rs`, `src/main.rs`)**: Added an auto-expiring per-entry inline notification placeholder rendered after item names (separate from multi-select `●` and yank/cut `+`/`✂` markers), wired `copy_path` (`Y`) to display `✓ path copied` or `✗ copy failed`, and added customizable `message_success` and `message_alert` color keys across all 7 built-in palettes and custom `themes/*.toml` files.

## [1.5.0] - 2026-12-01

### Added

- **Yazi-style custom openers (`src/openers.rs`, `src/config.rs`, `src/app.rs`, `src/ui.rs`, `src/main.rs`)**: Added `[opener]` and `[open]` configuration in `config.toml` supporting `run` (`%s`, `%s1`, `%d`, `%d1`, `"$@"`, `"$1"`, `%*`, `%1`), `block`, `orphan`, `desc`, `for` (`unix`, `linux`, `macos`, `windows`, `android`), `prepend_rules` / `rules` / `append_rules`, `url` (alias `name`) brace/case-sensitive globs, and pure-Rust MIME matching.
- **Interactive "Open with…" modal & multi-select opening (`src/app.rs`, `src/ui.rs`, `src/keybinds.rs`, `src/main.rs`)**: Added `InputMode::OpenWith` (`O` and `Shift+Enter` / `Shift+Return` via guarded `DISAMBIGUATE_ESCAPE_CODES` keyboard enhancement) with `j`/`k`/arrow wrapping and `1`–`9` hotkeys, plus multi-selected file opening via `Space` + `Enter` / `O` / `e`.

### Changed

- **Human-readable modification timestamps (`src/fs_entry.rs`, `src/ui.rs`, `src/video_preview.rs`)**: Replaced fixed `YYYY-MM-DD HH:MM` timestamps with relative phrasing up to 5 days (`less than min`, `1 min ago` / `N mins ago`, `1 hour ago` / `N hours ago`, `1 day ago HH:MM` / `N days ago HH:MM`) and `eza`-style dates with 3-letter month abbreviations beyond 5 days (`1 Dec 10:09` within 1 year; `1 Dec  2024` for 1 year or older / future timestamps).
- **Replaced `open_system` with `open_with` (`src/keybinds.rs`, `src/app.rs`)**: Bound `open_with` to `["O", "Shift+Enter"]` so `O` opens the interactive opener chooser modal instead of launching `xdg-open` directly.
- **Cyclic vertical selection (`src/app.rs`)**: Moving up from the first entry now wraps to the last entry, and moving down from the last entry wraps back to the first (while `Space` multi-selection on the last entry stays on the final row).

## [1.4.2] - 2026-11-28

### Added

- **Customizable entry & selection text styles (`src/theme.rs`, `src/ui.rs`)**: Added optional array syntax (`["<color>", "<style>", ...]`, `[[r, g, b], "<style>", ...]`, or style-only `["<style>"]`) for the 12 entry and selection foreground keys (`selected_fg`, `dir_fg`, `symlink_fg`, `broken_symlink_fg`, `exec_fg`, `hidden_fg`, `file_fg`, `code_fg`, `config_fg`, `doc_fg`, `archive_fg`, `media_fg`) in `themes/*.toml`, supporting `regular`, `bold`, `italic`, `underlined`, and `barred` (including `--list-on-exit` ANSI output and `selected_fg` highlight override).
- **List on exit option (`src/config.rs`, `src/cli.rs`, `src/app.rs`, `src/ui.rs`, `src/main.rs`)**: Added `list_on_exit` in `config.toml` (default `false`) along with `--list-on-exit` and `--no-list-on-exit` CLI overrides. When enabled, quitting `lsi` clears the inline TUI (closing previews, modals, borders, footer, selection highlights, and multi-select/clipboard markers) and prints the full directory listing with active theme colors, columns, and icons directly to stdout regardless of `max_rows` or viewport height.

## [1.4.0] - 2026-11-26

### Added

- **Extended syntax highlighting formats (`src/preview.rs`)**: Replaced `syntect`'s default syntax bundle with `two-face` (`syntect-fancy`, pure-Rust `fancy-regex`) to support a much broader range of formats including TOML, TypeScript/TSX, Dockerfile, Fish, Nix, Zig, Kotlin, Swift, INI, GraphQL, Svelte, Vue, Terraform, DotENV, and more, plus fallback filename/extension mappings for common aliases (`Cargo.lock`, `.env.*`, `.mdx`, `.jsx`, `.mjs`/`.cjs`, `.mts`/`.cts`, `Containerfile`, `justfile`, shell dotfiles, etc.).
- **Configurable syntax highlighting colorschemes (`src/preview.rs`, `src/config.rs`, `src/app.rs`)**: Added `syntax_theme` in `config.toml` (default `"auto"`) supporting all 32 embedded `two-face` themes with automatic UI-theme pairing (`Catppuccin Mocha`, `Dracula`, `Nord`, `gruvbox-dark`, `TwoDark`, `Solarized (light)`, `base16-ocean.dark`), plus custom `.tmTheme` loading from `$HOME/.config/lsi/themes/<name>.tmTheme` (`%USERPROFILE%\.config\lsi\themes\<name>.tmTheme` on Windows) via pure-Rust `syntect` `plist-load`. Custom `.tmTheme` files override embedded themes of the same name.

### Fixed

- **TypeScript vs. MPEG-TS preview detection (`src/video_preview.rs`, `src/preview.rs`)**: `.ts` and `.mts` files now inspect leading bytes to distinguish UTF-8 TypeScript source files from binary MPEG-TS video streams during preview.

## [1.3.0] - 2026-11-25

### Added

- **Cross-platform Windows support**:
  - **Filesystem metadata (`src/fs_entry.rs`)**: Gated POSIX/Unix `libc` lookups behind `#[cfg(unix)]` and added Windows metadata handling for permissions display, executable detection (`.exe`, `.bat`, `.cmd`, `.com`, `.ps1`), Windows `FILE_ATTRIBUTE_HIDDEN` detection, and `%USERNAME%` owner fallback.
  - **File operations (`src/fs_ops.rs`)**: Added cross-platform symlink copying (`symlink_file` / `symlink_dir` on Windows), directory-symlink-safe permanent deletion on Windows, cross-device move detection (`ErrorKind::CrossesDevices` / Windows error `17`), `\` rejection during inline rename, and `%LOCALAPPDATA%\lsi\Trash` / `%USERPROFILE%\.local\share\Trash` Trash directory fallbacks.
  - **Windows paths & editor fallbacks (`src/config.rs`, `src/app.rs`, `src/video_preview.rs`, `src/main.rs`)**: Added `%USERPROFILE%` fallbacks alongside `$HOME` for config lookup (`%USERPROFILE%\.config\lsi`), `~` home jump, and video thumbnail cache paths (`%USERPROFILE%\.cache`), plus Windows editor fallbacks (`nvim`, `vim`, `notepad`).

## [1.2.2] - 2026-11-23

### Added

- **Real file previews (`src/preview.rs`)**:
  - **Syntax highlighting**: Pure-Rust `syntect` (`default-fancy`) highlighting with lazy `OnceLock` initialization, extension/filename/shebang detection, active light/dark theme matching, and a `1000`-char line-length guard to avoid regex backtracking stalls on minified files.
  - **Terminal image previews**: `ratatui-image` + pruned pure-Rust `image` (`png`, `jpeg`, `gif`, `webp`, `bmp`, `ico`) supporting Kitty Graphics Protocol, iTerm2 inline images, Sixel, and Unicode half-blocks, with lazy stdio protocol probing, fast `Triangle` downscaling, `20 MiB` / `100 MP` decode limits, and Kitty overlay cleanup in `Viewport::Inline`.
  - **Asynchronous preview worker & LRU cache**: Dedicated `std::thread` + `mpsc` worker with request coalescing, `35 ms` image debounce, bounded 24-entry `lru::LruCache`, and conditional `event::poll` while loading (`0%` idle CPU).
  - **Preview scrolling & config/feature controls**: Scroll text/directory/metadata previews with `J` / `Alt+Down` and `K` / `Alt+Up` (`preview_scroll_down` / `preview_scroll_up` in `keybinds.toml`), configure `syntax_highlight`, `image_preview`, `video_preview`, `image_protocol`, and `preview_max_file_mb` in `config.toml`, and optionally disable default features via Cargo `--no-default-features` (`syntax-highlight`, `image-preview`).
- **Video thumbnail previews (`src/video_preview.rs`)**:
  - Checks cached thumbnails first (`$XDG_CACHE_HOME/lsi/thumbnails/` and FreeDesktop.org `$XDG_CACHE_HOME/thumbnails/`, falling back to `$HOME/.cache/lsi/thumbnails/` and `$HOME/.cache/thumbnails/` when `$XDG_CACHE_HOME` is unset, empty, or relative, with PNG `Thumb::MTime`/`Thumb::Size` freshness validation).
  - Falls back to external CLI extraction (`ffmpegthumbnailer`, then `ffmpeg` with keyframe input seeking, short-clip `0s` retry, active worker cancellation, and bounded disk caching).
  - Falls back to structured video metadata (`ffprobe` stream info + size/modified details) when CLI tools are unavailable or `video_preview = false`.

### Changed

- Removed the `Preview: <filename>` border title above the side-by-side preview pane.

## [1.2.0] - 2026-11-20

### Added

- **Custom keybindings (`$HOME/.config/lsi/keybinds.toml`)**: Added full TOML customization for all 51 actions across Normal, Search, Confirm Delete, Create Item, Rename Item, and Help modes (supporting single keys, arrays, modifier combos, and `[]` unbinding), with footer hints and the `?` help modal dynamically displaying active keybinds.

### Changed

- Moved custom themes from `$HOME/.config/lsi/theme.toml` to named `.toml` files under `$HOME/.config/lsi/themes/<name>.toml` selected via `theme = "<name>"` in `config.toml` or `--theme <name>`. Files matching built-in theme names are ignored, omitted color keys inherit from `eza-dark`, and missing custom files fall back to `eza-dark`.

## [1.1.0] - 2026-11-19

### Added

- **Multi-selection & file manipulation**:
  - `Space` toggles multi-selection on the highlighted entry (and advances one row), while `Esc` cancels multi-selection before clearing filters or exiting.
  - `y` yanks (copies), `x` cuts, and `p` pastes files and directories into the current directory (handling collisions and cross-device moves).
  - `Delete` moves selected items to the FreeDesktop.org Trash bin (`files/` + `info/*.trashinfo`).
  - `Shift+Delete` permanently deletes selected items after an inline `(y/N)` confirmation prompt.
- **New item creation (`a`)**: Reassigned `a` from toggling hidden files (kept on `.`) to an inline creation prompt (`NEW`) — enter a relative name and press `Enter` to create a file, or end the name with `/` (e.g., `newdir/`) to create a folder; press `Esc` to cancel.
- **Inline rename (`r`)**: Added interactive file/folder renaming on `r` (`RENAME`), prefilling the footer input with the highlighted item's full name (including extension) with cursor movement (`Left`/`Right`/`Home`/`End`/`Backspace`/`Delete`/`Ctrl+u`), `Enter` to confirm, and `Esc` to cancel.

### Changed

- Reassigned toggling the permissions column from `p` to `P` (`Shift+p`) so `p` can be used for paste.
- Reassigned reverse sort order from `r` to `R` (`Shift+r`) and moved manual directory refresh to `F5` / `Ctrl+r` so `r` can be used for renaming.

## [1.0.0] - 2026-11-19

### Added

- **User configuration (`$HOME/.config/lsi/config.toml`)**: Added TOML configuration loading with priority `CLI flags > config.toml > theme.toml > defaults`, supporting `show_borders`, `show_footer`, `show_hidden`, `long`, `show_permissions`, `show_ownership`, `show_time`, `show_size`, `show_icons`, `show_preview`, `dirs_first`, `reverse`, `sort`, `theme`, and `max_rows`.
- **Custom theme (`$HOME/.config/lsi/theme.toml`)**: Added custom palette loading (`--theme custom`) with support for hex (`#rrggbb` / `rrggbb`), `[r, g, b]` arrays, `rgb(r, g, b)` strings, and named terminal colors. When `theme.toml` exists, `custom` automatically becomes the default theme while preserving all 7 built-in themes in the `T` / `c` cycle.
- **Border and footer toggles**: Added `--borders` / `--no-borders`, `--footer` / `--no-footer`, and runtime `B` / `F` keybindings (dynamically adjusting inline viewport height).
- **Positive CLI overrides**: Added `--icons` and `--dirs-first` flags so CLI arguments can override `config.toml` values in either direction.
- **Shell integration (`--cwd-file <PATH>`)**:
  - Pressing `q` exits and writes `current_dir` to `--cwd-file` for Fish, Bash, and Zsh `cd`-on-exit wrappers.
  - Pressing `Q`, `Ctrl+c`, or `Esc` (when no search filter is active) exits without modifying the shell's working directory.
- **Documentation & CI**: Added the Astro Starlight documentation site in `docs/`, the `lsi` terminal-prompt-and-table SVG logo and favicon, and the initial GitHub Actions workflow.

## [0.2.0] - 2026-11-17

### Changed

- **Inline layout alignment**: Removed the top header bar and extra header row allocation so the directory table starts directly below the shell prompt.
- **In-terminal file opening**: Pressing `Enter`, `l`, or `Right` on a text file now opens it directly inside the current terminal via `$VISUAL` / `$EDITOR` instead of spawning an external terminal via `xdg-open`; `O` explicitly launches the system desktop opener (`xdg-open`).

### Added

- Initial `README.md` with installation, CLI options, and keybinding tables.

## [0.1.0] - 2026-11-17

### Added

- Initial release of `lsi`, an interactive `eza`-style file explorer built with Rust, `ratatui`, and `crossterm`.
- **Inline viewport with dynamic sizing**: Renders inline below the prompt (`Viewport::Inline`) and grows dynamically up to `-n` / `--max-rows` (default `20`), including a compact layout when height is `< 6`.
- **`eza`-inspired columns & Nerd Fonts**: Colorized Unix permissions (`-p`), human-readable sizes (`-s` / `--no-size`), UID/GID-resolved owner and group (`-o`), modification timestamps (`-t`), hidden file toggling (`-a`), and Nerd Font icons for folders, filenames, and extensions (`--no-icons`).
- **Navigation, preview & filtering**: Directory tree traversal (`h`/`j`/`k`/`l`, arrow keys, mouse scroll), back/forward navigation history (`-` / `+`), side-by-side preview pane (`v` / `Tab`), live `/` substring filtering, sorting (`--sort`, `-r`, `--no-dirs-first`), help modal (`?`), and 7 built-in color themes (`eza-dark`, `catppuccin`, `dracula`, `nord`, `gruvbox`, `tokyo-night`, `solarized-light`).

[1.9.0]: https://github.com/aissasell/lsi/compare/1.8.0...1.9.0
[1.8.0]: https://github.com/aissasell/lsi/compare/1.7.1...1.8.0
[1.7.1]: https://github.com/aissasell/lsi/compare/1.7.0...1.7.1
[1.7.0]: https://github.com/aissasell/lsi/compare/1.6.1...1.7.0
[1.6.1]: https://github.com/aissasell/lsi/compare/1.6.0...1.6.1
[1.6.0]: https://github.com/aissasell/lsi/compare/1.5.0...1.6.0
[1.5.0]: https://github.com/aissasell/lsi/compare/1.4.2...1.5.0
[1.4.2]: https://github.com/aissasell/lsi/compare/1.4.0...1.4.2
[1.4.0]: https://github.com/aissasell/lsi/compare/1.3.0...1.4.0
[1.3.0]: https://github.com/aissasell/lsi/compare/1.2.2...1.3.0
[1.2.2]: https://github.com/aissasell/lsi/compare/1.2...1.2.2
[1.2.0]: https://github.com/aissasell/lsi/compare/1.1...1.2
[1.1.0]: https://github.com/aissasell/lsi/compare/1.0.0...1.1
[1.0.0]: https://github.com/aissasell/lsi/compare/0.2.0...1.0.0
[0.2.0]: https://github.com/aissasell/lsi/compare/3de8ef3...0.2.0
[0.1.0]: https://github.com/aissasell/lsi/commit/3de8ef3
