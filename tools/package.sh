#!/bin/sh
# Build the release package TV OS installs (its App Store unpacks it into
# /data/apps/<id>): a tar.gz holding, at its root,
#
#   app.toml             the manifest (exec = "bin/tvos-encore")
#   bin/tvos-encore      the program, for x86-64 glibc
#   lib/libpulse.so.0    our libpulse (pulse/): Soloist's sound to Encore
#   share/cacert.pem     CA certificates for Soloist (the box has none)
#   encore-tile.png      the banner, Home's tile
#   encore-icon.png      the icon
#   LICENSE
#
# Never Soloist itself: Spotify forbids passing it on, Encore downloads it
# from Spotify. Next to it: its SHA-256, and tvos-package.toml, what the App
# Store reads in the latest release (TV OS's docs/apps/package.md).
# Usage: tools/package.sh [target-triple]
set -eu
cd "$(dirname "$0")/.."
target=${1:-x86_64-unknown-linux-gnu}
version=$(tools/version.sh)
name="tvos-encore-$version-$(echo "$target" | sed 's/-unknown//')"

cargo build --release --locked --target "$target" --workspace
bin="target/$target/release/tvos-encore"
lib="target/$target/release/libpulse.so"

# The box has glibc and libgcc_s, nothing more (no fontconfig, no OpenSSL):
# refuse a program or library that needs another shared library.
for f in "$bin" "$lib"; do
    extra=$(objdump -p "$f" | awk '/NEEDED/ { print $2 }' | grep -Ev '^(libc|libm|libgcc_s|ld-linux-x86-64)\.so' || true)
    if [ -n "$extra" ]; then
        echo "$f needs libraries TV OS doesn't ship: $extra" >&2
        exit 1
    fi
done
# Soloist dlopens libpulse.so.0 and needs every symbol it imports.
objdump -p "$lib" | grep -q 'SONAME *libpulse.so.0' || { echo "$lib isn't libpulse.so.0" >&2; exit 1; }
exported=$(nm -D --defined-only "$lib" | awk '$2 == "T" { print $3 }')
for s in $(sed -n 's/^    "\(pa_[a-z_]*\)",$/\1/p' pulse/src/lib.rs); do
    echo "$exported" | grep -qx "$s" || { echo "$lib doesn't export $s" >&2; exit 1; }
done

# Mozilla's CA certificates, as curl publishes them, checked.
certs=$(mktemp -d)
trap 'rm -rf "$certs" "${stage:-}"' EXIT
curl -fsSL -o "$certs/cacert.pem" https://curl.se/ca/cacert.pem
curl -fsSL -o "$certs/cacert.pem.sha256" https://curl.se/ca/cacert.pem.sha256
(cd "$certs" && sha256sum -c cacert.pem.sha256 >/dev/null)
grep -q "BEGIN CERTIFICATE" "$certs/cacert.pem"

stage=$(mktemp -d)
install -D -m 0644 app.toml "$stage/app.toml"
install -D -m 0755 "$bin" "$stage/bin/tvos-encore"
install -D -m 0644 "$lib" "$stage/lib/libpulse.so.0"
install -D -m 0644 "$certs/cacert.pem" "$stage/share/cacert.pem"
install -D -m 0644 encore-tile.png "$stage/encore-tile.png"
install -D -m 0644 encore-icon.png "$stage/encore-icon.png"
install -D -m 0644 LICENSE "$stage/LICENSE"

mkdir -p dist
# Reproducible: fixed order, owner and times.
tar --sort=name --owner=0 --group=0 --numeric-owner --mtime=@0 \
    -C "$stage" -cf - app.toml bin encore-icon.png encore-tile.png lib LICENSE share | gzip -n -9 > "dist/$name.tar.gz"
(cd dist && sha256sum "$name.tar.gz" > "$name.tar.gz.sha256")

arch=${target%%-*}
id=$(sed -n 's/^id = "\(.*\)"$/\1/p' app.toml)
cat > dist/tvos-package.toml <<PACKAGE
# The package of this release, for TV OS's App Store (docs/apps/package.md).
format = 1
id = "$id"
version = "$version"

[[packages]]
arch = "$arch"
file = "$name.tar.gz"
size = $(stat -c %s "dist/$name.tar.gz")
sha256 = "$(cut -d' ' -f1 "dist/$name.tar.gz.sha256")"
PACKAGE
echo "dist/$name.tar.gz"
cat dist/tvos-package.toml
