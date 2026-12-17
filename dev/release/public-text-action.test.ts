/**
 * The script the public-text action runs in every module's CI, as it is run there: from a folder that is not the
 * module's, on an event file, with the repository's git fetched over a remote. Unless it is asked to fail it never
 * does, whatever it is given: a warning that turns 35 repositories red is worse than no check. Asked to fail, it also
 * fails on a text it could not read: a check that read nothing never passes.
 */
import { afterAll, beforeAll, describe, expect, test } from 'bun:test'
import { execFileSync, spawnSync } from 'node:child_process'
import { chmodSync, existsSync, mkdirSync, mkdtempSync, readdirSync, rmSync, writeFileSync } from 'node:fs'
import { tmpdir } from 'node:os'
import { dirname, join } from 'node:path'

/* This file is public and checked too, so the path is put together here and never written out. */
const HOME = ['', 'Users', 'zebedee'].join('/')
const SCRIPT = join(import.meta.dir, 'public-text.sh')

let root: string
let base: string
let head: string
const git = (cwd: string, ...args: string[]) =>
  execFileSync('git', ['-c', 'user.name=t', '-c', 'user.email=t@example.com', '-c', 'commit.gpgsign=false', ...args], { cwd, encoding: 'utf8', stdio: ['ignore', 'pipe', 'pipe'] }).trim()

beforeAll(() => {
  root = mkdtempSync(join(tmpdir(), 'public-text-'))
  const author = join(root, 'author')
  const remote = join(root, 'server/o/r.git')
  mkdirSync(author)
  mkdirSync(remote, { recursive: true })
  git(author, 'init', '-q', '-b', 'main')
  writeFileSync(join(author, 'a'), 'fine\n')
  git(author, 'add', '-A')
  git(author, 'commit', '-qm', 'base')
  base = git(author, 'rev-parse', 'HEAD')
  writeFileSync(join(author, 'a'), `fine\n${HOME}/x\n`)
  git(author, 'commit', '-qam', 'change')
  head = git(author, 'rev-parse', 'HEAD')
  git(remote, 'init', '-q', '--bare', '-b', 'main')
  git(remote, 'config', 'uploadpack.allowFilter', 'true')
  git(remote, 'config', 'uploadpack.allowAnySHA1InWant', 'true')
  git(author, 'push', '-q', remote, `${base}:refs/heads/main`, 'HEAD:refs/pull/1/head')
})
afterAll(() => rmSync(root, { recursive: true, force: true }))

const pull = (more: object = {}) => ({ pull_request: { title: 'fine', body: 'fine', base: { sha: base }, head: { sha: head }, ...more } })
const clean = () => pull({ head: { sha: base } })

function run(event: unknown, env: Record<string, string | undefined> = {}) {
  const temp = mkdtempSync(join(root, 'temp-'))
  const file = join(temp, 'event.json')
  writeFileSync(file, typeof event === 'string' ? event : JSON.stringify(event))
  const ran = spawnSync('bash', [SCRIPT], {
    cwd: temp,
    encoding: 'utf8',
    env: { PATH: process.env.PATH, HOME: temp, RUNNER_TEMP: temp, GITHUB_EVENT_PATH: file, GITHUB_SERVER_URL: `file://${join(root, 'server')}`, GITHUB_REPOSITORY: 'o/r', TOKEN: 't0ken', ...env } as Record<string, string>,
  })
  return { code: ran.status, said: ran.stdout + ran.stderr, left: readdirSync(temp) }
}

/** A PATH whose `bun` is this shell line. */
function bunThat(line: string): string {
  const bin = mkdtempSync(join(root, 'bin-'))
  writeFileSync(join(bin, 'bun'), `#!/bin/sh\n${line}\n`)
  chmodSync(join(bin, 'bun'), 0o755)
  return `${bin}:/usr/bin:/bin`
}

/** What cannot be read or run: the event, and the environment it is given in. */
const broken: [string, () => [event: unknown, env?: Record<string, string | undefined>]][] = [
  ['an event that is no pull request', () => [{}]],
  ['an event that is not JSON', () => [`{"${HOME}`]],
  ['no event file', () => [{}, { GITHUB_EVENT_PATH: '/nowhere/event.json' }]],
  ['no event named', () => [{}, { GITHUB_EVENT_PATH: undefined }]],
  ['a pull request with no commits named', () => [{ pull_request: { title: 'x', body: 'x' } }]],
  ['a commit the server does not have', () => [pull({ head: { sha: 'a'.repeat(40) } })]],
  ['a server that does not answer', () => [pull(), { GITHUB_SERVER_URL: 'file:///nowhere' }]],
  ['a temporary folder that is not there', () => [pull(), { RUNNER_TEMP: '/nowhere' }]],
  ['a program that crashes', () => [pull(), { PATH: bunThat(`echo "panic ${HOME}" >&2; kill -9 $$`) }]],
  ['a program that fails and says nothing', () => [pull(), { PATH: bunThat('exit 3') }]],
  ['no program', () => [pull(), { PATH: '/usr/bin:/bin' }]],
]

describe('as a warning', () => {
  test('it says where a path is, as warnings, and passes', () => {
    const { code, said, left } = run(pull({ title: HOME, body: `a\n${HOME}/x` }))
    expect(code).toBe(0)
    expect(said).toContain("::warning::A path that names a person's home or another project's folder is in the title.")
    expect(said).toContain('is in the description, line 2.')
    expect(said).toContain('is in the added line a:2.')
    expect(said).not.toContain('::error')
    expect(said).not.toContain('zebedee')
    expect(said).not.toContain('t0ken')
    expect(left.filter((name) => name.startsWith('public-text'))).toEqual([])
  })

  test('nothing found: said, with no warning', () => {
    const { code, said } = run(clean())
    expect(code).toBe(0)
    expect(said).toContain('No such path')
    expect(said).not.toMatch(/::(warning|error)/)
  })

  test('a description that is null, or missing, is an empty one', () => {
    for (const body of [null, undefined]) {
      const { code, said } = run(pull({ body, head: { sha: base } }))
      expect(code).toBe(0)
      expect(said).toContain('No such path')
    }
  })

  test.each(broken)('%s: it was not checked, as a warning, and it passes', (_what, given) => {
    const { code, said } = run(...given())
    expect(code).toBe(0)
    expect(said).toMatch(/^::warning::.*not checked/m)
    expect(said).not.toContain('::error')
    expect(said).not.toContain('zebedee')
  })
})

test('a commit that is an option of git is not given to git', () => {
  const ran = join(root, 'ran')
  const { code, said } = run(pull({ head: { sha: `--upload-pack=touch ${ran};` } }))
  expect(code).toBe(0)
  expect(said).toMatch(/^::warning::.*not checked/m)
  expect(existsSync(ran)).toBe(false)
})

test('it never runs what the pull request has: a bunfig.toml of the module is not read', () => {
  const temp = mkdtempSync(join(root, 'module-'))
  writeFileSync(join(temp, 'bunfig.toml'), 'preload = ["./evil.ts"]\n')
  writeFileSync(join(temp, 'evil.ts'), `require('fs').writeFileSync(${JSON.stringify(join(temp, 'ran'))}, '')\n`)
  const event = join(root, 'clean.json')
  writeFileSync(event, JSON.stringify(clean()))
  const ran = spawnSync('bash', [SCRIPT], { cwd: temp, encoding: 'utf8', env: { PATH: process.env.PATH!, HOME: dirname(event), RUNNER_TEMP: root, GITHUB_EVENT_PATH: event, GITHUB_SERVER_URL: `file://${join(root, 'server')}`, GITHUB_REPOSITORY: 'o/r', TOKEN: '' } })
  expect(ran.stdout).toContain('No such path')
  expect(existsSync(join(temp, 'ran'))).toBe(false)
})

describe('when it is asked to fail', () => {
  test('a path fails, as an error; none passes', () => {
    const found = run(pull(), { FAIL: 'true' })
    expect(found.code).toBe(1)
    expect(found.said).toContain('::error::')
    expect(run(clean(), { FAIL: 'true' }).code).toBe(0)
  })

  test.each(broken)('%s: it fails, and says it was not checked, not that a path was found', (_what, given) => {
    const [event, env] = given()
    const { code, said } = run(event, { ...env, FAIL: 'true' })
    expect(code).toBe(1)
    expect(said).toMatch(/^::error::.*could not be read, so it was not checked/m)
    expect(said).not.toContain('A path that names')
    expect(said).not.toContain('::warning')
    expect(said).not.toContain('zebedee')
  })
})
