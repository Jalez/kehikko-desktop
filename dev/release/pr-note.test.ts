/**
 * The release-note check of a pull request, as the action runs it: the description is read from the event file, not
 * handed over, since a step's inputs and environment are printed in its log, and the log is public and keeps what is
 * edited out of a description later.
 */
import { afterAll, describe, expect, test } from 'bun:test'
import { spawnSync } from 'node:child_process'
import { existsSync, mkdtempSync, readFileSync, rmSync, writeFileSync } from 'node:fs'
import { tmpdir } from 'node:os'
import { join } from 'node:path'

const root = mkdtempSync(join(tmpdir(), 'pr-note-'))
afterAll(() => rmSync(root, { recursive: true, force: true }))

function run(env: Record<string, string>) {
  const out = join(mkdtempSync(join(root, 'run-')), 'note.md')
  const ran = spawnSync('bun', [join(import.meta.dir, 'pr-note.ts'), '--out', out], { encoding: 'utf8', env: { PATH: process.env.PATH!, ...env } })
  return { code: ran.status, said: ran.stdout + ran.stderr, note: existsSync(out) ? readFileSync(out, 'utf8') : null }
}

function event(content: unknown): string {
  const file = join(mkdtempSync(join(root, 'event-')), 'event.json')
  writeFileSync(file, typeof content === 'string' ? content : JSON.stringify(content))
  return file
}

/** What it is, the description, the exit code, the note it writes. */
const bodies: [string, string | null, number, string | null][] = [
  ['a note', 'Zebedee\n\n## Release note\n\nKind: fix\n\n- **Zebedee is back.** One line.\n', 0, 'Kind: fix\n\n- **Zebedee is back.** One line.\n'],
  ['Windows line ends', 'x\r\n## Release note\r\nKind: feature\r\n\r\n**Zebedee is new.**\r\n', 0, 'Kind: feature\n\n- **Zebedee is new.**\n'],
  ['none', 'Zebedee\n## Release note\n\nKind: none\n', 0, ''],
  ['no section', 'Zebedee', 1, null],
  ['an empty description', '', 1, null],
  ['no description', null, 1, null],
  ['an unknown kind', 'Zebedee\n## Release note\n\nKind: chore\n', 1, null],
  ['a kind with no line', 'Zebedee\n## Release note\n\nKind: fix\n', 1, null],
  ['no kind', 'x\n## Release note\n\n- **Zebedee is back.**\n', 1, null],
]

describe('the description of a pull request', () => {
  test.each(bodies)('%s, from the event: the verdict, and the text is not in the log', (_what, body, code, note) => {
    const ran = run({ GITHUB_EVENT_PATH: event({ pull_request: { body } }) })
    expect(ran.code).toBe(code)
    expect(ran.note).toBe(note)
    expect(ran.said).not.toContain('Zebedee')
  })

  test.each(bodies)('%s, from BODY, as it is run by hand: the same verdict', (_what, body, code, note) => {
    const ran = run({ BODY: body ?? '', GITHUB_EVENT_PATH: event({ pull_request: { body: 'another' } }) })
    expect([ran.code, ran.note]).toEqual([code, note])
  })

  test('an event that cannot be read, or is no pull request, fails and quotes nothing', () => {
    for (const file of [event('{"Zebedee'), event({}), '/nowhere/event.json']) {
      const ran = run({ GITHUB_EVENT_PATH: file })
      expect(ran.code).toBe(1)
      expect(ran.said).toMatch(/^::error::.*could not be read/m)
      expect(ran.said).not.toContain('Zebedee')
    }
    expect(run({}).code).toBe(1)
  })
})

test('no workflow or action here hands a step the text of a pull request: the runner would print it', () => {
  const listed = spawnSync('git', ['grep', '-nE', String.raw`github\.event\.[a-z_.]*(body|title|message)|inputs\.body`, '--', '.github'], { cwd: join(import.meta.dir, '../..'), encoding: 'utf8' })
  expect(listed.status).toBe(1)
  expect(listed.stdout).toBe('')
})
