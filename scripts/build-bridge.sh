#!/bin/sh
# Static Linux builds of ooz-bridge for machines, into target/bridge/<arch>/ooz-bridge. oozd uploads the one matching
# the machine's CPU at `create`. Builds in Docker (Alpine = musl), so nothing is needed on the Mac but Docker.
#   scripts/build-bridge.sh            # both
#   ARCHS=aarch64 scripts/build-bridge.sh
set -e
cd "$(dirname "$0")/.."
for arch in ${ARCHS:-aarch64 x86_64}; do
  case $arch in
    aarch64) plat=linux/arm64 ;;
    x86_64) plat=linux/amd64 ;;
    *) echo "unknown arch $arch" >&2; exit 2 ;;
  esac
  echo "== ooz-bridge for $arch"
  docker run --rm --platform "$plat" \
    -v "$PWD":/src -v "ooz-cargo-$arch":/usr/local/cargo/registry -v "ooz-target-$arch":/target \
    -e CARGO_TARGET_DIR=/target -w /src rust:1.99-alpine \
    sh -c "apk add -q musl-dev gcc >/dev/null && cargo build -q --release --locked -p ooz-bridge && mkdir -p target/bridge/$arch && cp /target/release/ooz-bridge target/bridge/$arch/ooz-bridge"
  ls -l "target/bridge/$arch/ooz-bridge"
done
