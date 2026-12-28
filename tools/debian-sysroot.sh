#!/bin/sh
# SPDX-License-Identifier: MPL-2.0

# Builds a Linux sysroot for cross-compiling from Debian's packages: glibc,
# the kernel headers and libgcc, which is what C and Rust's -gnu targets
# link against. Interim, until the package manager provides sysroots.
#
#   tools/debian-sysroot.sh <debian arch> <directory> [suite]
#   tools/debian-sysroot.sh arm64 target/sysroots/aarch64-linux-gnu
#
# Debian architectures: amd64, arm64, armhf, i386, ppc64el, riscv64, s390x.
# Each package is checked against the SHA-256 in the archive's index
# (fetched over HTTPS; the index's own signature isn't checked).
# DEBIAN_MIRROR overrides the mirror.
set -eu

if [ $# -lt 2 ]; then
    sed -n '2,13p' "$0" | sed 's/^# \{0,1\}//'
    exit 2
fi
arch=$1
dest=$2
suite=${3:-trixie}
mirror=${DEBIAN_MIRROR:-https://deb.debian.org/debian}
gcc=14
packages="libc6 libc6-dev linux-libc-dev libgcc-s1 libgcc-$gcc-dev"

work=$(mktemp -d)
trap 'rm -rf "$work"' EXIT
mkdir -p "$dest"

echo "index: $suite/$arch"
curl -fsSL "$mirror/dists/$suite/main/binary-$arch/Packages.gz" | gunzip > "$work/Packages"

field() { # field <package> <name>
    awk -v p="$1" -v f="$2:" '
        $1 == "Package:" { current = $2 }
        $1 == f && current == p { print $2; exit }
    ' "$work/Packages"
}

for p in $packages; do
    file=$(field "$p" Filename)
    sum=$(field "$p" SHA256)
    if [ -z "$file" ] || [ -z "$sum" ]; then
        echo "$p: not in $suite/$arch" >&2
        exit 1
    fi
    echo "$p: $(field "$p" Version)"
    curl -fsSL "$mirror/$file" -o "$work/$p.deb"
    actual=$(shasum -a 256 "$work/$p.deb" | cut -d' ' -f1)
    if [ "$actual" != "$sum" ]; then
        echo "$p: SHA-256 mismatch ($actual, index says $sum)" >&2
        exit 1
    fi
    mkdir "$work/$p"
    tar -xf "$work/$p.deb" -C "$work/$p"
    tar -xf "$work/$p"/data.tar.* -C "$dest"
done

# Merged /usr, as on the target: linker scripts name /lib/<triple>/...
for d in lib lib32 lib64 libx32; do
    if [ -d "$dest/usr/$d" ] && [ ! -e "$dest/$d" ]; then
        ln -s "usr/$d" "$dest/$d"
    fi
done

# Absolute symlinks point into the host: make them relative to the sysroot.
find "$dest" -type l | while IFS= read -r link; do
    target=$(readlink "$link")
    case $target in
    /*)
        rel=$(python3 -I -c 'import os, sys; print(os.path.relpath(sys.argv[1] + sys.argv[2], os.path.dirname(sys.argv[3])))' \
            "$dest" "$target" "$link")
        ln -sfn "$rel" "$link"
        ;;
    esac
done

echo "sysroot: $dest"
