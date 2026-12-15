---
title: Configuration (config.toml)
description: Reference for all options and aliases supported in $HOME/.config/lsi/config.toml.
---

`lsi` reads optional startup defaults from `$HOME/.config/lsi/config.toml` (or `%USERPROFILE%\.config\lsi\config.toml` on Windows), alongside [`themes/*.toml`](/lsi/reference/theme-toml/) for named custom colors and [`keybinds.toml`](/lsi/reference/keybindings/) for custom keyboard shortcuts. Values set in `config.toml` take priority over hard-coded defaults, while explicit CLI flags override `config.toml`.

If `config.toml` contains a syntax or type error, `lsi` falls back to defaults.

## Options

| Key | Aliases | Values / Type | Default | Description |
| --- | --- | --- | --- | --- |
| `show_borders` | `borders` | `true` \| `false` | `true` | Show or hide borders around the file table and preview pane |
| `show_footer` | `footer` | `true` \| `false` | `true` | Show or hide the footer status bar and keybind hint bar |
| `on_exit` | | `"keep"` \| `"list"` \| `"clear"` | `"keep"` | Visual behavior on exit: keep the rendered UI (`"keep"`), clear the UI and print the full directory listing regardless of `max_rows` (`"list"`), or erase the whole UI cleanly (`"clear"`) |
| `show_hidden` | `all`, `hidden` | `true` \| `false` | `false` | Show or hide dotfiles (hidden files and folders) |
| `long` | | `true` \| `false` | `false` | Enable permissions, ownership, time, and size columns together |
| `show_permissions` | `permissions` | `true` \| `false` | `false` | Show or hide the Unix permissions column |
| `show_ownership` | `ownership`, `user` | `true` \| `false` | `false` | Show or hide owner and group columns |
| `show_time` | `time`, `date` | `true` \| `false` | `false` | Show or hide the modification date and time column |
| `show_size` | `size` | `true` \| `false` | `true` | Show or hide the file size column |
| `show_icons` | `icons` | `true` \| `false` | `true` | Show or hide Nerd Font icons |
| `show_preview` | `preview` | `true` \| `false` | `false` | Open with the side-by-side preview pane enabled |
| `show_metadata` | | `true` \| `false` | `false` | Open with the side-by-side metadata pane enabled (`--metadata` overrides `--preview`) |
| `syntax_highlight` | | `true` \| `false` | `true` | Enable pure-Rust `syntect` syntax highlighting in text previews |
| `syntax_theme` | | `"auto"` \| built-in `two-face` theme name \| `<name>` matching `$HOME/.config/lsi/themes/<name>.tmTheme` | `"auto"` | Colorscheme for text syntax highlighting (`"auto"` pairs with the active UI theme; custom `.tmTheme` files override built-ins of the same name) |
| `image_preview` | | `true` \| `false` | `true` | Decode & render raster images (`png`, `jpeg`, `gif`, `webp`, `bmp`, `ico`) in the preview pane |
| `video_preview` | | `true` \| `false` | `true` | Preview cached or CLI-extracted (`ffmpegthumbnailer` / `ffmpeg`) video thumbnails with `ffprobe` metadata fallback |
| `image_protocol` | | `"auto"` \| `"kitty"` \| `"sixel"` \| `"iterm2"` \| `"halfblocks"` \| `"off"` (`"none"`) | `"auto"` | Preferred terminal graphics protocol for image previews |
| `preview_max_file_mb` | | integer (`>= 1`) | `20` | Maximum image file size (MiB) before skipping decode |
| `metadata_max_file_mb` | | integer (`>= 1`) | `preview_max_file_mb` (`20`) | Maximum file size (MiB) for PDF/document inspection in the metadata pane |
| `dirs_first` | | `true` \| `false` | `true` | Group directories before files when sorting |
| `reverse` | `sort_reverse` | `true` \| `false` | `false` | Reverse sort order |
| `sort` | `sort_field` | `"name"` \| `"size"` \| `"modified"` \| `"extension"` \| `"ext"` \| `"type"` | `"name"` | Field used to sort entries |
| `theme` | | `"eza-dark"` \| `"catppuccin"` \| `"dracula"` \| `"nord"` \| `"gruvbox"` \| `"tokyo-night"` \| `"solarized-light"` \| any `<name>` matching `$HOME/.config/lsi/themes/<name>.toml` | `"eza-dark"` | Initial color theme (falls back to `"eza-dark"` if missing; built-in names ignore files in `themes/`) |
| `max_rows` | `height` | integer (`>= 3`) | `20` | Maximum inline terminal rows used by the UI |

## Metadata Pane (`[metadata]`)

Enable or disable individual fields displayed in the type-aware metadata pane (`m` / `--metadata`). Disabled fields never perform extra syscalls, header reads, or container parsing.

- **`[metadata]`**: `type` (`true`), `size` (`true`), `permissions` (`true`), `owner` (`true`), `modified` (`true`), `octal_permissions` (`false`, Unix only), `created` (`false`), `accessed` (`false`), `inode` (`false`, Unix only), `hard_links` (`false`, Unix only), `full_path` (`false`)
- **`[metadata.directory]`**: `item_count` (`true`)
- **`[metadata.symlink]`**: `target` (`true`), `target_status` (`true`)
- **`[metadata.text]`**: `line_count` (`true`), `line_endings` (`true`, scanned up to 256 KiB)
- **`[metadata.image]`**: `dimensions` (`true`), `format` (`true`), `aspect_ratio` (`false`), `color_space` (`true`), `bit_depth` (`true`), `compression` (`false`), `chroma_subsampling` (`false`), `exif_camera` (`false`), `exif_date_taken` (`false`), `exif_exposure` (`false`), `exif_orientation` (`false`)
- **`[metadata.pdf]`**: `author` (`true`), `title` (`true`), `subject` (`true`), `keywords` (`true`), `creator` (`true`), `producer` (`false`), `version` (`true`), `page_count` (`true`), `security` (`true`), `source` (`false`, Info Dictionary vs XMP origin)
- **`[metadata.document]`**: `title` (`true`), `author` (`true`), `subject` (`true`), `keywords` (`true`), `creator` (`true`), `page_count` (`true`), `word_count` (`true`), `security` (`true`) — supports `.docx`, `.odt`, and `.doc`
- **`[metadata.video]`**: `duration` (`true`), `resolution` (`true`), `codec` (`true`), `frame_rate` (`false`), `bitrate` (`false`) — uses `ffprobe` when available

## Custom Openers (`[opener]` and `[open]`)

`lsi` supports Yazi-style custom file openers directly inside `config.toml` under `[opener]` and `[open]` tables (note that TOML tables must appear **after** all top-level options above).

### `[opener.<group>]`

Define named opener groups as arrays of tables (`[[opener.<group>]]` or `group = [ { ... } ]`):

| Field | Type | Default | Description |
| --- | --- | --- | --- |
| `run` | string | *(required)* | Command template to execute (`%s`, `%s1`, `%d`, `%d1`, `"$@"`, `"$1"`, or Windows `%*`/`%1`; if omitted, `"$@"` / `%*` is appended) |
| `block` | `true` \| `false` | `false` | Suspend `lsi`'s inline UI while the command runs (required for terminal programs like `nvim` or `less`) |
| `orphan` | `true` \| `false` | `false` | Detach the spawned process into its own session (`setsid` on Unix) so GUI apps keep running after `lsi` exits |
| `desc` | string | `run` value | Human-readable label displayed in the `O` / `Shift+Enter` **Open with…** modal |
| `for` | `"unix"` \| `"linux"` \| `"macos"` \| `"windows"` \| `"android"` | all platforms | Restrict this opener entry to a specific OS |

Two built-in opener groups exist automatically unless overridden in `[opener]`:
- `edit` — opens files in `$VISUAL` / `$EDITOR` inside the current terminal (`block = true`).
- `open` — launches the OS default desktop opener (`xdg-open` / `open` / `ShellExecute`), falling back to the preview pane or `$EDITOR` when headless.

### `[open]` Rules

Match files and directories to opener groups using ordered rules:

- `prepend_rules` — evaluated **before** built-in rules (highest priority).
- `rules` — if specified, **replaces** the built-in default rules.
- `append_rules` — evaluated **after** `rules` / built-in rules.

Each rule supports:

| Field | Type | Description |
| --- | --- | --- |
| `url` *(alias `name`)* | glob string | Matches filename (or full path when `/` is present). Trailing `/` matches directories only; without `/`, matches non-directories only. Supports `*`, `?`, `[a-z]`, `{a,b}`, and `\s` prefix for case-sensitive matching |
| `mime` | glob string | Matches detected MIME type (for example `"video/*"`, `"text/*"`, `"inode/directory"`, `"application/{json,ndjson,xml}"`) |
| `use` | string \| string[] | Opener group name (or ordered list) to offer; the first opener is used on `Enter`/`l`/`Right`, and all resolved openers appear in `O`/`Shift+Enter` |

Default built-in `[open]` rules:
1. `{ mime = "inode/directory", use = ["open", "edit"] }` *(used by `O` / `Shift+Enter`; `Enter` / `l` / `Right` always descends into folders)*
2. `{ mime = "text/*", use = ["edit", "open"] }`
3. `{ mime = "application/{json,ndjson,xml}", use = ["edit", "open"] }`
4. `{ url = "*", use = ["open", "edit"] }`

## Full Example

```toml
# $HOME/.config/lsi/config.toml
show_borders = true
show_footer = true
on_exit = "keep"
show_hidden = false
long = false
show_permissions = false
show_ownership = false
show_time = false
show_size = true
show_icons = true
show_preview = false
show_metadata = false
syntax_highlight = true
# syntax_theme = "auto"
image_preview = true
video_preview = true
image_protocol = "auto"
preview_max_file_mb = 20
# metadata_max_file_mb = 20
dirs_first = true
reverse = false
sort = "name"
# theme = "eza-dark"
max_rows = 20

[opener]
play = [
  { run = 'mpv %s', orphan = true, desc = "Play with mpv", for = "unix" },
]
pdf = [
  { run = 'zathura %s1', orphan = true, desc = "Zathura", for = "linux" },
  { run = 'open -a Preview %s1', desc = "Preview", for = "macos" },
]

[open]
prepend_rules = [
  { url = "*.pdf", use = ["pdf", "open"] },
  { mime = "video/*", use = ["play", "open"] },
  { url = "*.{json,toml,yaml,yml}", use = ["edit", "open"] },
]
```
