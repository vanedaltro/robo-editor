#!/bin/sh
# Builds the browser demo into a folder that any web server can offer.
#
#   crates/app/web/build.sh OUTDIR
#   crates/app/web/build.sh --check    only finds out whether it compiles
#
# Needs Rust with the wasm32-unknown-unknown target, clang with wasm32 support and
# wasm-bindgen in exactly the version of Cargo.lock. wasm-opt (binaryen) makes the
# result smaller and is used if present. TOOLCHAIN=+nightly picks another Rust.
set -eu

[ $# = 1 ] || { echo "usage: $0 OUTDIR | --check" >&2; exit 2; }
check=
if [ "$1" = --check ]; then
    check=1
else
    mkdir -p "$1"
    out=$(cd "$1" && pwd)
fi
here=$(cd "$(dirname "$0")" && pwd)
cd "$here/../../.."
toolchain=${TOOLCHAIN:-}
target=wasm32-unknown-unknown

want=$(sed -n '/^name = "wasm-bindgen"$/{n;s/version = "\(.*\)"/\1/p;}' Cargo.lock)
have=$(wasm-bindgen --version 2>/dev/null | cut -d' ' -f2) || true
[ -n "$check" ] || [ "$have" = "$want" ] || {
    echo "This needs wasm-bindgen $want, found ${have:-none}. Run: cargo install wasm-bindgen-cli --version $want --locked" >&2
    exit 1
}

# The C++ grammar is C code that does not find the few headers it needs by itself,
# and takes two names for granted that these headers do not define.
headers=$(cargo $toolchain metadata --locked --format-version 1 --filter-platform $target |
    tr ',' '\n' | sed -n 's/.*"manifest_path":"\(.*tree-sitter-language-[^"]*\)\/Cargo.toml".*/\1/p' | head -n 1)
[ -d "$headers/wasm/include" ] || { echo "The headers of tree-sitter-language are missing." >&2; exit 1; }
export CFLAGS_wasm32_unknown_unknown="-I$headers/wasm/include -include wchar.h -Dstatic_assert=_Static_assert ${CFLAGS_wasm32_unknown_unknown:-}"

# The archiver of macOS pads the compiled files, which breaks them. The one of LLVM
# comes with Homebrew's llvm, or with: rustup component add llvm-tools
if [ "$(uname)" = Darwin ] && [ -z "${AR_wasm32_unknown_unknown:-}" ]; then
    for ar in "$(command -v llvm-ar || true)" /opt/homebrew/opt/llvm/bin/llvm-ar /usr/local/opt/llvm/bin/llvm-ar \
        "$(rustc $toolchain --print sysroot)"/lib/rustlib/*/bin/llvm-ar; do
        [ -x "$ar" ] && break
    done
    [ -x "$ar" ] || { echo "This needs llvm-ar. Run: rustup component add llvm-tools" >&2; exit 1; }
    export AR_wasm32_unknown_unknown="$ar"
fi

if [ -n "$check" ]; then
    exec cargo $toolchain check --locked --target $target -p solder ${JOBS:+-j "$JOBS"}
fi
cargo $toolchain build --locked --profile web --target $target -p solder ${JOBS:+-j "$JOBS"}
wasm-bindgen --target web --no-typescript --remove-name-section --remove-producers-section --out-dir "$out" "${CARGO_TARGET_DIR:-target}/$target/web/solder.wasm"
wasm="$out/solder_bg.wasm"
if command -v wasm-opt >/dev/null; then
    wasm-opt -Os --all-features "$wasm" -o "$wasm.small"
    mv "$wasm.small" "$wasm"
fi

size=$(($(wc -c < "$wasm")))
sed "s/__SIZE__/$size/" "$here/index.html" > "$out/index.html"
echo "$out: solder_bg.wasm has $size bytes, $(($(gzip -9 -c "$wasm" | wc -c))) compressed."
