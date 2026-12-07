#!/bin/sh
# Render the README's screenshots headlessly, with made-up states
# (src/demo.rs): no Soloist, no network.
set -eu
cd "$(dirname "$0")/.."
cargo build --bin tvos-encore
out=docs/screenshots
data=$(mktemp -d)
trap 'rm -rf "$data"' EXIT
mkdir -p "$out"
shot() {
    target/debug/tvos-encore --headless --data "$data/$1" --script "$2 shot:$out/$1.png"
}
shot setup ""
shot home "playing-demo back"
shot detail "playing-demo back right right right right ok"
shot queue "playing-demo back right ok"
shot link "playing-demo back ok"
shot playing "playing-demo right right"
shot waiting "waiting-demo"
shot settings "waiting-demo ok"
shot downloading "downloading-demo"
