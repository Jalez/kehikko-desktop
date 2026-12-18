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

Nothing in the app uses it yet: the shell draws native views from the next change on. How a person's Mac gets the
folder — inside the app, or fetched on the first native view — is not decided, and nothing here publishes it.

## What is here

| | |
|---|---|
| `manifest/` | runtime.json and `check`, the one test of a folder: `Ready` only for exactly the CEF this build was made for (`CEF`), this machine's architecture, every file the one it was sealed with and nothing more; `Refused` with a sentence naming what is wrong; `Absent`. The shell will use it; `kehikot-web-seal` writes runtime.json. Unit tests: `cargo test`. |
| `engine/` | The helper every child process runs, and `kehikot-web-probe`, which checks a folder and, when it is ready, loads it the way the app will (tao's NSApplication patched, CEF's pump scheduled by CEF), shows one page off-screen, and says what that cost. Its own lockfile: CEF is not in the shell's build. |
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
sign (ad hoc on a pull request; the Developer ID, notarized and stapled on `main` and by hand), seal, archive, then the
size budget, the scenarios, and on Apple silicon the bench and its budgets. A budget raised in a pull request fails
it (`dev/release/budgets.ts tighten`). Nothing of this runs on a person's Mac: it starts Chromium and Chrome and
measures every process.

## The monthly update

`cef-update.yml`, on the 3rd of each month: when the `cef` crate (which follows Chrome's stable releases) is newer
than the pin, it moves the pin (`engine/Cargo.toml` and `CEF` in `manifest/`), opens a pull request, and runs
`web-runtime.yml` on it, which comments the outcome. Merging it is the update. While no Mac receives the runtime, its
release note is `Kind: none`; once one does, it is a fix a person reads ("**Web pages engine updated.**").
