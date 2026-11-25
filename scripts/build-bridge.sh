#!/bin/sh
# Static Linux builds of ooz-bridge for machines, into target/bridge/<arch>/ooz-bridge. oozd uploads the one matching
# the machine's CPU at `create`. Builds in Docker (Alpine = musl), so nothing is needed on the Mac but Docker.
#   scripts/build-bridge.sh            # both
#   ARCHS=aarch64 scripts/build-bridge.sh
set -e
cd "$(dirname "$0")/.."
# The container has no git: the version line (ooz-bridge --version) gets the commit and the times from here.
OOZ_GIT_COMMIT=$(git rev-parse --short=9 HEAD)
OOZ_GIT_TIME=$(git log -1 --format=%cd --date=format-local:'%Y-%m-%d %H:%M %z')
OOZ_GIT_DIRTY=$(git status --porcelain --untracked-files=no | grep -q . && echo +dirty || true)
OOZ_BUILD_TIME=$(date '+%Y-%m-%d %H:%M %z')
for arch in ${ARCHS:-aarch64 x86_64}; do
  case $arch in
    aarch64) plat=linux/arm64 ;;
    x86_64) plat=linux/amd64 ;;
    *) echo "unknown arch $arch" >&2; exit 2 ;;
  esac
  echo "== ooz-bridge for $arch"
  docker run --rm --platform "$plat" \
    -v "$PWD":/src -v "ooz-cargo-$arch":/usr/local/cargo/registry -v "ooz-target-$arch":/target \
    -e CARGO_TARGET_DIR=/target -e OOZ_GIT_COMMIT="$OOZ_GIT_COMMIT" -e OOZ_GIT_TIME="$OOZ_GIT_TIME" \
    -e OOZ_GIT_DIRTY="$OOZ_GIT_DIRTY" -e OOZ_BUILD_TIME="$OOZ_BUILD_TIME" -w /src rust:1.99-alpine \
    sh -c "apk add -q musl-dev gcc >/dev/null && cargo build -q --release --locked -p ooz-bridge && mkdir -p target/bridge/$arch && cp /target/release/ooz-bridge target/bridge/$arch/ooz-bridge"
  ls -l "target/bridge/$arch/ooz-bridge"
done
