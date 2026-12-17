import { describe, expect, test } from 'bun:test'
import { execFileSync, spawnSync } from 'node:child_process'
import { mkdtempSync, rmSync, writeFileSync } from 'node:fs'
import { tmpdir } from 'node:os'
import { join } from 'node:path'

import { addedIn, check, namesAPlace } from './public-text.ts'

/* This file is public and checked too, so each path is put together here and never written out. */
const MAC = ['', 'Users'].join('/')
const LINUX = ['', 'home'].join('/')
const OURS = ['~', 'Projects'].join('/')

describe('a line that names a place on somebody\'s computer', () => {
  test.each([
    `${MAC}/ada/notes.txt`,
    `see \`${MAC}/ada\``,
    `file://${MAC}/ada.l-2/x`,
    `${MAC}/ada/Projects/kehikko/server`,
    `C:${MAC.replaceAll('/', '\\')}\\ada\\x`,
    `-I${MAC}/ada/include`,
    `~/.claude/projects/${MAC.replaceAll('/', '-')}-ada-Projects-secret`,
    `cd ${LINUX}/ada/src`,
    `"${LINUX}/ada/src"`,
    `${OURS}/secret`,
    `${OURS}/secret/kehikko`,
    `$HOME/${OURS.slice(2)}/secret`,
    `\${HOME}/${OURS.slice(2)}/secret`,
    `${MAC}/you/x and ${MAC}/ada/x`,
    `${OURS}/kehikko and ${OURS}/secret`,
  ])('%# is found', (line) => expect(namesAPlace(line)).toBe(true))

  test.each([
    '',
    `${OURS}/kehikko`,
    `${OURS}/kehikko-try-worktrees.noindex/repo`,
    `${OURS}/kehikko*`,
    `${OURS}/<x>, ${OURS}/*, ${OURS}/…`,
    `${MAC}/<name>/, ${MAC}/$USER/, ${MAC}/*/`,
    `${MAC}/you/x ${MAC}/someone/x ${MAC}/p ${LINUX}/runner/work`,
    `${MAC}/Shared/x`,
    `https://api.example.com${MAC.toLowerCase()}/ada/repos`,
    `https://example.com${LINUX}/ada/page`,
    `{scratch}${LINUX}/data/x`,
    `${LINUX}/.app/admin.txt`,
    '~/Library/Application Support/Kehikot',
    'every project of the person, in words',
  ])('%# is not', (line) => expect(namesAPlace(line)).toBe(false))
})

test('each finding says the field and the line, and never the text', () => {
  const found = check({
    title: `fix: ${MAC}/ada/x`,
    body: `fine\r\n\r\n${OURS}/secret`,
    commits: [{ sha: 'a'.repeat(40), message: 'fine' }, { sha: 'b'.repeat(40), message: `fix\n\nfrom ${LINUX}/ada/x` }],
    added: [{ path: 'a.ts', line: 7, text: `${MAC}/ada` }, { path: 'b.ts', line: 1, text: 'fine' }],
  })
  expect(found).toEqual(['the title', 'the description, line 3', 'the message of commit bbbbbbb, line 3', 'the added line a.ts:7'])
  expect(check({ title: 'x', body: null, commits: [], added: [] })).toEqual([])
})

test('a file whose own name is such a path is said without its name', () => {
  const path = `notes${MAC}/ada/x.md`
  expect(check({ title: '', body: '', commits: [], added: [{ path, line: 2, text: `${OURS}/secret` }] })).toEqual(['an added line 2 of a file whose name is such a path'])
})

test('the added lines of a diff, with their numbers; a line that looks like a header is a line', () => {
  const diff = ['diff --git a/a.ts b/a.ts', '--- a/a.ts', '+++ b/a.ts', '@@ -3 +3,2 @@ x', '-old', '+new', '+++ b/not-a-file', '@@ -9,0 +11 @@', '+last', 'diff --git a/gone b/gone', '--- a/gone', '+++ /dev/null', '@@ -1 +0,0 @@', '-bye', 'diff --git a/b c b/b c', '--- /dev/null', '+++ b/b c\t', '@@ -0,0 +1 @@', '+only', '\\ No newline at end of file', ''].join('\n')
  expect(addedIn(diff)).toEqual([
    { path: 'a.ts', line: 3, text: 'new' },
    { path: 'a.ts', line: 4, text: '++ b/not-a-file' },
    { path: 'a.ts', line: 11, text: 'last' },
    { path: 'b c', line: 1, text: 'only' },
  ])
})

describe('as CI runs it, on an event file and a real git', () => {
  const run = (pull: { title: string; body: string | null }, line = 'fine', message = 'fine') => {
    const dir = mkdtempSync(join(tmpdir(), 'try-public-'))
    try {
      const git = (...args: string[]) => execFileSync('git', ['-c', 'user.name=t', '-c', 'user.email=t@example.com', '-c', 'commit.gpgsign=false', ...args], { cwd: dir, encoding: 'utf8', stdio: ['ignore', 'pipe', 'pipe'] }).trim()
      git('init', '-q', '-b', 'main')
      writeFileSync(join(dir, 'a'), `${MAC}/ada is here already\n`)
      git('add', '-A')
      git('commit', '-qm', 'base')
      const base = git('rev-parse', 'HEAD')
      writeFileSync(join(dir, 'a'), `${MAC}/ada is here already\n${line}\n`)
      git('commit', '-qam', message)
      const event = join(dir, 'event.json')
      writeFileSync(event, JSON.stringify({ pull_request: { ...pull, base: { sha: base }, head: { sha: git('rev-parse', 'HEAD') } } }))
      const ran = spawnSync('bun', [join(import.meta.dir, './public-text.ts')], { cwd: dir, encoding: 'utf8', env: { ...process.env, GITHUB_EVENT_PATH: event } })
      return { code: ran.status, said: ran.stdout + ran.stderr }
    } finally {
      rmSync(dir, { recursive: true, force: true })
    }
  }

  test('nothing to say passes, also with what was there before and no description', () => {
    expect(run({ title: 'fine', body: null }).code).toBe(0)
  })

  test.each([
    ['the title', { title: `${MAC}/zebedee/x`, body: '' }, 'fine', 'fine'],
    ['the description, line 2', { title: '', body: `\n${MAC}/zebedee/x` }, 'fine', 'fine'],
    ['the added line a:2', { title: '', body: '' }, `${MAC}/zebedee/x`, 'fine'],
    ['line 1', { title: '', body: '' }, 'fine', `${MAC}/zebedee/x`],
  ])('%s fails, and the log does not repeat it', (where, pull, line, message) => {
    const { code, said } = run(pull, line, message)
    expect(code).toBe(1)
    expect(said).toContain(where)
    expect(said).not.toContain('zebedee')
  })

  test('an event that is no pull request fails: a check that read nothing never passes', () => {
    const dir = mkdtempSync(join(tmpdir(), 'try-public-'))
    writeFileSync(join(dir, 'event.json'), '{}')
    const ran = spawnSync('bun', [join(import.meta.dir, './public-text.ts')], { cwd: dir, env: { ...process.env, GITHUB_EVENT_PATH: join(dir, 'event.json') } })
    rmSync(dir, { recursive: true, force: true })
    expect(ran.status).toBe(1)
  })
})
