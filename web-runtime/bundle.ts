// Make a Kehikot web runtime folder (layout: web-runtime/manifest/src/lib.rs), in three steps the workflow runs in
// order, with Apple's notarization between the last two when it signs:
//
//   bun web-runtime/bundle.ts assemble --cef <CEF_PATH> --helper <kehikot-web-helper> --out <folder>
//     CEF's framework (from the distribution cef-dll-sys downloaded under CEF_PATH) and the five helper apps, each a
//     copy of the one helper binary with its own Info.plist.
//   bun web-runtime/bundle.ts sign --dir <folder> [--identity <Developer ID>]
//     Inside out: the framework's libraries, the framework, then each helper app with its own entitlements
//     (web-runtime/entitlements/), hardened runtime and a timestamp. Without an identity, ad hoc (a pull request's
//     build: it runs on the machine that built it and nowhere else).
//   bun web-runtime/bundle.ts archive --dir <folder> --out <tar.gz>
//     After `kehikot-web-seal` wrote runtime.json: the folder as one archive, links kept.
//   bun web-runtime/bundle.ts tauri-config --dir <folder> --out <json>
//     After sealing: the config that puts the runtime inside Kehikot.app (`tauriConfig`).
import { cpSync, existsSync, mkdirSync, readFileSync, readdirSync, rmSync, statSync, writeFileSync } from 'node:fs'
import { basename, dirname, join, resolve } from 'node:path'

export const FRAMEWORK = 'Chromium Embedded Framework.framework'
export const HELPER = 'Kehikot Web Helper'
/** The helper apps by the suffix Chromium appends to the base helper's name, and the entitlements each is signed with. */
export const HELPERS = [
  { suffix: '', id: '', entitlements: 'helper.plist' },
  { suffix: ' (GPU)', id: '.gpu', entitlements: 'helper-gpu.plist' },
  { suffix: ' (Renderer)', id: '.renderer', entitlements: 'helper-renderer.plist' },
  { suffix: ' (Plugin)', id: '.plugin', entitlements: 'helper-plugin.plist' },
  { suffix: ' (Alerts)', id: '.alerts', entitlements: 'helper.plist' },
] as const
/** The app's identifier (src-tauri/tauri.conf.json), so the helpers read as the app's own. */
export const BUNDLE_ID = 'fi.jalez.kehikko-desktop.web-helper'

const HERE = dirname(new URL(import.meta.url).pathname)

/** The CEF version the runtime is: `CEF` in the manifest crate, the one place it is spelled with the engine's pin. */
export function cefVersion(source: string): string {
  const found = /pub const CEF: &str = "([^"]+)";/.exec(source)
  if (!found) throw new Error('web-runtime/manifest/src/lib.rs has no `pub const CEF`')
  return found[1]
}

const xml = (s: string) => s.replace(/&/g, '&amp;').replace(/</g, '&lt;').replace(/>/g, '&gt;')

export function infoPlist(name: string, id: string, version: string): string {
  const entries: [string, string][] = [
    ['CFBundleDevelopmentRegion', '<string>en</string>'],
    ['CFBundleDisplayName', `<string>${xml(name)}</string>`],
    ['CFBundleExecutable', `<string>${xml(name)}</string>`],
    ['CFBundleIdentifier', `<string>${xml(id)}</string>`],
    ['CFBundleInfoDictionaryVersion', '<string>6.0</string>'],
    ['CFBundleName', `<string>${xml(name)}</string>`],
    ['CFBundlePackageType', '<string>APPL</string>'],
    ['CFBundleShortVersionString', `<string>${xml(version)}</string>`],
    ['CFBundleVersion', `<string>${xml(version)}</string>`],
    ['LSEnvironment', '<dict><key>MallocNanoZone</key><string>0</string></dict>'],
    ['LSFileQuarantineEnabled', '<true/>'],
    ['LSMinimumSystemVersion', '<string>11.0</string>'],
    ['LSUIElement', '<string>1</string>'],
    ['NSSupportsAutomaticGraphicsSwitching', '<true/>'],
  ]
  return `<?xml version="1.0" encoding="UTF-8"?>
<!DOCTYPE plist PUBLIC "-//Apple//DTD PLIST 1.0//EN" "http://www.apple.com/DTDs/PropertyList-1.0.dtd">
<plist version="1.0">
<dict>
${entries.map(([k, v]) => `  <key>${k}</key>\n  ${v}`).join('\n')}
</dict>
</plist>
`
}

/** The framework in CEF's distribution, wherever cef-dll-sys put it under CEF_PATH. */
export function findFramework(root: string, depth = 4): string | null {
  if (basename(root) === FRAMEWORK) return root
  if (depth === 0 || !existsSync(root) || !statSync(root).isDirectory()) return null
  for (const name of readdirSync(root).sort()) {
    const found = findFramework(join(root, name), depth - 1)
    if (found) return found
  }
  return null
}

function run(cmd: string[]) {
  const p = Bun.spawnSync(cmd, { stdout: 'inherit', stderr: 'inherit' })
  if (p.exitCode !== 0) throw new Error(`${cmd.join(' ')} exited ${p.exitCode}`)
}

function assemble(cef: string, helper: string, out: string) {
  const framework = findFramework(cef)
  if (!framework) throw new Error(`no ${FRAMEWORK} under ${cef}`)
  const version = cefVersion(readFileSync(join(HERE, 'manifest/src/lib.rs'), 'utf8'))
  rmSync(out, { recursive: true, force: true })
  mkdirSync(out, { recursive: true })
  // ditto keeps the framework's links and modes as they are.
  run(['ditto', framework, join(out, FRAMEWORK)])
  for (const h of HELPERS) {
    const name = `${HELPER}${h.suffix}`
    const contents = join(out, `${name}.app`, 'Contents')
    mkdirSync(join(contents, 'MacOS'), { recursive: true })
    cpSync(helper, join(contents, 'MacOS', name))
    writeFileSync(join(contents, 'Info.plist'), infoPlist(name, `${BUNDLE_ID}${h.id}`, version))
  }
  console.log(`assembled ${out} (CEF ${version}) from ${framework}`)
}

function sign(dir: string, identity: string | undefined) {
  const base = identity ? ['codesign', '--force', '--options', 'runtime', '--timestamp', '--sign', identity] : ['codesign', '--force', '--sign', '-']
  const libraries = join(dir, FRAMEWORK, 'Libraries')
  if (existsSync(libraries)) {
    for (const name of readdirSync(libraries).sort()) if (name.endsWith('.dylib')) run([...base, join(libraries, name)])
  }
  run([...base, join(dir, FRAMEWORK)])
  for (const h of HELPERS) {
    run([...base, '--entitlements', join(HERE, 'entitlements', h.entitlements), join(dir, `${HELPER}${h.suffix}.app`)])
  }
  run(['codesign', '--verify', '--strict', '--deep', '--verbose=1', ...HELPERS.map((h) => join(dir, `${HELPER}${h.suffix}.app`))])
  console.log(`signed ${dir} ${identity ? 'with the Developer ID' : 'ad hoc'}`)
}

function archive(dir: string, out: string) {
  if (!existsSync(join(dir, 'runtime.json'))) throw new Error(`${dir} is not sealed: run kehikot-web-seal first`)
  mkdirSync(dirname(resolve(out)), { recursive: true })
  run(['tar', '-czf', resolve(out), '-C', dirname(resolve(dir)), basename(dir)])
  console.log(`${out}: ${statSync(out).size} bytes`)
}

/**
 * The Tauri config (merged with `--config`) that puts a sealed runtime folder in the app: the framework and the
 * helper apps in `Contents/Frameworks`, runtime.json as `Contents/Resources/web-runtime.json`. Tauri copies these
 * as they are and does not sign them again: each keeps the signature `sign` gave it, and the app's own signature
 * seals them in.
 */
export function tauriConfig(dir: string): { bundle: { macOS: { files: Record<string, string> } } } {
  const root = resolve(dir)
  const files: Record<string, string> = {}
  for (const name of readdirSync(root).sort()) {
    if (name === 'runtime.json') files['Resources/web-runtime.json'] = join(root, name)
    else files[`Frameworks/${name}`] = join(root, name)
  }
  if (!files['Resources/web-runtime.json']) throw new Error(`${dir} is not sealed: run kehikot-web-seal first`)
  return { bundle: { macOS: { files } } }
}

function flag(args: string[], name: string): string | undefined {
  const i = args.indexOf(name)
  return i >= 0 ? args[i + 1] : undefined
}

if (import.meta.main) {
  const [step, ...args] = process.argv.slice(2)
  const need = (name: string) => {
    const v = flag(args, name)
    if (!v) {
      console.error(`bundle.ts ${step}: ${name} is required`)
      process.exit(2)
    }
    return v
  }
  if (step === 'assemble') assemble(need('--cef'), need('--helper'), need('--out'))
  else if (step === 'sign') sign(need('--dir'), flag(args, '--identity') || undefined)
  else if (step === 'archive') archive(need('--dir'), need('--out'))
  else if (step === 'tauri-config') writeFileSync(need('--out'), `${JSON.stringify(tauriConfig(need('--dir')), null, 2)}\n`)
  else {
    console.error('usage: bundle.ts assemble|sign|archive|tauri-config …')
    process.exit(2)
  }
}
