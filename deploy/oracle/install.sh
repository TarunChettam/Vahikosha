#!/bin/bash
# Install or update Vahikosha on an Oracle Cloud Ubuntu 24.04 VM (Ampere A1 or AMD).
#
#   git clone https://github.com/TarunChettam/Vahikosha.git && cd Vahikosha
#   sudo deploy/oracle/install.sh --domain app.vahikosha.in --root-domain vahikosha.in --email you@example.com
#
# On a small machine (the free 1 GB VM.Standard.E2.1.Micro) building here is too slow, so build
# elsewhere with deploy/oracle/make-bundle.sh and pass the unpacked folder with --prebuilt DIR
# (it holds vahikosha-server and web/). Then no compilers are installed here.
#
# Run it again after `git pull` to update: it rebuilds, keeps all data and the key, and restarts.
# Nothing here deletes business data.
set -euo pipefail

DOMAIN="" ROOT_DOMAIN="" EMAIL="" PREBUILT=""
while [ $# -gt 0 ]; do
  case "$1" in
    --domain) DOMAIN="$2"; shift 2 ;;
    --root-domain) ROOT_DOMAIN="$2"; shift 2 ;;
    --email) EMAIL="$2"; shift 2 ;;
    --prebuilt) PREBUILT="$(cd "$2" && pwd)"; shift 2 ;;
    *) echo "unknown option $1" >&2; exit 2 ;;
  esac
done
[ "$(id -u)" -eq 0 ] || { echo "run with sudo" >&2; exit 1; }
[ -n "$DOMAIN" ] && [ -n "$EMAIL" ] || { echo "usage: install.sh --domain app.vahikosha.in [--root-domain vahikosha.in] --email you@example.com" >&2; exit 2; }
ROOT_DOMAIN="${ROOT_DOMAIN:-$DOMAIN}"

REPO="$(cd "$(dirname "$0")/../.." && pwd)"
KIT="$REPO/deploy/oracle"
BUILD_USER="${SUDO_USER:-ubuntu}"
step() { printf '\n== %s\n' "$*"; }

if [ -n "$PREBUILT" ]; then
  [ -x "$PREBUILT/vahikosha-server" ] && [ -f "$PREBUILT/web/index.html" ] ||
    { echo "--prebuilt folder must hold vahikosha-server and web/index.html" >&2; exit 2; }
fi

# Small machines (1 GB) need swap so updates and the server never run out of memory.
mem_mb="$(awk '/MemTotal/ {print int($2/1024)}' /proc/meminfo)"
if [ "$mem_mb" -lt 3000 ] && ! swapon --show=NAME --noheadings | grep -q .; then
  step "Swap (this machine has ${mem_mb} MB of memory)"
  if [ ! -f /swapfile ]; then
    fallocate -l 2G /swapfile && chmod 600 /swapfile && mkswap /swapfile >/dev/null
  fi
  swapon /swapfile
  grep -q '^/swapfile ' /etc/fstab || echo '/swapfile none swap sw 0 0' >> /etc/fstab
fi

step "System packages"
export DEBIAN_FRONTEND=noninteractive
apt-get update -q
[ -n "$PREBUILT" ] || apt-get install -y -q build-essential pkg-config perl
apt-get install -y -q git curl ca-certificates gnupg \
  debian-keyring debian-archive-keyring apt-transport-https rclone netfilter-persistent iptables-persistent

# Caddy (HTTPS in front), from the Caddy project's own signed repository.
if ! command -v caddy >/dev/null; then
  curl -1sLf https://dl.cloudsmith.io/public/caddy/stable/gpg.key | gpg --dearmor -o /usr/share/keyrings/caddy-stable-archive-keyring.gpg
  curl -1sLf https://dl.cloudsmith.io/public/caddy/stable/debian.deb.txt > /etc/apt/sources.list.d/caddy-stable.list
  apt-get update -q && apt-get install -y -q caddy
fi

if [ -z "$PREBUILT" ]; then
# Node.js 22 (to build the web app), from NodeSource's signed repository.
if ! command -v node >/dev/null || [ "$(node -p 'process.versions.node.split(".")[0]')" -lt 20 ]; then
  curl -fsSL https://deb.nodesource.com/gpgkey/nodesource-repo.gpg.key | gpg --dearmor -o /usr/share/keyrings/nodesource.gpg
  echo "deb [signed-by=/usr/share/keyrings/nodesource.gpg] https://deb.nodesource.com/node_22.x nodistro main" > /etc/apt/sources.list.d/nodesource.list
  apt-get update -q && apt-get install -y -q nodejs
fi

# Rust, for the building user only.
if ! sudo -u "$BUILD_USER" -H bash -lc 'command -v cargo' >/dev/null 2>&1; then
  sudo -u "$BUILD_USER" -H bash -c 'curl --proto "=https" --tlsv1.2 -sSf https://sh.rustup.rs | sh -s -- -y --profile minimal'
fi

step "Build"
sudo -u "$BUILD_USER" -H bash -lc "cd '$REPO' && cargo build --release -p vk-server --bin vahikosha-server"
sudo -u "$BUILD_USER" -H bash -lc "cd '$REPO/web-app' && npm ci --no-audit --no-fund && npm run build"
fi

step "Install the program"
id vahikosha >/dev/null 2>&1 || useradd --system --home-dir /var/lib/vahikosha --shell /usr/sbin/nologin vahikosha
install -d -m 0755 /opt/vahikosha /opt/vahikosha/web
BIN="${PREBUILT:+$PREBUILT/vahikosha-server}"; BIN="${BIN:-$REPO/target/release/vahikosha-server}"
WEB="${PREBUILT:+$PREBUILT/web}"; WEB="${WEB:-$REPO/web-app/dist}"
install -m 0755 "$BIN" /opt/vahikosha/vahikosha-server.new
mv -f /opt/vahikosha/vahikosha-server.new /opt/vahikosha/vahikosha-server
# Keep connector downloads that the operator placed in web/downloads.
replace_web() {
  local tmp; tmp="$(mktemp -d /opt/vahikosha/web.new.XXXX)"
  cp -a "$WEB/." "$tmp/"
  [ -d /opt/vahikosha/web/downloads ] && cp -a /opt/vahikosha/web/downloads "$tmp/"
  chmod -R a+rX "$tmp"
  rm -rf /opt/vahikosha/web.old && mv /opt/vahikosha/web /opt/vahikosha/web.old && mv "$tmp" /opt/vahikosha/web
}
replace_web
install -m 0755 "$KIT/offsite.sh" /opt/vahikosha/offsite.sh

step "Database key"
install -d -m 0700 /etc/credstore.encrypted
if [ ! -f /etc/credstore.encrypted/vk-db-key ]; then
  # A new random key, written to RAM only, then sealed with this machine's systemd key.
  # Backups do not depend on it: they open with the Owner's recovery code.
  plain="$(mktemp -p /dev/shm vk-key.XXXXXX)"; rm -f "$plain"
  /opt/vahikosha/vahikosha-server make-key --out "$plain" >/dev/null
  systemd-creds encrypt --name=vk-db-key "$plain" /etc/credstore.encrypted/vk-db-key
  shred -u "$plain"
  chmod 0600 /etc/credstore.encrypted/vk-db-key
  echo "New database key sealed in /etc/credstore.encrypted/vk-db-key"
else
  echo "Keeping the existing database key"
fi

step "Services"
install -m 0644 "$KIT/vahikosha.service" /etc/systemd/system/vahikosha.service
install -m 0644 "$KIT/vahikosha-offsite.service" /etc/systemd/system/vahikosha-offsite.service
install -m 0644 "$KIT/vahikosha-offsite.timer" /etc/systemd/system/vahikosha-offsite.timer
install -d -m 0750 -g vahikosha /etc/vahikosha
if [ ! -f /etc/vahikosha/offsite.env ]; then
  install -m 0640 -g vahikosha /dev/null /etc/vahikosha/offsite.env
  cat > /etc/vahikosha/offsite.env <<'ENV'
# Off-site backup copies (Oracle Object Storage, S3-compatible). Use your home region's code
# (for example ap-mumbai-1, ap-hyderabad-1 or ap-osaka-1). Fill these in, then run:
#   sudo systemctl enable --now vahikosha-offsite.timer
VK_S3_BUCKET=
VK_S3_ENDPOINT=https://<namespace>.compat.objectstorage.ap-mumbai-1.oraclecloud.com
VK_S3_REGION=ap-mumbai-1
VK_S3_ACCESS_KEY=
VK_S3_SECRET_KEY=
ENV
fi

install -m 0644 "$KIT/Caddyfile" /etc/caddy/Caddyfile
install -d /etc/systemd/system/caddy.service.d /var/log/caddy
chown caddy:caddy /var/log/caddy
cat > /etc/systemd/system/caddy.service.d/vahikosha.conf <<CONF
[Service]
Environment=VK_DOMAIN=$DOMAIN
Environment=VK_ROOT_DOMAIN=$ROOT_DOMAIN
Environment=VK_ADMIN_EMAIL=$EMAIL
CONF
if [ "$ROOT_DOMAIN" = "$DOMAIN" ]; then
  # No separate bare domain: drop the redirect block.
  sed -i '/^# Bare domain/,$d' /etc/caddy/Caddyfile
fi

step "Firewall (Oracle Ubuntu images reject everything except SSH by default)"
# Insert before Oracle's final REJECT rule; on other clouds (empty INPUT chain) insert at the top.
pos=$(( $(iptables -S INPUT | grep -c '^-A') >= 4 ? 5 : 1 ))
for port in 80 443; do
  iptables -C INPUT -p tcp --dport "$port" -m state --state NEW -j ACCEPT 2>/dev/null ||
    iptables -I INPUT "$pos" -p tcp --dport "$port" -m state --state NEW -j ACCEPT
done
netfilter-persistent save >/dev/null
# Ubuntu's own firewall, if switched on (DigitalOcean and others): allow the web ports too.
if command -v ufw >/dev/null && ufw status | grep -q "Status: active"; then
  ufw allow 80/tcp >/dev/null && ufw allow 443/tcp >/dev/null
fi

systemctl daemon-reload
systemctl enable --now vahikosha.service
systemctl restart vahikosha.service
systemctl enable caddy.service
systemctl restart caddy.service

step "Done"
sleep 3
systemctl --no-pager --lines=0 status vahikosha.service | head -3
code="$(journalctl -u vahikosha.service --no-pager -o cat | grep -o 'first-run setup code: [A-Z0-9-]*' | tail -1 | awk '{print $4}')"
if [ -n "$code" ]; then
  echo
  echo "Open https://$DOMAIN and choose \"Set up Vahikosha\". Setup code: $code"
  echo "(It works once. A new one: sudo -u vahikosha /opt/vahikosha/vahikosha-server setup-code --data-dir /var/lib/vahikosha)"
fi
echo "Off-site backups: fill in /etc/vahikosha/offsite.env, then: sudo systemctl enable --now vahikosha-offsite.timer"
