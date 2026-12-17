#!/usr/bin/env bash
# Run public-text.ts on the pull request of this run, for .github/actions/public-text.
#
# Every module's CI runs this, so what it cannot do is said as a warning and passes: no event, no pull request, a commit
# that cannot be fetched, a crash. A path it finds is a warning too. With FAIL=true both fail, each with its own message:
# a check that read nothing must not look like one that found nothing. What went wrong is not said, since an error may
# quote the text.
#
# The text is anybody's. It is read from the event file and never put into a command. The commits are fetched into a
# folder of their own, outside the checkout, and the program runs there: nothing of the pull request is run or read as
# a setting (a bunfig.toml), and the checkout stays as it was. Only commits, trees and the changed files are fetched.
#
#   TOKEN   reads the repository (`contents: read` is enough; a private repository and a fork's head need no more)
#   FAIL    true: a path that is found fails the step, and so does a text that could not be read
set -uo pipefail

not_checked() {
  local said="The text of this pull request could not be read, so it was not checked for paths of somebody's computer."
  if [ "${FAIL:-false}" = true ]; then
    echo "::error::$said"
    exit 1
  fi
  echo "::warning::$said"
  exit 0
}

here="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)" || not_checked
work="$(mktemp -d "${RUNNER_TEMP:-/tmp}/public-text.XXXXXX" 2>/dev/null)" || not_checked
trap 'rm -rf "$work"' EXIT
cd "$work" || not_checked

commit() {
  local sha
  sha="$(jq -r ".pull_request.$1.sha // empty" "${GITHUB_EVENT_PATH:-/dev/null}" 2>/dev/null)" || return 1
  [[ "$sha" =~ ^[0-9a-f]{40,64}$ ]] && printf '%s' "$sha"
}
base="$(commit base)" || not_checked
head="$(commit head)" || not_checked

server="${GITHUB_SERVER_URL:-https://github.com}"
export GIT_TERMINAL_PROMPT=0
if [ -n "${TOKEN:-}" ]; then
  # In the environment, not in an argument or a file; the diff below fetches the changed files with it too.
  basic="$(printf 'x-access-token:%s' "$TOKEN" | base64 | tr -d '\n')"
  echo "::add-mask::$basic"
  export GIT_CONFIG_COUNT=1 GIT_CONFIG_KEY_0="http.$server/.extraheader" GIT_CONFIG_VALUE_0="AUTHORIZATION: basic $basic"
  unset TOKEN
fi
{
  git init -q --bare . &&
    git remote add origin "$server/${GITHUB_REPOSITORY:-}.git" &&
    git fetch -q --no-tags --filter=blob:none origin "$base" "$head"
} >/dev/null 2>&1 || not_checked

said="$(bun "$here/public-text.ts" 2>/dev/null)"
code=$?
if [ "$code" = 0 ]; then
  printf '%s\n' "$said"
elif ! grep -q '^::error::A path that names ' <<<"$said"; then
  not_checked
elif [ "${FAIL:-false}" = true ]; then
  printf '%s\n' "$said"
  exit 1
else
  printf '%s\n' "${said//::error::/::warning::}"
fi
exit 0
