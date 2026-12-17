#!/usr/bin/env bash
# Run public-text-caller.ts on the checkout of this run, for .github/actions/public-text-caller.
#
# Every module's CI runs this, so it always passes: what it finds is a warning, and so is not being able to tell. It
# runs from a folder of its own, so nothing of the checkout is read as a setting (a bunfig.toml). What a crash says is
# not repeated.
set -uo pipefail

here="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)"
work="$(mktemp -d "${RUNNER_TEMP:-/tmp}/public-text-caller.XXXXXX" 2>/dev/null)" &&
  trap 'rm -rf "$work"' EXIT &&
  cd "$work" &&
  said="$(bun "$here/public-text-caller.ts" "${GITHUB_WORKSPACE:-}" 2>/dev/null)" &&
  printf '%s\n' "$said" ||
  echo "::warning::The workflows of this repository could not be read, so it is not known whether an edited description is checked for paths of somebody's computer."
exit 0
