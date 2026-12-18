# The web runtime

Chromium for native views: a page drawn by the app itself in part of a module's container, where a module asks for one
(protocol `view:native`). It is CEF (the Chromium Embedded Framework, through the `cef` crate) as a folder of its own:

```text
Kehikot Web Runtime/
  runtime.json                              CEF version, architecture, the SHA-256 of every file and link
  Chromium Embedded Framework.framework/
  Kehikot Web Helper.app/                   Chromium's child processes: one binary, five apps
  Kehikot Web Helper (GPU).app/
  Kehikot Web Helper (Renderer).app/
  Kehikot Web Helper (Plugin).app/
  Kehikot Web Helper (Alerts).app/
```

Release builds enable `native-web` and put the five helpers and framework in
`Kehikot.app/Contents/Frameworks`. The app signature covers their bytes. Before
loading CEF, the shell checks their names, architecture and version against
`Contents/Resources/web-runtime.json` once off the UI thread.

## Host commands

Only the main window on the current host port gets `allow-native`. A surface
starts hidden at about:blank. The host owns its lifetime and layout.

| Invoke | Result |
|---|---|
| `native_open {}` | `{surface, devtools}` or a rejected promise when unavailable |
| `native_place {surface, rect: [x,y,width,height], hidden}` | Position in window points from the top left. Hide when covered or folded. |
| `native_snapshot {surface}` | A `kehikot-native:` URL. Decode the BMP before hiding and moving the live layer. |
| `native_close {surface}` | Remove the layer, invalidate the socket and close the browser. |

Treat the loopback DevTools URL as a secret. Each path authenticates a single
surface. The module sends mouse, wheel, key and IME events over CDP. WebKit
receives the original events through the transparent region. Finder drops use
the native pasteboard. Drags out support copying links and selected text.

## What is here

| | |
|---|---|
| `manifest/` | runtime.json and `check`, the one test of a folder: `Ready` only for exactly the CEF this build was made for (`CEF`), this machine's architecture, every file the one it was sealed with and nothing more; `Refused` with a sentence naming what is wrong; `Absent`. The shell uses `check_in_app`; `kehikot-web-seal` writes runtime.json. Unit tests: `cargo test`. |
| `engine/` | The helper every child process runs, and `kehikot-web-probe`, which checks a folder and, when it is ready, loads it the way the app will (tao's NSApplication patched, CEF's pump scheduled by CEF), shows one page off-screen, and says what that cost. Its own lockfile: the shell pins the same version. |
| `bundle.ts` | `assemble` (the framework from CEF's distribution, five helper apps with their Info.plist), `sign` (inside out, each helper with its own entitlements from `entitlements/`, hardened runtime), `archive`. |
| `budgets.json` | What starting and keeping the runtime may cost on the probe. Sizes are in `../size-budget.json`. Both only tighten. |
| `bench.ts` | The probe three times, medians, and Chrome showing the same page beside it. |
| `behaviour/` | The scenarios, Gherkin, run by `runtime.test.ts` against a built runtime. |

## Entitlements

Chromium's own split: the renderer and the GPU process compile code at run time (`allow-jit`), the base helper too
(the proxy resolver runs V8), and only the plugin helper loads code Chromium did not build
(`allow-unsigned-executable-memory`, `disable-library-validation`). A scenario holds each to it.

## CI

`web-runtime.yml`, on a pull request that touches this folder and on `main`, for aarch64 and x86_64: build, assemble,
sign (ad hoc on a pull request; the Developer ID, notarized and stapled on pushes to `main`), seal, archive, then the
size budget, the scenarios, and on Apple silicon the bench and its budgets. A budget raised in a pull request fails
it (`dev/release/budgets.ts tighten`). Nothing of this runs on a person's Mac: it starts Chromium and Chrome and
measures every process.

## The monthly update

`cef-update.yml`, on the 3rd of each month: when the `cef` crate (which follows Chrome's stable releases) is newer
than the pin, it moves the pin (both Cargo manifests and `CEF` in `manifest/`), opens a pull request, and runs
`web-runtime.yml` on it, which comments the outcome. Merging it is the update.

## Native view measurements

The Apple silicon job builds the shell with `native-bench`. Only this build
timestamps incoming CDP input and samples a marker pixel at texture delivery.
The fixture in `bench/native` measures seven isolated clicks, keys and wheels
each, then scrolls for three seconds. A repeated pixel is excluded from the
moving frame rate. CPU is the shell process tree's change in CPU time divided
by wall time. It excludes WebKit services parented by launchd.

The fixture captures the shell window with a menu on top, a moving snapshot
and a folded view. It checks the edges of the moving card and compares stripe
contrast with a Chrome capture. The bounds in `bench/native/budgets.json`
come from the D2 plan. Release builds omit the measurement code.
