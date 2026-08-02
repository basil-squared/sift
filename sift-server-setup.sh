#!/usr/bin/env bash
# Prepares a Jellyfin LXC to receive music from Sift over SFTP:
#   - Tailscale, so you don't need a port forward or a static LAN IP
#   - an SSH user with key-only auth
#   - a media group with setgid on the library root, so files land readable by
#     Jellyfin without ever needing chown
#
# Run as root inside the container:
#   bash sift-server-setup.sh --pubkey "ssh-ed25519 AAAA... tabby@desktop"
#
# Generate the key on your desktop FIRST (PowerShell):
#   ssh-keygen -t ed25519 -C "tabby@desktop"
#   Get-Content $env:USERPROFILE\.ssh\id_ed25519.pub

set -euo pipefail

SSH_USER="sift"
LIBRARY_ROOT="/mnt/media/music"
PUBKEY=""
DISABLE_PASSWORDS=0

while [[ $# -gt 0 ]]; do
  case "$1" in
    --user) SSH_USER="$2"; shift 2 ;;
    --library) LIBRARY_ROOT="$2"; shift 2 ;;
    --pubkey) PUBKEY="$2"; shift 2 ;;
    --disable-passwords) DISABLE_PASSWORDS=1; shift ;;
    -h|--help) sed -n '2,14p' "$0"; exit 0 ;;
    *) echo "unknown option: $1" >&2; exit 1 ;;
  esac
done

say() { printf '\n\033[35m==>\033[0m %s\n' "$*"; }
warn() { printf '\033[33m !\033[0m %s\n' "$*"; }
die() { printf '\033[31m x\033[0m %s\n' "$*" >&2; exit 1; }

[[ $EUID -eq 0 ]] || die "run this as root inside the container"
[[ -n "$PUBKEY" ]] || die "need --pubkey \"ssh-ed25519 AAAA...\" — generate it on your desktop first"
[[ "$PUBKEY" =~ ^(ssh-ed25519|ssh-rsa|ecdsa-) ]] || die "that doesn't look like a public key. Did you paste the private one by mistake?"

# ---------------------------------------------------------------- packages
say "Installing packages"
export DEBIAN_FRONTEND=noninteractive
apt-get update -qq
apt-get install -y -qq openssh-server curl ca-certificates >/dev/null

# A fresh openssh-server in a container sometimes lands without host keys,
# which makes sshd fail to start with a much less obvious error than the
# missing-privsep-dir one.
ssh-keygen -A >/dev/null 2>&1 || true

# ---------------------------------------------------------------- tailscale
say "Checking TUN device"
if [[ ! -c /dev/net/tun ]]; then
  warn "/dev/net/tun is missing. Tailscale can't create an interface without it."
  cat <<EOF

Add these two lines to the container's config ON THE PROXMOX HOST, then reboot
the container and rerun this script:

  # /etc/pve/lxc/<CTID>.conf
  lxc.cgroup2.devices.allow: c 10:200 rwm
  lxc.mount.entry: /dev/net dev/net none bind,create=dir

Alternatively, run tailscaled in userspace mode (no TUN needed, slower, and
subnet routing won't work):

  tailscale up --tun=userspace-networking

EOF
  die "stopping here — fix TUN first"
fi
echo "  /dev/net/tun present"

if ! command -v tailscale >/dev/null 2>&1; then
  say "Installing Tailscale"
  curl -fsSL https://tailscale.com/install.sh | sh
else
  echo "  tailscale already installed"
fi

systemctl enable --now tailscaled

if tailscale status >/dev/null 2>&1; then
  echo "  already logged in"
else
  say "Authenticating to your tailnet"
  echo "  A URL will print below — open it on any device and approve."
  # --ssh gives you Tailscale's own SSH as a fallback if you ever lock yourself
  # out of the key-based login below.
  tailscale up --ssh
fi

TS_IP="$(tailscale ip -4 2>/dev/null | head -1 || true)"
TS_NAME="$(tailscale status --json 2>/dev/null | grep -o '"DNSName":"[^"]*"' | head -1 | cut -d'"' -f4 | sed 's/\.$//' || true)"

# ---------------------------------------------------------------- ssh user
say "Setting up user '$SSH_USER'"
if ! id -u "$SSH_USER" >/dev/null 2>&1; then
  # No password is set, so this account can only ever be reached by key.
  adduser --disabled-password --gecos "" "$SSH_USER" >/dev/null
  echo "  created"
else
  echo "  already exists"
fi

install -d -m 700 -o "$SSH_USER" -g "$SSH_USER" "/home/$SSH_USER/.ssh"
AUTH="/home/$SSH_USER/.ssh/authorized_keys"
touch "$AUTH"
if grep -qF "$PUBKEY" "$AUTH"; then
  echo "  key already authorized"
else
  echo "$PUBKEY" >> "$AUTH"
  echo "  key added"
fi
chmod 600 "$AUTH"
chown "$SSH_USER:$SSH_USER" "$AUTH"

# ---------------------------------------------------------------- media group
say "Wiring up group access to $LIBRARY_ROOT"

# Find whatever Jellyfin actually runs as rather than assuming. On most installs
# it's 'jellyfin', but Docker images and some distro packages differ.
MEDIA_GROUP=""
for candidate in jellyfin emby media; do
  if getent group "$candidate" >/dev/null 2>&1; then MEDIA_GROUP="$candidate"; break; fi
done
if [[ -z "$MEDIA_GROUP" ]]; then
  warn "no jellyfin/emby/media group found — creating 'media'"
  warn "you'll need to add Jellyfin's own user to it"
  groupadd media
  MEDIA_GROUP="media"
fi
echo "  using group: $MEDIA_GROUP"

usermod -aG "$MEDIA_GROUP" "$SSH_USER"

mkdir -p "$LIBRARY_ROOT"
chgrp "$MEDIA_GROUP" "$LIBRARY_ROOT"
# setgid is the whole trick: every file created underneath inherits this group,
# so Sift never needs chown and never needs sudo.
chmod 2775 "$LIBRARY_ROOT"
echo "  setgid set — new files will inherit group '$MEDIA_GROUP'"

# ---------------------------------------------------------------- sshd
say "Configuring sshd"
# sshd -t refuses to validate without this, and it's only created when the
# service first starts — which it hasn't, on a fresh install in a container.
mkdir -p /run/sshd
chmod 755 /run/sshd

install -d -m 755 /etc/ssh/sshd_config.d
cat > /etc/ssh/sshd_config.d/10-sift.conf <<EOF
PubkeyAuthentication yes
AuthorizedKeysFile .ssh/authorized_keys
Subsystem sftp internal-sftp
EOF

if [[ $DISABLE_PASSWORDS -eq 1 ]]; then
  echo "PasswordAuthentication no" >> /etc/ssh/sshd_config.d/10-sift.conf
  warn "password auth disabled — make sure your key works before you close this session"
fi

sshd -t || die "sshd config is invalid; not restarting"
systemctl enable --now ssh >/dev/null 2>&1 || systemctl enable --now sshd
systemctl restart ssh 2>/dev/null || systemctl restart sshd

# ---------------------------------------------------------------- summary
say "Done"
cat <<EOF

Put these into Sift's settings:

  user           $SSH_USER
  host           ${TS_NAME:-${TS_IP:-<check: tailscale ip -4>}}
  port           22
  key            your private key (~/.ssh/id_ed25519 on the desktop)
  library root   $LIBRARY_ROOT
  permissions    Group can write   (775 / 664)

Tailscale IP: ${TS_IP:-unknown}
MagicDNS name: ${TS_NAME:-not available — enable MagicDNS in the admin console}

Verify from your desktop before running Sift:

  ssh $SSH_USER@${TS_NAME:-$TS_IP}
  touch $LIBRARY_ROOT/.sift-write-test && rm $LIBRARY_ROOT/.sift-write-test

If that second command fails, the group membership hasn't taken effect in your
session yet — log out and back in, or run 'newgrp $MEDIA_GROUP'.

Sift's "Test connection" button reports free space, whether the root is
writable, and which group it found. Use it before your first real move.

EOF
