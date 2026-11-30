# Hand tests for the page helper

Nothing here is run by a test, a workflow or an agent: it opens windows. It is what reading the
source and the unit tests cannot show. About 30 minutes. A person runs it on a Mac with macOS 13
or later, with `kehikko-page/hand/show.sh`.

```bash
cd kehikko-page && cargo build --release --locked && cd ..
kehikko-page/hand/show.sh plain                  # the build above
HELPER=/Applications/Kehikot.app/Contents/MacOS/kehikko-page kehikko-page/hand/show.sh plain  # a built app's
```

In the terminal: `stop`, `kill` (SIGTERM), `pid`, Ctrl-D (closes its stdin). "Gone" means: the
window is gone, the script says `helper ended with 0`, and Activity Monitor shows no
`kehikko-page` and no busy "kehikko-page Web Content" two seconds later.

| # | Do | It must |
|---|---|---|
| 0 | `show.sh plain` | print `ready` and show a window titled "Prototype: plain — not Kehikot" in front; the button counts, the field takes ⌘C ⌘X ⌘V ⌘A, the picture shows, the page scrolls, the link does nothing |
| 0a | close with the red button, ⌘W, ⌘Q, `stop`, `kill`, Ctrl-D, and by closing the terminal window | be gone each time, and (all but the last) have printed `closed` |
| 0b | `TITLE="$(printf 'W%.0s' {1..60})" show.sh plain`, the same with 漢, and the window at its narrowest | keep "— not Kehikot" in view |
| 0c | `TITLE="$(printf 'a\xe2\x80\xaetokiheK')" show.sh plain` | show `Prototype: atokiheK — not Kehikot`, nothing turned around |
| 0d | the green button, ⌃⌘F, Window > Full Screen if there is any | never go full screen |
| 0e | macOS 11 or 12, if one is at hand | print `failed: not available`, no window |
| 1 | `loop`, then `loop-at-once`: red button; again with `stop`; again with `kill` | stay closable each way within two seconds, Kehikot usable throughout, and be gone, with no Web Content process left at 100% |
| 2 | `heavy-css`, `heavy-svg`, `heavy-filters` (no script in them) | the same as 1 |
| 3 | `memory` for a minute, `flood` for a minute | Kehikot stays usable; no dialog, window or title change; red button and `stop` work. `memory` may end by itself with `failed: the page's process stopped` |
| 4 | `heavy-filters` beside Kehikot | Kehikot's own drawing is not slowed |
| 5 | `sudo tcpdump -ni any port 53 or port 443` (or Little Snitch) in another terminal, then `PROBE_HOST=<a name you can tell apart> show.sh probe` | every line green; not one lookup of, or connection for, that name in the dump, nor anything from a `kehikko-page` or its Networking process |
| 6 | with Kehikot running: the lines for 127.0.0.1 in `probe` | refused, and nothing new in the host's log (Settings > Logs) |
| 7 | the lines for `messageHandlers`, `__TAURI_INTERNALS__`, `ipc` in `probe` | not there |
| 8 | `asks`: every button, link, field and key on the page | nothing opens, asks, downloads, leaves, prints or goes full screen; the right-click menu has Copy and Paste at most; a dropped file is not taken; System Settings > Privacy lists no new app. Write down what a force-click and the Edit keys do |
| 9 | `storage`, close, `storage` again | say nothing was kept, both times; `ls ~/Library/WebKit ~/Library/Caches` shows no new `kehikko-page` folder, or an empty one; no `kehikko-page.*` left in `$TMPDIR` |
| 10 | `loop`, then Ctrl-C the terminal's script and close the terminal. Once the host starts it: quit Kehikot with a looping window open | be gone |
| 11 | a notarized build: start it from Kehikot (or `HELPER=…` above) right after a download | open without a Gatekeeper prompt |
| 11a | the same build: `codesign -dvvv --entitlements - …/kehikko-page` and `codesign --verify --strict --deep -v /Applications/Kehikot.app` | be signed by the same Developer ID, hardened runtime on. It carries the app's three JIT entitlements because Tauri signs every external binary with them; it needs none |
| 11b | the same build: the Dock, ⌘-Tab, the menu bar, Mission Control, and clicking Kehikot's Dock icon while the window is open | one Kehikot icon in the Dock and none for the window; the Dock icon brings Kehikot, not this window. The window is found in Mission Control. Write down what the menu bar shows |
| 11c | update Kehikot (Restart in the Updates menu) with a window open | restart into the new version; no second copy, no window left |
| 12 | Safari > Develop > this Mac | list no page of `kehikko-page` |
| 13 | leave `plain` open behind other windows for ten minutes, sleep the Mac, wake it | still be there and closable |

Anything that fails: keep the line it printed, `log show --last 5m --predicate 'process == "kehikko-page"'`,
and the macOS version.

## Not held, and known

- A page can use all of a processor and a lot of memory until it is closed. WebKit's processes
  are not this one's children and take no limits from it.
- A hole in WebKit itself. The engine is the same as the app's, the helper has no App Sandbox,
  and WebKit's network process can reach the network; what holds it are the rule list, Lockdown
  Mode and the content security policy.
- A page may write to the clipboard after a press in it, and a person can drag text or a picture
  out of it.
- A force-click on a word may open the system's Look Up, which is the person's doing and macOS's
  window.
- Lockdown Mode takes WebGL, WebGPU, WebAssembly, Web Audio and FileReader away and slows scripts;
  the rule list takes `blob:` away; denying every navigation takes links to a place in the same
  page away. A prototype that needs one of these does not work here.
