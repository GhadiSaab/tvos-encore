#!/bin/sh
# Check that the Soloist Spotify serves today finds everything it needs in
# the payload tools/payload.sh made: the loader, every library it is linked
# with, and a glibc new enough. Sandboxed, there is nothing else on the box.
# Reads the files only: works for another machine's architecture too.
#
# Usage: tools/check-soloist.sh [arch]    (default: this machine's)
set -eu
case "${1:-}" in -h|--help) sed -n '2,/^set/s/^# \{0,1\}//p' "$0" | sed '$d'; exit 0 ;; esac
cd "$(dirname "$0")/.."
arch=${1:-$(uname -m)}
case "$arch" in
    x86_64) name=x86_64 ;;
    aarch64|arm64) arch=aarch64; name=arm64 ;;
    *) echo "no Soloist for $arch: x86_64 or aarch64" >&2; exit 1 ;;
esac
stage=dist/payload-$arch
[ -d "$stage" ] || { echo "no $stage: run tools/payload.sh first" >&2; exit 1; }

tmp=$(mktemp -d)
trap 'rm -rf "$tmp"' EXIT
curl -fsS --retry 3 -o "$tmp/soloist.tar.gz" "https://soloist-builds.spotifycdn.com/soloist_release_$name.tar.gz"
tar -xzf "$tmp/soloist.tar.gz" -C "$tmp" soloist

fail=0
loader=$(readelf -lW "$tmp/soloist" | sed -n 's/.*program interpreter: \(.*\)]/\1/p')
[ -e "$stage$loader" ] || { echo "Soloist's loader $loader isn't in $stage" >&2; fail=1; }
libs=$(readelf -dW "$tmp/soloist" | sed -n 's/.*(NEEDED).*\[\(.*\)\]/\1/p')
[ -n "$libs" ] || { echo "Soloist names no library: is it still an ELF program?" >&2; exit 1; }
for lib in $libs; do
    [ "$lib" = "$(basename "$loader")" ] && continue
    [ -e "$stage/app/lib/$lib" ] || { echo "Soloist needs $lib, which isn't in $stage/app/lib" >&2; fail=1; }
done
need=$(readelf -VW "$tmp/soloist" | grep -o 'GLIBC_[0-9.]*' | sed 's/GLIBC_//' | sort -Vu | tail -n1)
have=$(strings "$stage/app/lib/libc.so.6" | sed -n 's/^GLIBC_\([0-9.]*\)$/\1/p' | sort -V | tail -n1)
if [ "$(printf '%s\n%s\n' "$need" "$have" | sort -V | tail -n1)" != "$have" ]; then
    echo "Soloist needs glibc $need, the payload's is $have" >&2; fail=1
fi
[ "$fail" = 0 ] || exit 1
echo "Soloist ($arch) finds its libraries: $(echo $libs); glibc $need or later, the payload's is $have"
