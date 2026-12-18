// Budgets that only go down: the app's and the web runtime's sizes (size-budget.json) and what the runtime costs to
// start and keep (web-runtime/budgets.json).
//
// A budget file is `{ "most": { key: number }, "least": { key: number } }`, keys `<scope>.<measure>` (the scope an
// architecture, or a file). Two checks:
//
//   bun dev/release/budgets.ts check <budgets.json> <scope> <measured.json | key=value…>
//     every budget of that scope against what was measured: over `most`, under `least`, or not measured at all,
//     fails. The table goes to the job summary.
//   bun dev/release/budgets.ts tighten <budgets.json> --base <git ref>
//     against the file at the base of a pull request: a budget raised (`most`), lowered (`least`) or removed fails.
//     A new budget, or a new file, passes. Lowering a `most` to what is measured now is how a gain is kept.
import { appendFileSync, readFileSync } from 'node:fs'

export type Budgets = { most?: Record<string, number>; least?: Record<string, number> }
export type Line = { key: string; kind: 'most' | 'least'; budget: number; measured: number | null; ok: boolean }

export function parseBudgets(text: string, where: string): Budgets {
  const value = JSON.parse(text)
  for (const kind of ['most', 'least'] as const) {
    const table = value[kind]
    if (table === undefined) continue
    if (typeof table !== 'object' || table === null || Array.isArray(table)) throw new Error(`${where}: "${kind}" is not an object`)
    for (const [key, n] of Object.entries(table)) {
      if (typeof n !== 'number' || !Number.isFinite(n)) throw new Error(`${where}: ${kind}.${key} is not a number`)
      if (!/^[A-Za-z0-9_-]+(\.[A-Za-z0-9_-]+)+$/.test(key)) throw new Error(`${where}: ${kind}.${key} is not <scope>.<measure>`)
    }
  }
  return value
}

/** Every budget of `scope` against `measured` (keys without the scope). */
export function check(budgets: Budgets, scope: string, measured: Record<string, number>): Line[] {
  const lines: Line[] = []
  for (const kind of ['most', 'least'] as const) {
    for (const [key, budget] of Object.entries(budgets[kind] ?? {})) {
      if (!key.startsWith(`${scope}.`)) continue
      const value = measured[key.slice(scope.length + 1)]
      const m = typeof value === 'number' && Number.isFinite(value) ? value : null
      lines.push({ key, kind, budget, measured: m, ok: m !== null && (kind === 'most' ? m <= budget : m >= budget) })
    }
  }
  return lines
}

export type Loosened = { key: string; kind: 'most' | 'least'; base: number; now: number | null }

/** The budgets `now` loosened or dropped against `base`. */
export function loosened(base: Budgets, now: Budgets): Loosened[] {
  const out: Loosened[] = []
  for (const kind of ['most', 'least'] as const) {
    for (const [key, was] of Object.entries(base[kind] ?? {})) {
      const is = now[kind]?.[key]
      if (is === undefined) out.push({ key, kind, base: was, now: null })
      else if (kind === 'most' ? is > was : is < was) out.push({ key, kind, base: was, now: is })
    }
  }
  return out
}

export function table(lines: Line[]): string {
  const rows = lines.map((l) => `| ${l.key} | ${l.kind === 'most' ? '≤' : '≥'} ${l.budget} | ${l.measured ?? 'not measured'} | ${l.ok ? 'ok' : '**over**'} |`)
  return ['| budget | allowed | measured | |', '|---|---|---|---|', ...rows].join('\n')
}

/** `key=value` arguments, or one JSON file of numbers (other fields are left out). */
export function measuredFrom(args: string[]): Record<string, number> {
  if (args.length === 1 && !args[0].includes('=')) {
    const value = JSON.parse(readFileSync(args[0], 'utf8'))
    return Object.fromEntries(Object.entries(value).filter((e): e is [string, number] => typeof e[1] === 'number'))
  }
  return Object.fromEntries(
    args.map((a) => {
      const [k, v] = a.split('=')
      return [k, Number(v)]
    }),
  )
}

function summary(text: string) {
  console.log(text)
  if (process.env.GITHUB_STEP_SUMMARY) appendFileSync(process.env.GITHUB_STEP_SUMMARY, `${text}\n\n`)
}

if (import.meta.main) {
  const [cmd, file, ...rest] = process.argv.slice(2)
  if (cmd === 'check' && file && rest.length >= 2) {
    const [scope, ...args] = rest
    const lines = check(parseBudgets(readFileSync(file, 'utf8'), file), scope, measuredFrom(args))
    if (lines.length === 0) {
      console.error(`${file} has no budget for ${scope}: give it one before it is measured.`)
      process.exit(1)
    }
    summary(`#### ${file}: ${scope}\n\n${table(lines)}`)
    const bad = lines.filter((l) => !l.ok)
    for (const l of bad) console.error(`::error title=Over budget::${l.key} is ${l.measured ?? 'not measured'}; the budget is ${l.kind} ${l.budget} (${file}).`)
    process.exit(bad.length ? 1 : 0)
  } else if (cmd === 'tighten' && file && rest[0] === '--base' && rest[1]) {
    const shown = Bun.spawnSync(['git', 'show', `${rest[1]}:${file}`])
    if (shown.exitCode !== 0) {
      console.log(`${file} is new against ${rest[1]}: nothing to compare.`)
      process.exit(0)
    }
    const bad = loosened(parseBudgets(shown.stdout.toString(), `${rest[1]}:${file}`), parseBudgets(readFileSync(file, 'utf8'), file))
    for (const l of bad) {
      const what = l.now === null ? 'was removed' : `went from ${l.base} to ${l.now}`
      console.error(`::error title=A budget was loosened::${file}: ${l.kind}.${l.key} ${what}. A budget only tightens; measure the change against it instead.`)
    }
    if (!bad.length) console.log(`${file}: no budget loosened against ${rest[1]}.`)
    process.exit(bad.length ? 1 : 0)
  } else {
    console.error('usage: budgets.ts check <budgets.json> <scope> <measured.json | key=value…>\n       budgets.ts tighten <budgets.json> --base <ref>')
    process.exit(2)
  }
}
