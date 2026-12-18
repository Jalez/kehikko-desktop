#!/bin/bash
# PR-only. Run from the desktop checkout with a packaged, ad hoc CI shell.
set -euo pipefail
app="${KEHIKOT_APP:?Missing packaged desktop}"
work="$(mktemp -d)"
fixture="$PWD/web-runtime/combined"
export GIT_CONFIG_COUNT=2
export GIT_CONFIG_KEY_0=url.https://github.com/.insteadOf GIT_CONFIG_VALUE_0=ssh://git@github.com/
export GIT_CONFIG_KEY_1=url.https://github.com/.insteadOf GIT_CONFIG_VALUE_1=git@github.com:
checkout() {
  git init -q "$1"
  git -C "$1" fetch --quiet --depth=1 "https://github.com/Jalez/$2.git" "$3"
  git -C "$1" checkout --quiet --detach FETCH_HEAD
}
checkout "$work/browser" kehikko-browser b71d7c1f39ad5487d82c27ec7c1b04edeb608935
checkout "$work/host" kehikko 0b1d32b7525a5a81de3eadb967052bec45bdd43e
(
  cd "$work/browser"
  bun install --frozen-lockfile
  bun run build
  # The test driver runs in the viewer's own origin. Keep the application
  # bundle unchanged and install the driver before the page connects.
  cp "$fixture/viewer.js" dist/assets/driver.js
  sed -i '' 's|<head>|<head><script src="./assets/driver.js"></script>|' dist/index.html
)
(
  cd "$work/host"
  bun install --frozen-lockfile
  bun run build
  test -f dist/assets/nativeLayer-*.js
  cp "$fixture/h1-harness.ts" .
  # Same Vite config, separate entry for the controlled iframe test.
  cat >build-harness.mjs <<'JS'
import { build } from 'vite'
await build({ build: {outDir:'harness',rollupOptions:{
  input:'h1-harness.ts',preserveEntrySignatures:'strict',
  output:{entryFileNames:'h1.js',chunkFileNames:'[name]-[hash].js'}
}}})
JS
  node build-harness.mjs
)
bun "$fixture/run.ts" "$app" "$work/browser" "$work/host"
