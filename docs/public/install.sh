#!/bin/sh
set -eu

# Smart installer for lsi:
# - Uses Fedora Copr (`dnf`) on standard Fedora systems (automatic `dnf upgrade`)
# - Uses the APT repository on Debian/Ubuntu systems (automatic `apt upgrade`)
# - Uses the Pacman repository on Arch Linux systems (automatic `pacman -Syu`)
# - Falls back to cargo-dist's standalone installer (`~/.local/bin/lsi`) elsewhere or with --standalone

STANDALONE_INSTALLER_URL="https://github.com/aissasell/lsi/releases/latest/download/lsi-installer.sh"
APT_PUBKEY_URL="https://aissasell.github.io/apt/pubkey.gpg"
APT_REPO_LINE="deb [signed-by=/etc/apt/keyrings/aissasell.asc] https://aissasell.github.io/apt stable main"
ARCH_PUBKEY_URL="https://aissasell.github.io/arch/pubkey.gpg"

force_standalone=0
if [ "${LSI_INSTALL_METHOD:-}" = "standalone" ]; then
  force_standalone=1
fi

for arg in "$@"; do
  case "$arg" in
  --standalone)
    force_standalone=1
    ;;
  -h | --help)
    cat <<'EOF'
Install lsi (interactive terminal file explorer).

Options:
  --standalone   Force installing the prebuilt standalone binary (~/.local/bin/lsi)
                 instead of configuring native dnf (Copr), apt, or pacman repositories.
  -h, --help     Show this help message and exit.
EOF
    exit 0
    ;;
  esac
done

tmp_files=""
cleanup_tmp() {
  for f in $tmp_files; do
    rm -f "$f"
  done
}
trap 'cleanup_tmp' EXIT
trap 'cleanup_tmp; exit 129' HUP
trap 'cleanup_tmp; exit 130' INT
trap 'cleanup_tmp; exit 143' TERM

make_tmp() {
  tmp_path="$(mktemp)"
  tmp_files="${tmp_files} ${tmp_path}"
  printf '%s\n' "$tmp_path"
}

have_cmd() {
  command -v "$1" >/dev/null 2>&1
}

download_file() {
  url="$1"
  dest="$2"
  if have_cmd curl; then
    curl --proto '=https' --tlsv1.2 -fsSL -o "$dest" "$url"
  elif have_cmd wget; then
    wget --https-only --secure-protocol=TLSv1_2 -qO "$dest" "$url"
  else
    printf 'Error: curl or wget is required to install lsi.\n' >&2
    exit 1
  fi
}

is_supported_linux_repo_arch() {
  case "${1:-}" in
  x86_64 | amd64 | aarch64 | arm64) return 0 ;;
  *) return 1 ;;
  esac
}

run_priv() {
  if [ "$(id -u)" -eq 0 ]; then
    "$@"
  else
    sudo "$@"
  fi
}

can_elevate() {
  [ "$(id -u)" -eq 0 ] || have_cmd sudo
}

warn_if_local_shadows() {
  local_bin="${HOME:-}/.local/bin/lsi"
  if [ -n "${HOME:-}" ] && [ -x "$local_bin" ]; then
    printf '\nNotice: %s already exists and may shadow /usr/bin/lsi in your PATH.\n' "$local_bin" >&2
    printf 'If `which lsi` still points there, remove it with: rm -f "%s"\n' "$local_bin" >&2
  fi
}

install_standalone() {
  if ! have_cmd tar || ! have_cmd xz; then
    printf 'Error: standalone installation requires both `tar` and `xz` to extract release archives.\n' >&2
    printf 'Install `xz-utils` (Debian/Ubuntu) or `xz` (Fedora/Arch/Alpine) and re-run the installer.\n' >&2
    exit 1
  fi
  printf 'Installing standalone lsi binary (~/.local/bin)...\n'
  tmp_installer="$(make_tmp)"
  download_file "$STANDALONE_INSTALLER_URL" "$tmp_installer"
  if [ ! -s "$tmp_installer" ]; then
    printf 'Error: downloaded installer from %s is empty.\n' "$STANDALONE_INSTALLER_URL" >&2
    exit 1
  fi
  sh "$tmp_installer"
}

is_armored_pgp_key() {
  awk '
    BEGIN { saw_begin = 0; saw_end = 0; bad = 0 }
    {
      sub(/\r$/, "")
      if (!saw_begin) {
        if ($0 == "") next
        if ($0 == "-----BEGIN PGP PUBLIC KEY BLOCK-----") { saw_begin = 1; next }
        bad = 1
        exit 1
      }
      if ($0 == "-----END PGP PUBLIC KEY BLOCK-----") { saw_end = 1; exit 0 }
    }
    END { exit((!bad && saw_begin && saw_end) ? 0 : 1) }
  ' "$1"
}

extract_valid_fpr() {
  gpg --show-keys --with-colons "$1" 2>/dev/null | awk -F: '/^fpr:/ && length($10) == 40 && $10 ~ /^[0-9A-Fa-f]+$/ {print toupper($10); exit}'
}

verify_key_fingerprint() {
  key_file="$1"
  source_url="$2"
  key_fpr="$(extract_valid_fpr "$key_file")"
  if [ -z "$key_fpr" ]; then
    printf 'Error: failed to read valid 40-hex GPG fingerprint from %s.\n' "$source_url" >&2
    exit 1
  fi
  if [ -n "${LSI_GPG_FINGERPRINT:-}" ]; then
    expected_fpr="$(printf '%s' "$LSI_GPG_FINGERPRINT" | tr -d '[:space:]' | tr '[:lower:]' '[:upper:]')"
    if [ "$key_fpr" != "$expected_fpr" ]; then
      printf 'Error: GPG fingerprint mismatch (expected %s, got %s).\n' "$expected_fpr" "$key_fpr" >&2
      exit 1
    fi
  fi
  printf '%s\n' "$key_fpr"
}

install_fedora_copr() {
  printf 'Detected Fedora; enabling Copr repository aissasell/lsi and installing lsi via dnf...\n'
  run_priv dnf copr enable -y aissasell/lsi
  run_priv dnf install -y lsi
  warn_if_local_shadows
}

install_debian_apt() {
  printf 'Detected Debian/Ubuntu; configuring APT repository and installing lsi via apt...\n'
  run_priv install -d -m 0755 /etc/apt/keyrings
  tmp_key="$(make_tmp)"
  download_file "$APT_PUBKEY_URL" "$tmp_key"
  if have_cmd gpg; then
    verify_key_fingerprint "$tmp_key" "$APT_PUBKEY_URL" >/dev/null
  elif [ -n "${LSI_GPG_FINGERPRINT:-}" ]; then
    printf 'Error: gpg is required to verify LSI_GPG_FINGERPRINT.\n' >&2
    exit 1
  elif ! is_armored_pgp_key "$tmp_key"; then
    printf 'Error: downloaded file from %s is not a valid ASCII-armored PGP public key.\n' "$APT_PUBKEY_URL" >&2
    exit 1
  fi
  run_priv install -m 0644 "$tmp_key" /etc/apt/keyrings/aissasell.asc

  if [ "$(id -u)" -eq 0 ]; then
    printf '%s\n' "$APT_REPO_LINE" >/etc/apt/sources.list.d/aissasell.list
  else
    printf '%s\n' "$APT_REPO_LINE" | sudo tee /etc/apt/sources.list.d/aissasell.list >/dev/null
  fi
  run_priv rm -f /etc/apt/keyrings/aissasell.gpg

  run_priv env DEBIAN_FRONTEND=noninteractive apt-get update
  run_priv env DEBIAN_FRONTEND=noninteractive apt-get install -y lsi
  warn_if_local_shadows
}

install_arch_pacman() {
  printf 'Detected Arch Linux; configuring Pacman repository [aissasell] and installing lsi via pacman...\n'
  tmp_key="$(make_tmp)"
  download_file "$ARCH_PUBKEY_URL" "$tmp_key"
  key_fpr="$(verify_key_fingerprint "$tmp_key" "$ARCH_PUBKEY_URL")"

  run_priv pacman-key --add "$tmp_key"
  run_priv pacman-key --lsign-key "$key_fpr"

  if ! grep -q '^\[aissasell\]' /etc/pacman.conf 2>/dev/null; then
    if [ "$(id -u)" -eq 0 ]; then
      printf '\n[aissasell]\nServer = https://aissasell.github.io/arch/$arch\n' >>/etc/pacman.conf
    else
      printf '\n[aissasell]\nServer = https://aissasell.github.io/arch/$arch\n' | sudo tee -a /etc/pacman.conf >/dev/null
    fi
  fi

  if [ -r /dev/tty ]; then
    printf 'Configured [aissasell] repository. Running interactive pacman upgrade/install...\n'
    run_priv pacman -Syu lsi </dev/tty
    warn_if_local_shadows
  else
    printf '\nConfigured [aissasell] repository and trusted signing key.\n'
    printf 'Run `sudo pacman -Syu lsi` in an interactive terminal to install lsi safely.\n'
  fi
}

if [ "$force_standalone" -eq 1 ]; then
  install_standalone
  exit 0
fi

os_name="$(uname -s 2>/dev/null || printf 'unknown')"
arch_name="$(uname -m 2>/dev/null || printf 'unknown')"
if [ "$os_name" = "Linux" ] && [ -r /etc/os-release ]; then
  distro_id=""
  distro_like=""
  # Parse /etc/os-release safely without sourcing arbitrary shell code
  while IFS='=' read -r key val; do
    val="${val#\"}"
    val="${val%\"}"
    val="${val#\'}"
    val="${val%\'}"
    case "$key" in
    ID) distro_id="$val" ;;
    ID_LIKE) distro_like="$val" ;;
    esac
  done </etc/os-release

  if [ "$distro_id" = "fedora" ]; then
    if ! can_elevate; then
      printf 'Notice: Fedora detected, but root or sudo is unavailable; falling back to standalone install.\n' >&2
    elif [ -e /run/ostree-booted ]; then
      printf 'Notice: Fedora OSTree detected; falling back to standalone install.\n' >&2
    elif ! have_cmd dnf; then
      printf 'Notice: Fedora detected, but dnf is unavailable; falling back to standalone install.\n' >&2
    else
      install_fedora_copr
      exit 0
    fi
  else
    case " $distro_id $distro_like " in
    *" debian "* | *" ubuntu "*)
      if ! can_elevate; then
        printf 'Notice: Debian/Ubuntu detected, but root or sudo is unavailable; falling back to standalone install.\n' >&2
      elif ! is_supported_linux_repo_arch "$arch_name"; then
        printf 'Notice: Debian/Ubuntu detected, but architecture %s has no APT repository package; falling back to standalone install.\n' "$arch_name" >&2
      elif ! have_cmd apt-get; then
        printf 'Notice: Debian/Ubuntu detected, but apt-get is unavailable; falling back to standalone install.\n' >&2
      elif ! have_cmd curl && ! have_cmd wget; then
        printf 'Notice: Debian/Ubuntu detected, but neither curl nor wget is available; falling back to standalone install.\n' >&2
      else
        install_debian_apt
        exit 0
      fi
      ;;
    *" arch "* | *" archlinux "*)
      if ! can_elevate; then
        printf 'Notice: Arch Linux detected, but root or sudo is unavailable; falling back to standalone install.\n' >&2
      elif [ -e /etc/steamos-release ]; then
        printf 'Notice: SteamOS detected; falling back to standalone install.\n' >&2
      elif ! is_supported_linux_repo_arch "$arch_name"; then
        printf 'Notice: Arch Linux detected, but architecture %s has no Pacman repository package; falling back to standalone install.\n' "$arch_name" >&2
      elif ! have_cmd pacman || ! have_cmd pacman-key || ! have_cmd gpg; then
        printf 'Notice: Arch Linux detected, but pacman, pacman-key, or gpg is unavailable; falling back to standalone install.\n' >&2
      elif ! have_cmd curl && ! have_cmd wget; then
        printf 'Notice: Arch Linux detected, but neither curl nor wget is available; falling back to standalone install.\n' >&2
      else
        install_arch_pacman
        exit 0
      fi
      ;;
    esac
  fi
fi

install_standalone
