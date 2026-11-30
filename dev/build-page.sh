#!/usr/bin/env bash
#
# Build the page helper (kehikko-page/) for a Rust target and put it where Tauri's externalBin
# looks: src-tauri/binaries/kehikko-page-<target>. Used by dev/install.sh and release.yml.
#
#   dev/build-page.sh [target]      (the machine's own by default)
#
# Tauri signs it with everything else in the bundle; nothing is signed here.
set -euo pipefail

here="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)"
target="${1:-$(rustc -vV | sed -n 's/^host: //p')}"
out="$here/src-tauri/binaries/kehikko-page-$target"

# The app's minimumSystemVersion (src-tauri/tauri.conf.json): on a macOS that old the helper
# starts, says "not available" and exits.
export MACOSX_DEPLOYMENT_TARGET="${MACOSX_DEPLOYMENT_TARGET:-11.0}"
cargo build --release --locked --target "$target" --manifest-path "$here/kehikko-page/Cargo.toml"

# No network code, in the binary itself: it imports nothing a connection could be made with.
imports="$(nm -u "$here/kehikko-page/target/$target/release/kehikko-page")"
if printf '%s\n' "$imports" | grep -Eq '^ *_(socket|socketpair|connect|bind|listen|accept|sendto|getaddrinfo|gethostbyname|nw_|CFSocket|CFStream|CFHTTP|dlopen|dlsym|system|posix_spawn|execv)'; then
  echo "kehikko-page imports something that reaches out:" >&2
  printf '%s\n' "$imports" >&2
  exit 1
fi

mkdir -p "$(dirname "$out")"
cp "$here/kehikko-page/target/$target/release/kehikko-page" "$out"
chmod 755 "$out"
echo "kehikko-page: $(wc -c <"$out" | tr -d ' ') bytes for $target"
