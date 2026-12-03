#!/bin/bash
# Build Vahikosha on a bigger Linux machine (x86_64 Ubuntu 24.04 for the free E2.1.Micro VM) and
# pack it for `install.sh --prebuilt`:
#
#   deploy/oracle/make-bundle.sh            -> vahikosha-bundle-<commit>.tar.gz
#
# On the server:  tar xzf vahikosha-bundle-*.tar.gz -C ~ &&
#   sudo ~/Vahikosha/deploy/oracle/install.sh --prebuilt ~/vahikosha-bundle --domain ... --email ...
set -euo pipefail
REPO="$(cd "$(dirname "$0")/../.." && pwd)"
cd "$REPO"
commit="$(git rev-parse --short HEAD)"
cargo build --release -p vk-server --bin vahikosha-server
(cd web-app && npm ci --no-audit --no-fund && npm run build)
out="$(mktemp -d)"
mkdir -p "$out/vahikosha-bundle/web"
install -m 0755 target/release/vahikosha-server "$out/vahikosha-bundle/"
cp -a web-app/dist/. "$out/vahikosha-bundle/web/"
echo "$commit" > "$out/vahikosha-bundle/COMMIT"
tar czf "vahikosha-bundle-$commit.tar.gz" -C "$out" vahikosha-bundle
rm -rf "$out"
echo "vahikosha-bundle-$commit.tar.gz"
