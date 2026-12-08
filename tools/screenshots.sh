#!/bin/sh
# Render the README's screenshots headlessly, with made-up states and
# made-up covers (src/demo.rs): no Soloist, no network, no VM.
set -eu
cd "$(dirname "$0")/.."
cargo build --bin tvos-encore
out=docs/screenshots
data=$(mktemp -d)
trap 'rm -rf "$data"' EXIT
rm -f "$out"/*.png
mkdir -p "$out"
shot() {
    target/debug/tvos-encore --headless --data "$data/$1" --script "$2 shot:$out/$1.png"
}
shot home "playing-demo back down"
shot home-shelves "playing-demo back down down down"
shot playing "playing-demo"
shot seek "playing-demo up"
shot queue "playing-demo right right right right ok"
shot album "album-demo"
shot album-tracks "album-demo down down down down"
shot artist "artist-demo"
shot podcast "podcast-demo down down"
shot continue "podcast-demo back down"
shot search "search-demo"
shot search-start "home-demo right down down"
shot library "library-demo down"
shot settings "playing-demo back right right right down"
shot account "account-demo"
shot pair "waiting-demo down"
shot setup ""
shot setup-key "setup-key-demo"
shot setup-pick "setup-pick-demo"
shot downloading "downloading-demo"
