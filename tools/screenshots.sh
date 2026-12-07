#!/bin/sh
# Render the README's screenshots headlessly, with made-up states and a
# fake Soloist (tests/fake_soloist): never Spotify.
set -eu
cd "$(dirname "$0")/.."
cargo test --test render --quiet >/dev/null
out=docs/screenshots
mkdir -p "$out"
for s in setup playing queue ambient ready; do
    cp "target/tmp/encore-render/$s.png" "$out/$s.png"
done
