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
# All at once; each one is checked at the end.
shots=""
shot() {
    shots="$shots $1"
    "${CARGO_TARGET_DIR:-target}"/debug/tvos-encore --headless --data "$data/$1" --script "$2 shot:$out/$1.png" &
}
shot records "home-demo right"
shot dj "home-demo up left down"
shot artists "home-demo up right right down"
shot playing "playing-demo"
shot dj-song "dj-song-demo left left"
shot guest "guest-demo"
shot seek "playing-demo up"
shot resting "resting-demo"
shot queue "playing-demo right right right right ok"
shot album "album-demo"
shot album-tracks "album-demo down down down down"
shot artist "artist-demo"
shot podcast "podcast-demo down down"
shot continue "podcast-demo back up right right right down"
shot search "search-demo"
shot search-start "home-demo up right right right right down down"
shot library "library-demo down"
shot settings "playing-demo back up right right right right right down"
shot account "account-demo"
shot pair "waiting-demo"
shot setup ""
shot setup-key "setup-key-demo"
shot setup-pick "setup-pick-demo"
shot downloading "downloading-demo"
wait
for s in $shots; do
    [ -s "$out/$s.png" ] || { echo "no $s.png" >&2; exit 1; }
done
