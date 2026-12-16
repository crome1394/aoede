#!/usr/bin/env bash
# Builds Aoede on this machine and installs it on a server over SSH.
#
#   deploy/push.sh <ssh-host>        e.g. deploy/push.sh root@192.0.2.10
#
# <ssh-host> is anything `ssh` accepts, including a Host alias from
# ~/.ssh/config. The server needs no Rust toolchain: only the finished
# binary and the deploy/ folder are copied.
set -euo pipefail
cd "$(dirname "$0")/.."

HOST="${1:-}"
if [[ -z "$HOST" ]]; then echo "Usage: deploy/push.sh <ssh-host>" >&2; exit 2; fi

if command -v musl-gcc >/dev/null && rustup target list --installed 2>/dev/null | grep -q x86_64-unknown-linux-musl; then
  # A static binary: runs on any x86-64 Linux, whatever its C library.
  cargo build --release --target x86_64-unknown-linux-musl
  BIN=target/x86_64-unknown-linux-musl/release/aoede
else
  # A normal build uses the server's C library, which must not be older
  # than the newest feature the binary asks for. Check before copying.
  cargo build --release
  BIN=target/release/aoede
  NEED="$(objdump -T "$BIN" | grep -o 'GLIBC_[0-9.]*' | sed 's/GLIBC_//' | sort -uV | tail -n 1)"
  HAVE="$(ssh "$HOST" "ldd --version | head -n 1 | grep -o '[0-9.]*\$'")"
  if [[ "$(printf '%s\n%s\n' "$NEED" "$HAVE" | sort -V | tail -n 1)" != "$HAVE" ]]; then
    echo "The server has glibc $HAVE but this build needs $NEED." >&2
    echo "Install musl (package 'musl' or 'musl-tools') for a static build, or build on the server." >&2
    exit 1
  fi
  echo "glibc: build needs $NEED, server has $HAVE: compatible."
fi

ssh "$HOST" 'command -v curl >/dev/null || (apt-get update -qq && apt-get install -y -qq curl >/dev/null); rm -rf /root/aoede-install && mkdir -p /root/aoede-install'
scp -q "$BIN" "$HOST:/root/aoede-install/aoede"
scp -qr deploy "$HOST:/root/aoede-install/"
ssh "$HOST" 'cd /root/aoede-install && ./deploy/install.sh ./aoede'
