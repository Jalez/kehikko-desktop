// The web runtime's bench: the probe three times on the built runtime, the median of each measure, and Chrome on the
// same machine showing the same page beside it, for reference.
//
//   bun web-runtime/bench.ts --probe <kehikot-web-probe> --runtime <folder> --out <measured.json>
//
// measured.json is what `dev/release/budgets.ts check web-runtime/budgets.json <arch> measured.json` holds to the
// budgets. The table, with Chrome's column, goes to the job summary. Run on CI only (web-runtime.yml): it starts
// Chromium and Chrome and measures the whole machine's processes.
import { appendFileSync, existsSync, mkdtempSync, rmSync, writeFileSync } from 'node:fs'
import { tmpdir } from 'node:os'
import { join } from 'node:path'

import { leftAfter } from './leftovers'

const RUNS = 3
const REST_S = 5
const MEASURES = ['checkMs', 'loadMs', 'initMs', 'firstFrameMs', 'shutdownMs', 'idleCores', 'memoryMb', 'helpers', 'leftovers'] as const
const CHROME = '/Applications/Google Chrome.app/Contents/MacOS/Google Chrome'
const PAGE = "data:text/html,<!doctype html><title>probe</title><body style='margin:0;background:%23fafafa;font:16px system-ui'><h1>Kehikot web runtime</h1><p>A still page.</p>"

export function median(values: number[]): number {
  const s = [...values].sort((a, b) => a - b)
  const mid = Math.floor(s.length / 2)
  return s.length % 2 ? s[mid] : (s[mid - 1] + s[mid]) / 2
}

/** `ps` processor time `[[h:]m:]s.cc` in seconds. */
export function seconds(said: string): number {
  return said.split(':').reduce((total, part) => total * 60 + Number(part), 0)
}

type Proc = { pid: number; ppid: number; rss: number; cpu: number }

export function processes(): Proc[] {
  const out = Bun.spawnSync(['ps', '-A', '-o', 'pid=,ppid=,rss=,time=']).stdout.toString()
  return out
    .split('\n')
    .map((l) => l.trim().split(/\s+/))
    .filter((f) => f.length === 4)
    .map(([pid, ppid, rss, time]) => ({ pid: Number(pid), ppid: Number(ppid), rss: Number(rss), cpu: seconds(time) }))
}

export function treeOf(root: number, all: Proc[]): Proc[] {
  const ids = new Set([root])
  for (let grew = true; grew; ) {
    grew = false
    for (const p of all) if (ids.has(p.ppid) && !ids.has(p.pid)) (ids.add(p.pid), (grew = true))
  }
  return all.filter((p) => ids.has(p.pid))
}

/** Chrome showing the page in a window of its own profile: its processes, memory and processor at rest. */
async function chrome(): Promise<Record<string, number> | null> {
  if (!existsSync(CHROME)) return null
  const profile = mkdtempSync(join(tmpdir(), 'chrome-ref-'))
  const p = Bun.spawn([CHROME, `--user-data-dir=${profile}`, '--no-first-run', '--no-default-browser-check', '--disable-sync', '--new-window', PAGE], { stdout: 'ignore', stderr: 'ignore' })
  await Bun.sleep(5000)
  const before = treeOf(p.pid, processes())
  await Bun.sleep(REST_S * 1000)
  const after = treeOf(p.pid, processes())
  const cpu = after.reduce((s, x) => s + x.cpu, 0) - before.reduce((s, x) => s + x.cpu, 0)
  p.kill()
  await p.exited
  rmSync(profile, { recursive: true, force: true })
  return {
    helpers: after.length - 1,
    memoryMb: Math.round(after.reduce((s, x) => s + x.rss, 0) / 1024),
    idleCores: Math.round((cpu / REST_S) * 1000) / 1000,
  }
}

function flag(name: string): string {
  const i = process.argv.indexOf(name)
  const v = i >= 0 ? process.argv[i + 1] : undefined
  if (!v) {
    console.error('usage: bench.ts --probe <kehikot-web-probe> --runtime <folder> --out <measured.json>')
    process.exit(2)
  }
  return v
}

if (import.meta.main) {
  const probe = flag('--probe')
  const runtime = flag('--runtime')
  const out = flag('--out')
  const runs: Record<string, unknown>[] = []
  for (let i = 0; i < RUNS; i++) {
    const p = Bun.spawnSync([probe, '--runtime', runtime, '--rest', String(REST_S)], { stderr: 'pipe' })
    const text = p.stdout.toString()
    const run = JSON.parse(text.slice(text.indexOf('{'), text.lastIndexOf('}') + 1))
    console.log(`run ${i + 1}: ${JSON.stringify(run)}`)
    if (p.exitCode !== 0) {
      console.error(`::error title=The probe failed::run ${i + 1} exited ${p.exitCode}: ${run.error ?? run.why ?? ''}\n${p.stderr.toString().slice(-3000)}`)
      process.exit(1)
    }
    // Helpers still running five seconds after the probe exited.
    run.leftovers = leftAfter((run.helperPids as number[] | undefined) ?? []).length
    runs.push(run)
  }
  const measured: Record<string, number> = {}
  for (const m of MEASURES) measured[m] = median(runs.map((r) => Number(r[m])))
  writeFileSync(out, `${JSON.stringify({ ...measured, runs }, null, 2)}\n`)

  const ref = await chrome()
  const row = (m: string) => `| ${m} | ${measured[m]} | ${ref && m in ref ? ref[m] : '—'} |`
  const text = [
    `#### Web runtime on the probe (median of ${RUNS}), and Chrome showing the same page`,
    '',
    '| measure | runtime | Chrome |',
    '|---|---|---|',
    ...MEASURES.map(row),
    ref ? `\nChrome: the processes of one window of its own profile, at rest for ${REST_S} s after 5 s to start; its start and check are not comparable and left out.` : '\nChrome was not on this machine.',
  ].join('\n')
  console.log(text)
  if (process.env.GITHUB_STEP_SUMMARY) appendFileSync(process.env.GITHUB_STEP_SUMMARY, `${text}\n\n`)
}
