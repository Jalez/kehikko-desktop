#!/usr/bin/env bash
#
# Make the update feed's signing key, once, on your own Mac.
#
#   bash dev/make-update-key.sh [--replace]
#
# The update feed (Jalez/kehikko, server/modules/updateFeed.ts) is signed with
# minisign by Jalez/kehikko's .github/workflows/update-feed.yml, using the
# repository secret UPDATE_FEED_MINISIGN_KEY, and every host checks it against
# the public key baked into it (UPDATE_FEED_PUBLIC_KEY). This makes that pair:
#
#   - the key pair is made by minisign in a private temporary folder (mode 700),
#     removed on any exit, error or interrupt included;
#   - the secret half goes straight into the repository secret, on stdin: it is
#     never printed, never on a command line and never left on disk;
#   - the public half is printed, with where it goes.
#
# The secret key has no password (`minisign -G -W`): the workflow signs with it
# unattended, and a password would have to be another secret of the same
# repository, readable by exactly whoever can read the key, so it would protect
# nothing. The key exists only in GitHub's encrypted secret store.
#
# An existing secret is never replaced unless --replace is given: hosts already
# released trust the old public key, and refuse a feed signed with a new one
# until they update to a release that bakes the new one in.
set -euo pipefail

repo="Jalez/kehikko"
name="UPDATE_FEED_MINISIGN_KEY"
replace=0

usage() { echo "usage: bash dev/make-update-key.sh [--replace]" >&2; exit 2; }
for arg in "$@"; do
  case "$arg" in
    --replace) replace=1 ;;
    -h | --help) usage ;;
    *) echo "unknown argument: $arg" >&2; usage ;;
  esac
done

fail() { echo "$*" >&2; exit 1; }

command -v gh >/dev/null 2>&1 || fail "gh (the GitHub CLI) is not installed: brew install gh, then gh auth login."
gh auth status >/dev/null 2>&1 || fail "gh is not logged in: run gh auth login, then this again."
command -v minisign >/dev/null 2>&1 || fail "minisign is not installed: brew install minisign (elsewhere: https://jedisct1.github.io/minisign/), then this again."

names="$(gh secret list -R "$repo" --json name --jq '.[].name')" ||
  fail "Could not list $repo's secrets: setting one needs admin access to $repo."
if printf '%s\n' "$names" | grep -qx "$name"; then
  [ "$replace" = 1 ] || fail "$repo already has $name. Nothing was changed.
Replacing it makes every released Kehikot refuse the feed until it updates to one with the new public key.
To replace it anyway: bash dev/make-update-key.sh --replace"
  echo "Replacing $name on $repo."
fi

umask 077
dir="$(mktemp -d "${TMPDIR:-/tmp}/kehikot-feed-key.XXXXXX")"
chmod 700 "$dir"
trap 'rm -rf "$dir"' EXIT
trap 'exit 130' INT TERM HUP

# -W: no password (see above). Its own output names the files and the public
# key; it is not shown, the public key is printed below.
minisign -G -W -p "$dir/feed.pub" -s "$dir/feed.key" </dev/null >/dev/null 2>&1 ||
  fail "minisign could not make a key pair. Nothing was changed."

public="$(sed -n 2p "$dir/feed.pub")"
case "$public" in
  RW*) ;;
  *) fail "minisign's public key file does not read as one. Nothing was changed." ;;
esac

gh secret set "$name" -R "$repo" <"$dir/feed.key" >/dev/null ||
  fail "gh could not set $name on $repo. Nothing was changed; the key pair is gone."

rm -rf "$dir"

cat <<EOF
$name is set on $repo. The secret key is nowhere else; this computer kept no copy.

The public key:

$public

Paste it as UPDATE_FEED_PUBLIC_KEY in $repo's server/modules/updateFeed.ts, in place of the placeholder, in a pull request (or give this line to an agent to open it).
EOF
