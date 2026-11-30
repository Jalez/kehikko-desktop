#!/usr/bin/env bash
#
# Show one page of hand/pages in the page helper's window, as Kehikot's host would.
#
# FOR A PERSON, at a terminal. It opens a window: it refuses to run without a terminal, so no
# agent, test or workflow starts it by accident. See HAND-TESTS.md.
#
#   kehikko-page/hand/show.sh plain
#   kehikko-page/hand/show.sh path/to/a.html
#   HELPER=/Applications/Kehikot.app/Contents/MacOS/kehikko-page kehikko-page/hand/show.sh probe
#   TITLE='…'        the title to send          (the page's file name by default)
#   PROBE_HOST=…     the name probe.html asks for (probe.example.com by default)
#
# Type "stop" and Enter to send stop, "pid" for its pid, "kill" to send SIGTERM, Ctrl-D to close
# its stdin. Closing the terminal kills this script, and the helper must go with it.
set -euo pipefail

here="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)"
if [ ! -t 0 ] || [ ! -t 1 ]; then
  echo "This opens a window; a person runs it, in a terminal." >&2
  exit 1
fi
[ $# -eq 1 ] || { echo "usage: $0 <page>   ($(cd "$here/hand/pages" && ls | sed 's/\.html$//' | tr '\n' ' '))" >&2; exit 1; }

page="$1"
[ -f "$page" ] || page="$here/hand/pages/$1.html"
[ -f "$page" ] || { echo "no page $1" >&2; exit 1; }
helper="${HELPER:-$here/target/release/kehikko-page}"
[ -x "$helper" ] || { echo "no helper at $helper: build it with  cargo build --release --locked  in $here" >&2; exit 1; }
title="${TITLE-$(basename "$page" .html)}"

work="$(mktemp -d)"
trap 'rm -rf "$work"' EXIT
many=""
if grep -q __MANY__ "$page"; then
  many="$(for _ in $(seq 1 4000); do printf '<p><b><i>x</i><i>y</i></b></p>'; done)"
fi
HOST="${PROBE_HOST:-probe.example.com}" MANY="$many" \
  perl -0pe 's/__HOST__/$ENV{HOST}/g; s/__MANY__/$ENV{MANY}/g' "$page" > "$work/page.html"
printf '%s' "$title" > "$work/title"
bytes() { wc -c < "$1" | tr -d ' '; }

mkfifo "$work/stdin"
trap '' PIPE
"$helper" < "$work/stdin" &
pid=$!
# Says when the helper is gone. Started before fd 3 exists, so it does not hold its stdin open.
( while kill -0 "$pid" 2>/dev/null; do sleep 1; done; echo "the helper is gone: press Enter" ) &
watcher=$!; disown "$watcher"
exec 3> "$work/stdin"
{ printf 'kehikko-page 1 %s %s\n' "$(bytes "$work/title")" "$(bytes "$work/page.html")"
  cat "$work/title" "$work/page.html"; } >&3 || true

echo "helper $pid: stop, kill, pid, or Ctrl-D"
while IFS= read -r word; do
  kill -0 "$pid" 2>/dev/null || break
  case "$word" in
    stop) printf 'stop\n' >&3 || true ;;
    kill) kill -TERM "$pid" || true ;;
    pid) echo "$pid" ;;
    *) echo "stop, kill, pid, or Ctrl-D" ;;
  esac
done
exec 3>&-
code=0
wait "$pid" || code=$?
kill "$watcher" 2>/dev/null || true
echo "helper ended with $code"
