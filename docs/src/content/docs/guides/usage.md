---
title: Navigation & Usage
description: Scroll through entries, navigate folder trees and history, open files in $EDITOR, toggle columns, preview files, and filter live.
---

`lsi` combines the visual clarity of `eza` with keyboard- and mouse-driven navigation right under your prompt.

## Inline Viewport & Dynamic Height

By default, `lsi` dynamically sizes its inline viewport to fit the number of visible entries plus UI chrome, up to `--max-rows` (`-n`, default `20`):

- **Standard mode** (`max_rows >= 6`): renders rounded borders (when `show_borders` is enabled), visible entries, and the 2-line footer showing the current directory path (left-truncated on narrow widths), auto-clearing status notifications, and keybind hints (when `show_footer` is enabled).
- **Compact mode** (`max_rows < 6`): omits outer borders and collapses the footer to a single status/hint line so small inline heights remain usable.

You can adjust the cap at launch (`lsi -n 12`), in `config.toml` (`max_rows = 12`), or toggle borders (`B`) and footer (`F`) interactively at runtime. Setting `on_exit = "list"` in `config.toml` (or passing `--list-on-exit` / pressing `Ctrl+l`) clears the inline TUI on quit and prints the full directory listing to stdout regardless of `--max-rows`, while `on_exit = "clear"` erases the whole TUI without printing a listing.

## Scrolling & Tree Navigation

- **Vertical scrolling**: Use `j` / `Down`, `k` / `Up`, mouse scroll wheel, `Ctrl+d` / `PgDn`, `Ctrl+u` / `PgUp`, `g` / `Home`, and `G` / `End`. Moving up from the first entry wraps to the last entry, and moving down from the last entry wraps back to the first.
- **Entering folders**: Press `l`, `Right`, or `Enter` on a directory (or symlink pointing to a directory) to descend into it. `lsi` remembers the last selected entry per visited directory.
- **Parent folder**: Press `h`, `Left`, or `Backspace` to move up to the parent directory—automatically selecting the folder you exited.
- **Navigation history**: Move backward and forward through your visited directories with `-` / `[` / `b` (back) and `+` / `=` / `]` / `w` (forward).
- **Quick jumps & refresh**: Press `~` to jump to `$HOME` (`%USERPROFILE%` on Windows), or `F5` / `Ctrl+r` to reload the current directory.

## Opening Files & Custom Openers

- **Default opener (`Enter` / `l` / `Right`)**: Navigates into directories, or opens the selected file(s) (including multi-selected items marked with `Space`) using the first matching rule in `[open]` from [Configuration (`config.toml`)](/lsi/reference/configuration/#custom-openers-opener-and-open). By default, text/JSON/XML files open in `$VISUAL` / `$EDITOR` inside the current terminal (falling back to `vi` / `nano` on Unix, or `nvim` / `vim` / `notepad` on Windows), while binary/media files use the system desktop opener (`xdg-open` / `open::that_detached`).
- **Open with… modal (`O` or `Shift+Enter`)**: Opens an interactive chooser modal listing all matching openers for the highlighted or multi-selected file(s) or directory (`j`/`k` or arrows to navigate, `1`–`9` or `Enter` to launch, `Esc`/`q` to cancel). Note: `Shift+Enter` (`Shift+Return`) requires a terminal supporting Kitty keyboard protocol escape disambiguation; `O` works on all terminals.
- **Force editor (`e`)**: Opens any selected file(s) unconditionally in `$VISUAL` / `$EDITOR` (or your overridden `[opener].edit`).
- **Headless fallback**: When using the built-in system opener on Linux without `DISPLAY` or `WAYLAND_DISPLAY`, `lsi` falls back to `$EDITOR` for text files or opens the preview pane for binary files.

## Toggling Metadata Columns & UI Chrome

All launch flags can also be toggled live while browsing:

| Key | Toggles |
| --- | --- |
| `.` | Hidden files and folders (dotfiles) |
| `P` | Unix permissions (`drwxr-xr-x`) |
| `o` or `u` | Owner and group columns |
| `t` | Modification date and time (relative up to 5 days, then `eza`-style `1 Dec 10:09` / `1 Dec 2024`) |
| `S` | File size column |
| `i` | Nerd Font icons |
| `L` | All long metadata columns (`P`, `o`, `t`, `S`) at once |
| `B` | Borders around table and preview panes |
| `F` | Footer status bar and keybind hints |

## File Manipulation & Multi-Selection

- **Multi-select (`Space`)**: Press `Space` to mark or unmark the highlighted file or folder and advance down one row (`●` marks selected items). Press `Esc` to clear the selection.
- **Copy (`y`), Cut (`x`), and Paste (`p`)**: Yank or cut the multi-selected items (or the currently highlighted item if none are marked), navigate to a target folder, and press `p` to paste (press `Esc` to cancel pending yanked/cut items). Name collisions automatically receive `_copy` / `_copy_2` suffixes.
- **Copy path (`Y`)**: Copy the full path(s) of the selected item(s) (newline-separated when multi-selected, or the current directory when empty) to the system clipboard and display a temporary `✓ path copied` notification next to the item name (customizable via `message_success` and `message_alert` in `themes/*.toml`).
- **Trash (`Delete`)**: Moves selected items to your FreeDesktop.org Trash bin (`$XDG_DATA_HOME/Trash` or `$HOME/.local/share/Trash`, falling back to `%LOCALAPPDATA%\lsi\Trash` or `%USERPROFILE%\.local\share\Trash` on Windows) with `.trashinfo` metadata.
- **Permanent Delete (`Shift+Delete`)**: Prompts with `(y/N)` in the footer before permanently deleting files or directory trees (symlinks are unlinked without deleting their target).
- **New File or Folder (`a`)**: Opens a `NEW` prompt in the footer — type a name and press `Enter` to create a file, or end the name with `/` (e.g., `newdir/`) to create a folder (nested relative paths create missing parent folders automatically). Press `Esc` to cancel.
- **Rename (`r`)**: Opens a `RENAME` prompt in the footer prefilled with the highlighted file or folder's full name (including extension), allowing edits to any part of the name or extension using `Left` / `Right` / `Home` / `End`, `Backspace` / `Delete`, or `Ctrl+u`. Press `Enter` to apply or `Esc` to cancel.

## Side-by-Side Preview & Live Search

- **Preview pane (`v` or `Tab`)**: Splits the inline area (`60%` table / `40%` preview when metadata columns are shown, or `40%` table / `60%` preview when all metadata columns are hidden, at terminal width `>= 60`) to asynchronously display an icon-annotated directory listing, up to 200 lines / 64 KiB of syntax-highlighted text (`syntect` + `two-face` with configurable `syntax_theme`, guarded against minified files), inline image previews (Kitty Graphics, iTerm2, Sixel, or Unicode half-blocks via `ratatui-image`), or video thumbnails (looking up cached thumbnails under `$XDG_CACHE_HOME/thumbnails` / `$HOME/.cache/thumbnails` — or `%USERPROFILE%\.cache\thumbnails` on Windows — and `$XDG_CACHE_HOME/lsi/thumbnails` / `$HOME/.cache/lsi/thumbnails`, extracting via `ffmpegthumbnailer` or `ffmpeg` on cache miss, and falling back to structured `ffprobe` / file metadata). Use `J` / `Alt+Down` and `K` / `Alt+Up` to scroll long text, directory, or metadata previews.
- **Metadata pane (`m` or `--metadata`)**: Switches the right-hand pane to inspect only the currently highlighted item with configurable, type-aware fields (`Directory`, `Symlink`, `Text`, `Image` headers & optional EXIF, `PDF` Info Dictionary + XMP + encryption, `.docx`/`.odt`/`.doc` properties + encryption, `Video` via `ffprobe`, and `Binary`). Disabled `[metadata*]` toggles in `config.toml` perform zero extra I/O, and scrolling uses `J` / `K` (`Alt+Down` / `Alt+Up`).
- **Live filter (`/`)**: Enters filter mode and filters entries in the current folder in real time by case-insensitive substring match:
  - Press `Enter` to lock the filter and resume navigating the filtered results.
  - Press `Esc` to clear the filter and return to normal navigation.
- **Recursive search (`f`)**: Walks the current folder and all subfolders asynchronously (breadth-first, streaming results into the main table with dimmed relative parent directories and live Preview/Metadata panes) and ranks matches with smart substring + fuzzy scoring (supporting space-separated multi-term queries):
  - Respects `show_hidden` (`.`) and skips `.git` and `.gitignore` rules by default.
  - Press `Alt+i` in Find mode to toggle `.gitignore` filtering on/off live.
  - Use `Up` / `Down` (or `Ctrl+p` / `Ctrl+n`) to move selection while typing, `Ctrl+u` to clear the query, `Enter` to lock results in Normal mode (so you can open, enter matched folders, yank, copy path, rename, or delete nested items), and `Esc` to cancel and restore the folder view.

## Sorting

- `s`: Cycle sort field (`name` → `size` → `modified` → `ext` → `type`).
- `R`: Reverse sort direction.
- `d`: Toggle grouping directories before files.
