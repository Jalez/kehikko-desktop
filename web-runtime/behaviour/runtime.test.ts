// The web runtime's scenarios (*.feature beside this file), run against a built runtime by web-runtime.yml:
//
//   WEB_RUNTIME=<folder> WEB_PROBE=<kehikot-web-probe> [WEB_LAUNCH=1] [WEB_SIGNED=1] bun test web-runtime/behaviour
//
// Each scenario is one test, named as it is written. `@launch` scenarios start Chromium (only where the probe can:
// the machine's own architecture), `@signed` ones read the Developer ID signature (only a signed build), `@app` ones
// need Kehikot.app built with the runtime and the probe in its Contents/MacOS (WEB_APP). Without
// WEB_RUNTIME every scenario is skipped: there is nothing to try them on.
import { nativeScenario } from './native'
import { expect, test } from 'bun:test'
import { appendFileSync, cpSync, existsSync, mkdtempSync, readdirSync, readFileSync, rmSync, writeFileSync } from 'node:fs'
import { tmpdir } from 'node:os'
import { dirname, join } from 'node:path'

import { HELPER, HELPERS } from '../bundle'
import { leftAfter } from '../leftovers'

const RUNTIME = process.env.WEB_RUNTIME
const PROBE = process.env.WEB_PROBE
const APP = process.env.WEB_APP
const can = { launch: process.env.WEB_LAUNCH === '1', signed: process.env.WEB_SIGNED === '1', app: !!APP }

type World = { dir?: string; app?: string; result?: Record<string, unknown>; scratch: string[] }
type Step = { pattern: RegExp; run: (world: World, ...args: string[]) => void }

const probe = (world: World, ...flags: string[]) => {
  const p = Bun.spawnSync([PROBE!, '--runtime', world.dir!, '--rest', '3', ...flags], { stderr: 'pipe' })
  const text = p.stdout.toString()
  const start = text.indexOf('{')
  if (start < 0) throw new Error(`the probe said nothing readable (exit ${p.exitCode}): ${p.stderr.toString().slice(-2000)}`)
  world.result = JSON.parse(text.slice(start, text.lastIndexOf('}') + 1))
}

const copy = (world: World) => {
  const into = mkdtempSync(join(tmpdir(), 'web-runtime-'))
  world.scratch.push(into)
  const dir = join(into, 'Kehikot Web Runtime')
  // A clone on APFS: the copy costs no disk until a byte of it changes.
  const p = Bun.spawnSync(['cp', '-cR', RUNTIME!, dir])
  if (p.exitCode !== 0) cpSync(RUNTIME!, dir, { recursive: true, verbatimSymlinks: true })
  world.dir = dir
}

const manifest = (world: World, change: (m: Record<string, unknown>) => void) => {
  const file = join(world.dir!, 'runtime.json')
  const m = JSON.parse(readFileSync(file, 'utf8'))
  change(m)
  writeFileSync(file, JSON.stringify(m))
}

const entitlements = (world: World, helper: string): string => {
  const p = Bun.spawnSync(['codesign', '-d', '--entitlements', '-', '--xml', join(world.dir!, `${helper}.app`)], { stderr: 'pipe' })
  return p.stdout.toString()
}

const helperApps = (world: World) => HELPERS.map((h) => join(world.dir!, `${HELPER}${h.suffix}.app`))

const STEPS: Step[] = [
  {pattern: /^the packaged shell and a loopback host$/, run: w => { w.app = APP }},
  {pattern: /^the host opens a surface and types through its private DevTools socket$/, run: async w => { w.result = await nativeScenario(w.app!) }},
  {pattern: /^the page receives Japanese text and a snapshot decodes in WebKit$/, run: w => {
    expect(w.result!.text).toBe('日本')
    expect(Number(w.result!.width)).toBeGreaterThanOrEqual(320)
  }},
  {pattern: /^the host can hide, move and close the surface$/, run: w => { expect(w.result!.closed).toBe(true) }},
  { pattern: /^the runtime built for this Mac$/, run: (w) => void (w.dir = RUNTIME) },
  { pattern: /^no runtime$/, run: (w) => void (w.dir = join(tmpdir(), `no-web-runtime-${process.pid}`)) },
  { pattern: /^a copy of the runtime$/, run: copy },
  {
    pattern: /^one byte of "(.+)" in it is changed$/,
    run: (w, path) => {
      const file = join(w.dir!, path)
      const bytes = readFileSync(file)
      bytes[bytes.length - 1] ^= 0xff
      // A fresh file, not a write through the clone's shared blocks.
      rmSync(file)
      writeFileSync(file, bytes)
    },
  },
  { pattern: /^a file "(.+)" is added to it$/, run: (w, path) => writeFileSync(join(w.dir!, path), 'not the runtime\'s') },
  { pattern: /^"(.+)" is removed from it$/, run: (w, path) => rmSync(join(w.dir!, path)) },
  {
    pattern: /^its runtime.json says it is built for "the other architecture"$/,
    run: (w) => manifest(w, (m) => void (m.arch = m.arch === 'aarch64' ? 'x86_64' : 'aarch64')),
  },
  { pattern: /^its runtime.json says it is CEF "(.+)"$/, run: (w, v) => manifest(w, (m) => void (m.cef = v)) },
  { pattern: /^Kehikot.app built with the runtime$/, run: (w) => void (w.app = APP) },
  {
    pattern: /^a copy of Kehikot.app built with the runtime$/,
    run: (w) => {
      const into = mkdtempSync(join(tmpdir(), 'kehikot-app-'))
      w.scratch.push(into)
      w.app = join(into, 'Kehikot.app')
      if (Bun.spawnSync(['cp', '-cR', APP!, w.app]).exitCode !== 0) cpSync(APP!, w.app, { recursive: true, verbatimSymlinks: true })
      w.dir = w.app
    },
  },
  {
    pattern: /^the probe starts it from inside the app$/,
    run: (w) => {
      const p = Bun.spawnSync([join(w.app!, 'Contents/MacOS/kehikot-web-probe'), '--app', w.app!, '--rest', '3'], { stderr: 'pipe' })
      const text = p.stdout.toString()
      const start = text.indexOf('{')
      if (start < 0) throw new Error(`the probe said nothing readable (exit ${p.exitCode}): ${p.stderr.toString().slice(-2000)}`)
      w.result = JSON.parse(text.slice(start, text.lastIndexOf('}') + 1))
    },
  },
  { pattern: /^the probe starts it$/, run: (w) => probe(w) },
  { pattern: /^the probe checks it$/, run: (w) => probe(w, '--check') },
  { pattern: /^it is "(.+)"$/, run: (w, status) => expect(w.result?.status).toBe(status) },
  { pattern: /^the reason names "(.+)"$/, run: (w, text) => expect(String(w.result?.why)).toContain(text) },
  { pattern: /^Chromium was loaded$/, run: (w) => expect(w.result?.loaded).toBe(true) },
  { pattern: /^Chromium was not loaded$/, run: (w) => expect(w.result?.loaded).toBe(false) },
  {
    pattern: /^the page drew a frame$/,
    run: (w) => {
      expect(w.result?.error).toBeUndefined()
      expect(typeof w.result?.firstFrameMs).toBe('number')
    },
  },
  {
    pattern: /^no helper process is left once it stops$/,
    run: (w) => {
      const pids = (w.result?.helperPids as number[] | undefined) ?? []
      expect(pids.length).toBeGreaterThan(0)
      expect(leftAfter(pids)).toEqual([])
    },
  },
  {
    pattern: /^"(.+)" may compile code at run time$/,
    run: (w, helper) => expect(entitlements(w, helper)).toContain('com.apple.security.cs.allow-jit'),
  },
  {
    pattern: /^"(.+)" may load code it was not built with$/,
    run: (w, helper) => expect(entitlements(w, helper)).toContain('com.apple.security.cs.disable-library-validation'),
  },
  {
    pattern: /^"(.+)" may not load code it was not built with$/,
    run: (w, helper) => expect(entitlements(w, helper)).not.toContain('disable-library-validation'),
  },
  {
    pattern: /^every helper app is signed by the app's team with the hardened runtime$/,
    run: (w) => {
      for (const app of helperApps(w)) {
        const p = Bun.spawnSync(['codesign', '-dvv', app], { stderr: 'pipe' })
        const said = p.stderr.toString()
        expect(said).toContain('Authority=Developer ID Application')
        expect(said).toMatch(/flags=0x[0-9a-f]*\(runtime\)/)
      }
    },
  },
  {
    pattern: /^Gatekeeper accepts every helper app as notarized$/,
    run: (w) => {
      for (const app of helperApps(w)) {
        const p = Bun.spawnSync(['spctl', '--assess', '--type', 'execute', '-vv', app], { stderr: 'pipe' })
        expect(p.exitCode).toBe(0)
        expect(p.stderr.toString()).toContain('Notarized Developer ID')
      }
    },
  },
]

type Scenario = { feature: string; name: string; tags: string[]; steps: string[] }

/** Feature, Scenario, tags and Given/When/Then/And/But lines: what these files use of Gherkin. */
export function parse(text: string, feature: string): Scenario[] {
  const out: Scenario[] = []
  let tags: string[] = []
  for (const raw of text.split('\n')) {
    const line = raw.trim()
    if (line.startsWith('@')) tags = line.split(/\s+/).map((t) => t.slice(1))
    else if (line.startsWith('Scenario:')) {
      out.push({ feature, name: line.slice('Scenario:'.length).trim(), tags, steps: [] })
      tags = []
    } else {
      const step = /^(Given|When|Then|And|But) (.+)$/.exec(line)
      if (step && out.length) out[out.length - 1].steps.push(step[2])
    }
  }
  return out
}

const HERE = dirname(new URL(import.meta.url).pathname)
for (const file of readdirSync(HERE).filter((f) => f.endsWith('.feature')).sort()) {
  for (const scenario of parse(readFileSync(join(HERE, file), 'utf8'), file)) {
    const skip = !RUNTIME || !PROBE || (scenario.tags.includes('launch') && !can.launch) || (scenario.tags.includes('signed') && !can.signed) || (scenario.tags.includes('app') && !can.app)
    test.skipIf(skip)(`${file}: ${scenario.name}`, async () => {
      const world: World = { scratch: [] }
      try {
        for (const text of scenario.steps) {
          const step = STEPS.find((s) => s.pattern.test(text))
          if (!step) throw new Error(`no step reads "${text}"`)
          await step.run(world, ...(step.pattern.exec(text)!.slice(1)))
        }
        if (process.env.GITHUB_STEP_SUMMARY) appendFileSync(process.env.GITHUB_STEP_SUMMARY, `- ✅ ${scenario.name}\n`)
      } catch (e) {
        if (process.env.GITHUB_STEP_SUMMARY) appendFileSync(process.env.GITHUB_STEP_SUMMARY, `- ❌ ${scenario.name}\n`)
        throw e
      } finally {
        for (const dir of world.scratch) if (existsSync(dir)) rmSync(dir, { recursive: true, force: true })
      }
    }, 120_000)
  }
}

test('every step of every scenario is one this file reads', () => {
  for (const file of readdirSync(HERE).filter((f) => f.endsWith('.feature'))) {
    for (const scenario of parse(readFileSync(join(HERE, file), 'utf8'), file)) {
      for (const text of scenario.steps) expect(STEPS.some((s) => s.pattern.test(text)), `${scenario.name}: ${text}`).toBe(true)
    }
  }
})
