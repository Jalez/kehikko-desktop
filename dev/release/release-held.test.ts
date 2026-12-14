import { describe, expect, test } from 'bun:test'

import { heldIssue, type ModuleState, pending } from './release-held'

const held = (over: Partial<ModuleState> = {}): ModuleState => ({
  repo: 'Jalez/kehikko-claude',
  version: '0.30.0',
  tags: ['v0.29.0', 'v0.28.1'],
  pin: '2.178.0',
  lastRun: { sha: 'abc', conclusion: 'success' },
  head: 'abc',
  ...over,
})

describe('a held release goes out once the app speaks its protocol', () => {
  test('held, and the app caught up: released', () => {
    expect(pending(held(), '2.178.0')).toMatchObject({ go: true })
    expect(pending(held(), '2.180.1')).toMatchObject({ go: true })
  })

  test('the app still behind: it keeps waiting, and says for what', () => {
    expect(pending(held(), '2.176.1')).toEqual({ repo: 'Jalez/kehikko-claude', go: false, why: 'still waits: needs protocol 2.178.0, the app speaks 2.176.1' })
  })

  test('already tagged: nothing to do', () => {
    expect(pending(held({ tags: ['v0.30.0'] }), '2.178.0')).toMatchObject({ go: false, why: '0.30.0 is already tagged (v0.30.0)' })
  })

  test('a red last run is not held: never re-run into red again', () => {
    expect(pending(held({ lastRun: { sha: 'abc', conclusion: 'failure' } }), '2.178.0')).toMatchObject({ go: false })
    expect(pending(held({ lastRun: { sha: 'abc', conclusion: null } }), '2.178.0')).toMatchObject({ go: false })
  })

  test('main moved on: that push has its own release run', () => {
    expect(pending(held({ head: 'def' }), '2.178.0')).toMatchObject({ go: false })
  })

  test('unreadable version or pin, or no run: left alone', () => {
    expect(pending(held({ version: null }), '2.178.0').go).toBe(false)
    expect(pending(held({ pin: null }), '2.178.0').go).toBe(false)
    expect(pending(held({ lastRun: null }), '2.178.0').go).toBe(false)
  })
})

describe('a release held for a missing token is never silent', () => {
  const ready = [{ repo: 'Jalez/kehikko-claude', go: true, why: '0.30.0 was held' }, { repo: 'Jalez/kehikko-vibe', go: true, why: '0.9.0 was held' }]

  test('no token and modules ready: one issue, counting them', () => {
    const said = heldIssue(ready, true, false)
    expect(said).toMatchObject({ kind: 'open', title: '2 module releases held: MODULE_RELEASE_TOKEN missing' })
    if (said.kind === 'open') expect(said.body).toContain('- Jalez/kehikko-claude: 0.30.0 was held')
    expect(heldIssue(ready.slice(0, 1), true, true)).toMatchObject({ kind: 'update', title: '1 module release held: MODULE_RELEASE_TOKEN missing' })
  })

  test('released with a token, or nothing ready: closed; nothing open: nothing', () => {
    expect(heldIssue(ready, false, true)).toEqual({ kind: 'close' })
    expect(heldIssue([], true, true)).toEqual({ kind: 'close' })
    expect(heldIssue([], true, false)).toEqual({ kind: 'nothing' })
  })
})
