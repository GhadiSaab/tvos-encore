#!/bin/sh
# Build Encore's payload, the sandboxed app's / (Matte's
# docs/apps/oci-publishing.md), for this machine's architecture (x86_64 or
# aarch64) into dist/payload-<arch>/ and dist/payload-<arch>.tar.zst, with
# dist/manifest-<arch>.json:
#
#   app/bin/tvos-encore          Encore, dynamically linked for Mesa
#   app/lib/libpulse.so.0        the sound bridge, for Soloist only
#   app/lib/libc.so.6 ...        shared runtime: glibc's (libc, libm, and
#                                libpthread, libdl, librt: empty since glibc
#                                2.34, but the ARM build is linked with them),
#                                libatomic, libgcc_s (Soloist needs glibc 2.38+)
#   lib64/ld-linux-x86-64.so.2   shared loader on x86_64
#   lib/ld-linux-aarch64.so.1    shared loader on aarch64
#
# appd adds /etc/resolv.conf (the box's DNS) and refuses a payload with
# one. Soloist itself is not in it: Encore downloads it from Spotify on the
# TV and runs it from memory (every folder it may write is noexec).
# tools/check-soloist.sh checks that today's finds its libraries here.
#
# Usage: tools/payload.sh [libs]
#   [libs]  folders, ':'-separated, with the loader and the libraries above;
#           the first that has a file wins.
#           Default: the Bootlin runtime used by Matte. A Matte image's
#           output/<board>/target/lib:.../target/lib64 works too.
#
# ENCORE_ARCH=aarch64 builds for aarch64 on another machine (cross: cargo
# needs the target's linker, and [libs] must be that architecture's).
set -eu
case "${1:-}" in -h|--help) sed -n '2,/^set/s/^# \{0,1\}//p' "$0" | sed '$d'; exit 0 ;; esac
cd "$(dirname "$0")/.."
arch=${ENCORE_ARCH:-$(uname -m)}
case "$arch" in
    x86_64) loader=ld-linux-x86-64.so.2; loader_dir=lib64; elf="x86-64" ;;
    aarch64|arm64) arch=aarch64; loader=ld-linux-aarch64.so.1; loader_dir=lib; elf="ARM aarch64" ;;
    *) echo "no payload for $arch: x86_64 or aarch64" >&2; exit 1 ;;
esac
target=$arch-unknown-linux-gnu
libs=${1:-}
if [ -z "$libs" ]; then
    # Match the loader and libc to Matte's mounted Mesa. These are the
    # archives and checksums from Buildroot's toolchain-external-bootlin.
    case "$arch" in
        aarch64) cpu=aarch64; sha=0213efac9b5577f20d58de9431960a191347ffc2257b27ffe7250522bf1f7867 ;;
        x86_64) cpu=x86-64; sha=cde893afab04ac7dcd15c46aac214ff550441b982536124c88a71146a0eeedd3 ;;
    esac
    name=$cpu--glibc--stable-2026.08-1
    mkdir -p target/runtime
    archive=target/runtime/$name.tar.xz
    if [ ! -f "$archive" ]; then
        curl -fsSL --retry 3 "https://toolchains.bootlin.com/downloads/releases/toolchains/$cpu/tarballs/$name.tar.xz" -o "$archive.part"
        mv "$archive.part" "$archive"
    fi
    echo "$sha  $archive" | sha256sum -c -
    path=$name/$arch-buildroot-linux-gnu/sysroot/lib
    tar -xf "$archive" -C target/runtime "$path"
    libs=target/runtime/$path
fi

# The shell supplies Mesa in LD_LIBRARY_PATH. Keep the payload's runtime
# available with or without the GPU mount, including on software-only TVs.
cargo build --release --locked --target "$target" -p pulse-bridge
cargo rustc --release --locked --target "$target" --bin tvos-encore -- -C link-arg=-Wl,-rpath,/app/lib
encore=target/$target/release/tvos-encore
bridge=target/$target/release/libpulse.so
objdump -p "$bridge" | grep -q 'SONAME *libpulse.so.0' || { echo "the bridge's soname isn't libpulse.so.0" >&2; exit 1; }

find_lib() {
    for d in $(echo "$libs" | tr ':' ' '); do
        [ -e "$d/$1" ] && { echo "$d/$1"; return; }
    done
    echo "no $1 in $libs" >&2; exit 1
}

stage=dist/payload-$arch
rm -rf "$stage" && mkdir -p "$stage"
# The container's /: the app runs as its own user, who must enter it.
chmod 0755 "$stage"
install -D -m 0755 "$encore" "$stage/app/bin/tvos-encore"
install -D -m 0755 "$bridge" "$stage/app/lib/libpulse.so.0"
for lib in libc.so.6 libm.so.6 libpthread.so.0 libdl.so.2 librt.so.1 libatomic.so.1 libgcc_s.so.1; do
    install -D -m 0755 "$(readlink -f "$(find_lib $lib)")" "$stage/app/lib/$lib"
done
install -D -m 0755 "$(readlink -f "$(find_lib $loader)")" "$stage/$loader_dir/$loader"

readelf -dW "$encore" | grep -Eq '\((RUNPATH|RPATH)\).*\[([^]]*:)?/app/lib(:|\])' || {
    echo "Encore needs /app/lib in its runtime search path" >&2; exit 1
}
for lib in $(objdump -p "$encore" | awk '$1 == "NEEDED" { print $2 }'); do
    [ "$lib" = "$loader" ] || [ -f "$stage/app/lib/$lib" ] || { echo "missing $lib for Encore" >&2; exit 1; }
done

# Every file is for this architecture (a host library in [libs] would
# only fail on the box).
for f in "$stage/app/bin/tvos-encore" "$stage/app/lib/"* "$stage/$loader_dir/$loader"; do
    file -L "$f" | grep -q "ELF 64-bit LSB.*$elf" ||
        { echo "$f isn't an $arch ELF" >&2; exit 1; }
done

# The bridge must load with the payload's glibc.
have=$(strings "$stage/app/lib/libc.so.6" | sed -n 's/^GLIBC_\([0-9.]*\)$/\1/p' | sort -V | tail -n1)
need=$(objdump -T "$bridge" | sed -n 's/.*GLIBC_\([0-9.]*\).*/\1/p' | sort -V | tail -n1)
if [ "$(printf '%s\n%s\n' "$need" "$have" | sort -V | tail -n1)" != "$have" ]; then
    echo "the bridge needs glibc $need, the payload's is $have" >&2; exit 1
fi

# Reproducible: fixed order, owner and times.
tar --sort=name --owner=0 --group=0 --numeric-owner --mtime=@0 -C "$stage" -cf - . | zstd -q -19 -f -o "dist/payload-$arch.tar.zst"
# The manifest says this architecture.
sed 's/"arch": "x86_64"/"arch": "'"$arch"'"/' manifest.json > "dist/manifest-$arch.json"
grep -q "\"arch\": \"$arch\"" "dist/manifest-$arch.json" || { echo "manifest.json has no \"arch\": \"x86_64\" to set" >&2; exit 1; }
echo "dist/payload-$arch.tar.zst dist/manifest-$arch.json"
