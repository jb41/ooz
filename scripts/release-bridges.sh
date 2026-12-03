#!/bin/sh
# The static ooz-bridge builds a release carries for machines: ooz-bridge-<arch>-unknown-linux-musl and its .sha256,
# for x86_64 and aarch64, written into the folder it runs from. dist runs this as an extra artifact from crates/ooz
# (crates/ooz/Cargo.toml) and uploads the four files;
# `ooz up` of an installed ooz downloads the two of its version (ooz help backends). Cross-built with cargo-zigbuild
# (zig as the linker), so one runner, Linux or macOS, makes both.
set -e
out=$(pwd)
cd "$(dirname "$0")/.."
if ! command -v cargo-zigbuild >/dev/null; then
  # From PyPI, which brings zig along (ziglang); a venv, else the user's site-packages.
  if python3 -m venv /tmp/ooz-zigbuild 2>/dev/null; then
    /tmp/ooz-zigbuild/bin/pip install --quiet cargo-zigbuild
    PATH="/tmp/ooz-zigbuild/bin:$PATH"
  else
    python3 -m pip install --quiet --user cargo-zigbuild
    PATH="$HOME/.local/bin:$PATH"
  fi
fi
for arch in x86_64 aarch64; do
  t=$arch-unknown-linux-musl
  rustup target add "$t" >/dev/null 2>&1 || true
  cargo zigbuild --quiet --release --locked -p ooz-bridge --target "$t"
  cp "target/$t/release/ooz-bridge" "$out/ooz-bridge-$t"
  (cd "$out" && { sha256sum "ooz-bridge-$t" 2>/dev/null || shasum -a 256 "ooz-bridge-$t"; } > "ooz-bridge-$t.sha256")
  echo "ooz-bridge-$t: $(cut -c1-16 "$out/ooz-bridge-$t.sha256")…"
done
