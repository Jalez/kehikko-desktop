#!/usr/bin/env bash
# The release-notes gate: a notes file says what changed, in words a person
# cares about, or no release is cut. Prints the notes body (HTML comments and a
# leading "What's new" heading dropped) on stdout; exits 1 with a GitHub error
# annotation (on stdout, the only output then) when the file is missing, has no bullets, or still holds
# placeholder or generic text, or when a change does not open with a headline of a few words under its
# kind. Rules: CLAUDE.md, "Release notes".
#
# The headline rule is the protocol's (`kehikot-check-release-notes`, Jalez/kehikko-protocol's
# docs/release-notes.md), copied into dev/release/protocol/ at its tag, so it runs with bun alone before any
# install. NOTES_CHECK=warn says what it refuses without failing (the app's own notes, gathered from pull
# requests already checked one by one); NOTES_CHECK=off skips it; NOTES_ALL=1 counts no changes (the app's
# notes). Its warnings (a long headline, a feature filed as a fix) go to stderr either way. No bun: a warning.
#
#   dev/release/notes-gate.sh notes/0.1.89.md [0.1.89]
set -euo pipefail
file="$1"
version="${2:-$(basename "$file" .md)}"
if [ ! -f "$file" ]; then
  echo "::error file=$file::No release notes. Write $file: 1-5 bullets on what a person notices in $version (see CLAUDE.md, 'Release notes')."
  exit 1
fi
body="$(perl -0pe 's/<!--.*?-->//gs; s/\A\s*#+\s*What.s new\s*\n//i; s/\A\s*[`*_]*kind[`*_]*[ \t]*:[^\n]*\n?//i' "$file")"
if ! printf '%s\n' "$body" | grep -Eq '^[[:space:]]*[-*] .*[[:alpha:]]{3}'; then
  echo "::error file=$file::$file has no bullet points. Write 1-5 bullets on what a person notices in $version."
  exit 1
fi
if printf '%s\n' "$body" | grep -Eiq '\b(TODO|TBD|FIXME|lorem ipsum|placeholder|write (this|here))\b|bug fixes and (performance )?improvements'; then
  echo "::error file=$file::$file still has placeholder or generic text. Say what actually changed for a person."
  exit 1
fi
if [ "${NOTES_CHECK:-on}" != off ]; then
  # NOTES_CHECKER_DIR: another directory with bin/check-release-notes.ts in it (tests).
  checker="${NOTES_CHECKER_DIR:-$(cd "$(dirname "$0")" && pwd)/protocol}"
  if command -v bun >/dev/null 2>&1; then
    all=()
    [ -n "${NOTES_ALL:-}" ] && all=(--all)
    said="$(bun "$checker/bin/check-release-notes.ts" ${all[@]+"${all[@]}"} "$file")" && passed=1 || passed=
    printf '%s\n' "$said" | grep '^::warning' >&2 || true
    if [ -z "$passed" ]; then
      if [ "${NOTES_CHECK:-on}" = warn ]; then
        printf '%s\n' "$said" | grep '^::error' | sed 's/^::error/::warning/' >&2
      else
        # On stderr: every caller drops or captures stdout, and the runner reads annotations from both.
        printf '%s\n' "$said" | grep '^::error' >&2
        exit 1
      fi
    fi
  else
    echo "::warning file=$file::No bun: the release-note check did not run; headlines were not checked." >&2
  fi
fi
printf '%s\n' "$body"
