---
title: Shell Integration
description: Change your shell's current working directory when exiting lsi with q, or exit without changing directory using Q or Esc.
---

Because child processes cannot directly modify their parent shell's working directory, `lsi` supports a `--cwd-file <PATH>` flag (similar to `yazi`). When wrapped in a small shell function, you can browse directories interactively and choose whether to `cd` upon exiting.

## Exit Behavior

| Key | Behavior |
| --- | --- |
| `q` | Exits `lsi` (following `on_exit`) and writes `current_dir` to `--cwd-file` so the shell wrapper executes `cd`. |
| `Ctrl+l` | Exits `lsi`, writes `current_dir` to `--cwd-file` (`cd`), and prints the directory listing regardless of `on_exit`. |
| `Q` | Exits `lsi` **without** writing `--cwd-file` (keeps your original shell directory). |
| `Esc` | Clears multi-selection, active search filter, or pending yank/cut clipboard in order; otherwise exits **without** writing `--cwd-file`. |
| `Ctrl+c` | Exits `lsi` **without** writing `--cwd-file`. |

:::tip
Using `q` to jump into the folder you browsed to and `Q` / `Esc` to cancel back to where you started lets one wrapper function act as both an interactive `ls` and an interactive `cd`.
:::

## Shell Wrapper Functions

### Fish

Add this function to `~/.config/fish/config.fish` (or `~/.config/fish/functions/l.fish`):

```fish
function l
    set tmp (mktemp -t "lsi-cwd.XXXXXX")
    command lsi $argv --cwd-file="$tmp"
    if read -z cwd <"$tmp"; and [ "$cwd" != "$PWD" ]; and test -d "$cwd"
        builtin cd -- "$cwd"
    end
    rm -f -- "$tmp"
end
```

### Bash

Add this function to `~/.bashrc`:

```bash
function l() {
    local tmp="$(mktemp -t "lsi-cwd.XXXXXX")" cwd
    command lsi "$@" --cwd-file="$tmp"
    IFS= read -r -d '' cwd < "$tmp"
    if [ -n "$cwd" ] && [ "$cwd" != "$PWD" ] && [ -d "$cwd" ]; then
        builtin cd -- "$cwd"
    fi
    rm -f -- "$tmp"
}
```

### Zsh

Add this function to `~/.zshrc`:

```zsh
function l() {
    local tmp="$(mktemp -t "lsi-cwd.XXXXXX")" cwd
    command lsi "$@" --cwd-file="$tmp"
    IFS= read -r -d '' cwd < "$tmp"
    if [ -n "$cwd" ] && [ "$cwd" != "$PWD" ] && [ -d "$cwd" ]; then
        builtin cd -- "$cwd"
    fi
    rm -f -- "$tmp"
}
```

### PowerShell

Add this function to your PowerShell profile (`$PROFILE` — works in Windows PowerShell 5.1, PowerShell 7+ on Windows, and `pwsh` on Linux/macOS; create the file first with `New-Item -ItemType File -Path $PROFILE -Force` if it does not exist):

```powershell
function l {
    $tmp = [System.IO.Path]::GetTempFileName()
    try {
        lsi @args "--cwd-file=$tmp"
        $cwd = [System.IO.File]::ReadAllText($tmp, [System.Text.Encoding]::UTF8).Trim()
        if ($cwd -and $cwd -ne $PWD.ProviderPath -and (Test-Path -LiteralPath $cwd -PathType Container)) {
            Set-Location -LiteralPath $cwd
        }
    } finally {
        Remove-Item -LiteralPath $tmp -ErrorAction SilentlyContinue
    }
}
```

After reloading your shell config, run `l` (with any `lsi` flags like `l -la` or `l --preview`), navigate into a folder, and press `q` to `cd` there—or press `Q` / `Esc` to exit without moving.

## Terminal Split Panes & Blocking Openers (OSC 7)

When you open a file using a blocking opener (such as built-in `$EDITOR` / `nvim`, or a `[opener.*]` rule with `block = true`), `lsi`:

1. Sets the spawned process's working directory to `lsi`'s current browsed directory.
2. Emits an invisible **OSC 7** sequence (plus **OSC 9;9** on Windows) to `stdout` when attached to a TTY (using tmux DCS passthrough when `$TMUX` is set).

This ensures terminal split panes or new tabs opened while your editor is running inherit the browsed directory instead of `lsi`'s original launch directory. Non-blocking (`block = false`), `orphan = true`, and system openers do not emit OSC 7, and exiting `lsi` without changing directories (`Q`, `Esc`, `Ctrl+c`, or when `--cwd-file` is omitted) restores the terminal's OSC 7 directory back to the original launch folder.
