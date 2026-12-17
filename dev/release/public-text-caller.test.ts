/**
 * The step of every module's CI that says when the module has no caller of the shared public-text workflow, as it is
 * run there: in the module's checkout, which is anybody's. It never fails, whatever it finds: it runs in 35
 * repositories at once.
 */
import { afterAll, describe, expect, test } from 'bun:test'
import { spawnSync } from 'node:child_process'
import { chmodSync, mkdirSync, mkdtempSync, readFileSync, rmSync, symlinkSync, writeFileSync } from 'node:fs'
import { tmpdir } from 'node:os'
import { join } from 'node:path'

const SCRIPT = join(import.meta.dir, 'public-text-caller.sh')
const TOP = join(import.meta.dir, '../..')
const SHARED = 'Jalez/kehikko-desktop/.github/workflows/public-text.yml'
const root = mkdtempSync(join(tmpdir(), 'public-text-caller-'))
afterAll(() => rmSync(root, { recursive: true, force: true }))

const CI = 'name: ci\non:\n  pull_request:\njobs:\n  ci:\n    uses: Jalez/kehikko-desktop/.github/workflows/module-ci.yml@main\n'
const caller = (uses: string) => `name: x\non:\n  pull_request:\n    types: [edited]\njobs:\n  any:\n    uses: ${uses}\n`

function module(files: Record<string, string>): string {
  const dir = mkdtempSync(join(root, 'module-'))
  mkdirSync(join(dir, '.github/workflows'), { recursive: true })
  for (const [name, text] of Object.entries(files)) writeFileSync(join(dir, '.github/workflows', name), text)
  return dir
}

function run(dir: string, env: Record<string, string> = {}) {
  const ran = spawnSync('bash', [SCRIPT], { cwd: root, encoding: 'utf8', env: { PATH: process.env.PATH!, HOME: root, GITHUB_WORKSPACE: dir, ...env } })
  return { code: ran.status, said: ran.stdout + ran.stderr }
}

function bunThat(line: string): string {
  const bin = mkdtempSync(join(root, 'bin-'))
  writeFileSync(join(bin, 'bun'), `#!/bin/sh\n${line}\n`)
  chmodSync(join(bin, 'bun'), 0o755)
  return `${bin}:/usr/bin:/bin`
}

describe('a module that calls it stays quiet', () => {
  const quiet: [string, Record<string, string>][] = [
    ['from public-text.yml', { 'ci.yml': CI, 'public-text.yml': caller(`${SHARED}@main`) }],
    ['from a file of another name', { 'ci.yml': CI, 'words.yaml': caller(`${SHARED}@main`) }],
    ['as one job of several', { 'ci.yml': `${CI}  words:\n    uses: ${SHARED}@main\n` }],
    ['at a tag, quoted, in other case', { 'a.yml': caller(`"jalez/Kehikko-desktop/.github/workflows/public-text.yml@v1"`) }],
    ['beside a file that cannot be read as YAML', { 'a.yml': 'a: [', 'b.yml': caller(`${SHARED}@main`) }],
  ]
  test.each(quiet)('%s', (_what, files) => {
    const { code, said } = run(module(files))
    expect(code).toBe(0)
    expect(said).not.toContain('::')
  })
})

describe('a module that does not is warned, and passes', () => {
  const warned: [string, Record<string, string>][] = [
    ['only ci.yml', { 'ci.yml': CI }],
    ['a public-text.yml that is something else', { 'ci.yml': CI, 'public-text.yml': 'on: push\njobs:\n  a:\n    runs-on: x\n    steps:\n      - run: echo\n' }],
    ['only a comment that names it', { 'ci.yml': `# uses: ${SHARED}@main\n${CI}` }],
    ['only a step or a name that says it', { 'ci.yml': `name: ${SHARED}@main\non: push\njobs:\n  a:\n    steps:\n      - run: "uses: ${SHARED}@main"\n` }],
    ['another repository\'s workflow of that name', { 'a.yml': caller('someone/kehikko-desktop/.github/workflows/public-text.yml@main') }],
    ['a file that is not a workflow', { 'ci.yml': CI, 'public-text.yml.off': caller(`${SHARED}@main`) }],
    ['odd YAML', { 'ci.yml': CI, 'a.yml': 'jobs: [1, null]', 'b.yml': 'jobs:\n  a:\n  b: x\n', 'c.yml': '', 'd.yml': 'x' }],
  ]
  test.each(warned)('%s', (_what, files) => {
    const { code, said } = run(module(files))
    expect(code).toBe(0)
    expect(said.trim().split('\n')).toHaveLength(1)
    expect(said).toMatch(/^::warning title=[^:]*::/)
    expect(said).toContain('.github/workflows/public-text.yml')
    expect(said).toContain('https://github.com/Jalez/kehikko-module-template/blob/main/.github/workflows/public-text.yml')
  })

  test('what it says to paste is a caller this step is then quiet about', () => {
    const said = run(module({ 'ci.yml': CI })).said.trim()
    const text = said.replaceAll('%0A', '\n').replaceAll('%25', '%')
    const paste = text.slice(text.indexOf('\nname: ') + 1)
    expect(paste.split('\n').length).toBeLessThanOrEqual(14)
    const read = Bun.YAML.parse(paste) as Record<string, any>
    expect(read.on.pull_request.types).toEqual(['opened', 'edited', 'synchronize', 'reopened'])
    expect(read.permissions).toEqual({ contents: 'read' })
    expect(run(module({ 'public-text.yml': paste })).said).not.toContain('::')
  })
})

describe('when it cannot tell, it passes', () => {
  test('a file that cannot be read as YAML, and no caller elsewhere: not checked, and its text is not said', () => {
    const { code, said } = run(module({ 'ci.yml': CI, 'b.yml': 'zebedee: [' }))
    expect(code).toBe(0)
    expect(said).toMatch(/^::warning::.*could not be read/m)
    expect(said).not.toContain('zebedee')
  })
  const broken: [string, () => ReturnType<typeof run>][] = [
    ['no checkout', () => run('/nowhere')],
    ['no workflows folder', () => run(mkdtempSync(join(root, 'empty-')))],
    ['no bun', () => run(module({}), { PATH: '/usr/bin:/bin' })],
    ['a crash', () => run(module({}), { PATH: bunThat('echo "::error::zebedee" ; echo zebedee >&2; kill -9 $$') })],
  ]
  test.each(broken)('%s', (_what, go) => {
    const { code, said } = go()
    expect(code).toBe(0)
    expect(said).toMatch(/^::warning::.*could not be read/m)
    expect(said).not.toContain('::error')
    expect(said).not.toContain('zebedee')
  })
  test('a link out of the checkout is not followed', () => {
    const dir = module({ 'ci.yml': CI })
    const out = join(root, 'out.yml')
    writeFileSync(out, caller(`${SHARED}@main`))
    symlinkSync(out, join(dir, '.github/workflows/z.yml'))
    expect(run(dir).said).toContain('::warning title=')
  })
  test('nothing of the module is run: its bunfig.toml is not read', () => {
    const dir = module({ 'ci.yml': CI })
    writeFileSync(join(dir, 'bunfig.toml'), 'preload = ["./evil.ts"]\n')
    writeFileSync(join(dir, 'evil.ts'), 'console.log("evil ran")\n')
    const ran = spawnSync('bash', [SCRIPT], { cwd: dir, encoding: 'utf8', env: { PATH: process.env.PATH!, HOME: root, GITHUB_WORKSPACE: dir } })
    expect(ran.stdout).toContain('::warning title=')
    expect(ran.stdout).not.toContain('evil')
  })
})

describe('the workflows', () => {
  const read = (file: string) => Bun.YAML.parse(readFileSync(join(TOP, '.github/workflows', file), 'utf8')) as Record<string, any>

  test('the shared one is read-only, three minutes, and a warning unless its caller asks it to fail', () => {
    const flow = read('public-text.yml')
    expect(Object.keys(flow.on)).toEqual(['workflow_call'])
    expect(flow.on.workflow_call.inputs.fail).toMatchObject({ type: 'boolean', default: false })
    expect(flow.permissions).toEqual({ contents: 'read' })
    const [job, ...others] = Object.values(flow.jobs) as any[]
    expect(others).toEqual([])
    expect(job.if).toBe("github.event_name == 'pull_request'")
    expect(job.steps).toHaveLength(1)
    expect(job.steps[0]).toMatchObject({ uses: 'Jalez/kehikko-desktop/.github/actions/public-text@main', 'continue-on-error': '${{ !inputs.fail }}', 'timeout-minutes': 3, with: { fail: '${{ inputs.fail }}' } })
  })

  test('module-ci.yml says a caller is missing, and can never be turned red by it', () => {
    const steps = read('module-ci.yml').jobs.ci.steps as any[]
    const step = steps.find((one) => String(one.uses).includes('/public-text-caller@'))
    expect(step).toMatchObject({ uses: 'Jalez/kehikko-desktop/.github/actions/public-text-caller@main', 'continue-on-error': true, 'timeout-minutes': 3 })
    expect(step.if).toBe("github.event_name == 'pull_request' && matrix.os == fromJSON(inputs.runners)[0]")
    expect(steps.findIndex((one) => String(one.uses).startsWith('actions/checkout'))).toBeLessThan(steps.indexOf(step))
  })
})
