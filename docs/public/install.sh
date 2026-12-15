#!/bin/sh
set -eu

# Smart installer for lsi:
# - Uses Fedora Copr (`dnf`) on standard Fedora systems (automatic `dnf upgrade`)
# - Uses the APT repository on Debian/Ubuntu systems (automatic `apt upgrade`)
# - Uses the Pacman repository on Arch Linux systems (automatic `pacman -Syu`)
# - Falls back to cargo-dist's standalone installer (`~/.local/bin/lsi`) elsewhere or with --standalone

STANDALONE_INSTALLER_URL="https://github.com/aissasell/lsi/releases/latest/download/lsi-installer.sh"
APT_PUBKEY_URL="https://aissasell.github.io/apt/pubkey.gpg"
APT_REPO_LINE="deb [signed-by=/etc/apt/keyrings/aissasell.gpg] https://aissasell.github.io/apt stable main"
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

have_cmd() {
  command -v "$1" >/dev/null 2>&1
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
  printf 'Installing standalone lsi binary (~/.local/bin)...\n'
  if have_cmd curl; then
    curl --proto '=https' --tlsv1.2 -LsSf "$STANDALONE_INSTALLER_URL" | sh
  elif have_cmd wget; then
    wget -qO- "$STANDALONE_INSTALLER_URL" | sh
  else
    printf 'Error: curl or wget is required to install lsi.\n' >&2
    exit 1
  fi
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
  tmp_gpg="$(mktemp)"
  trap 'rm -f "$tmp_gpg"' EXIT HUP INT TERM
  curl -fsSL "$APT_PUBKEY_URL" | gpg --dearmor --yes -o "$tmp_gpg"
  run_priv install -m 0644 "$tmp_gpg" /etc/apt/keyrings/aissasell.gpg
  rm -f "$tmp_gpg"
  trap - EXIT HUP INT TERM

  if [ "$(id -u)" -eq 0 ]; then
    printf '%s\n' "$APT_REPO_LINE" >/etc/apt/sources.list.d/aissasell.list
  else
    printf '%s\n' "$APT_REPO_LINE" | sudo tee /etc/apt/sources.list.d/aissasell.list >/dev/null
  fi

  run_priv apt-get update
  run_priv apt-get install -y lsi
  warn_if_local_shadows
}

install_arch_pacman() {
  printf 'Detected Arch Linux; configuring Pacman repository [aissasell] and installing lsi via pacman...\n'
  tmp_key="$(mktemp)"
  trap 'rm -f "$tmp_key"' EXIT HUP INT TERM
  curl -fsSL "$ARCH_PUBKEY_URL" -o "$tmp_key"

  key_fpr="$(gpg --show-keys --with-colons "$tmp_key" 2>/dev/null | awk -F: '/^fpr:/ {print $10; exit}')"
  if [ -z "$key_fpr" ]; then
    printf 'Error: failed to read GPG key fingerprint from %s.\n' "$ARCH_PUBKEY_URL" >&2
    exit 1
  fi

  run_priv pacman-key --add "$tmp_key"
  run_priv pacman-key --lsign-key "$key_fpr"
  rm -f "$tmp_key"
  trap - EXIT HUP INT TERM

  if ! grep -q '^\[aissasell\]' /etc/pacman.conf 2>/dev/null; then
    if [ "$(id -u)" -eq 0 ]; then
      printf '\n[aissasell]\nServer = https://aissasell.github.io/arch/$arch\n' >>/etc/pacman.conf
    else
      printf '\n[aissasell]\nServer = https://aissasell.github.io/arch/$arch\n' | sudo tee -a /etc/pacman.conf >/dev/null
    fi
  fi

  run_priv pacman -Syu --noconfirm lsi
  warn_if_local_shadows
}

if [ "$force_standalone" -eq 1 ]; then
  install_standalone
  exit 0
fi

os_name="$(uname -s 2>/dev/null || printf 'unknown')"
if [ "$os_name" = "Linux" ] && [ -r /etc/os-release ] && can_elevate; then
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

  if [ "$distro_id" = "fedora" ] && [ ! -e /run/ostree-booted ] && have_cmd dnf; then
    install_fedora_copr
    exit 0
  fi

  case " $distro_id $distro_like " in
  *" debian "* | *" ubuntu "*)
    if have_cmd apt-get && have_cmd gpg && have_cmd curl; then
      install_debian_apt
      exit 0
    fi
    ;;
  *" arch "* | *" archlinux "*)
    if [ ! -e /etc/steamos-release ] && have_cmd pacman && have_cmd pacman-key && have_cmd gpg && have_cmd curl; then
      install_arch_pacman
      exit 0
    fi
    ;;
  esac
fi

install_standalone
