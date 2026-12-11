#!/usr/bin/env bash
# The protocol's release rules, as this repository uses them: the note format and its check, and the version rule
# (`bumpFor`) — Jalez/kehikko-protocol's src/release-notes.ts and bin/check-release-notes.ts at the tag in REF,
# copied here byte for byte so the gates and the release scripts run them with no install and no fetch. They are
# changed in the protocol, never here.
#
#   dev/release/protocol/sync.sh           copy them from the tag in REF
#   dev/release/protocol/sync.sh --check   fail when the copies differ from the tag (release-scripts.yml)
set -euo pipefail
here="$(cd "$(dirname "$0")" && pwd)"
ref="$(tr -d '[:space:]' < "$here/REF")"
base="https://raw.githubusercontent.com/Jalez/kehikko-protocol/$ref"
status=0
for file in src/release-notes.ts bin/check-release-notes.ts; do
  fetched="$(mktemp)"
  curl -fsSL "$base/$file" -o "$fetched" || { echo "::error::Could not read $file at $ref."; exit 1; }
  if [ "${1:-}" = --check ]; then
    if ! cmp -s "$fetched" "$here/$file"; then
      echo "::error file=dev/release/protocol/$file::Differs from Jalez/kehikko-protocol $ref. Run dev/release/protocol/sync.sh; change the rule in the protocol, not here."
      status=1
    fi
  else
    cp "$fetched" "$here/$file"
  fi
done
exit $status
