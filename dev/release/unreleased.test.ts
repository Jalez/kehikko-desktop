import { describe, expect, test } from 'bun:test'

import type { Get } from './protocol-order'
import type { ModuleState } from './release-held'
import { judge, listed, readShipped, type Shipped, table } from './unreleased'

const module = (over: Partial<ModuleState> = {}): ModuleState => ({
  repo: 'Jalez/kehikko-claude',
  version: '0.30.0',
  tags: ['v0.30.0', 'v0.29.0'],
  pin: '2.178.0',
  lastRun: { sha: 'abc', conclusion: 'success' },
  head: 'abc',
  ...over,
})
const shipped = (over: Partial<Shipped> = {}): Shipped => ({ release: 'v0.30.0', ahead: 0, ...over })

describe('whether main is newer than what is released, and why', () => {
  test('released, and nothing merged since: not listed', () => {
    expect(judge(module(), shipped(), '2.178.0')).toBeNull()
  })

  test('a version ahead: the reasons release-held gives', () => {
    const waits = module({ tags: ['v0.29.0'] })
    expect(judge(waits, shipped({ release: 'v0.29.0', ahead: 3 }), '2.176.0')).toEqual({
      repo: 'Jalez/kehikko-claude', main: '0.30.0', release: 'v0.29.0', ahead: 3, why: 'still waits: needs protocol 2.178.0, the app speaks 2.176.0',
    })
    expect(judge(waits, shipped({ release: 'v0.29.0', ahead: 3 }), '2.178.0')?.why).toBe('0.30.0 (protocol 2.178.0) was held; the app now speaks 2.178.0: release-held-modules starts it within the hour')
    expect(judge({ ...waits, lastRun: { sha: 'abc', conclusion: 'failure' } }, shipped({ release: 'v0.29.0' }), '2.178.0')?.why).toContain('its last release run was failure')
  })

  test('a version ahead in a module whose release does not start from main', () => {
    expect(judge(module({ tags: ['v0.29.0'], lastRun: null }), shipped({ release: 'v0.29.0' }), '2.178.0')?.why).toBe('0.30.0 is not released: release.yml has never run on main, so nothing there starts it by itself')
  })

  test('tagged, and no release published for the tag', () => {
    expect(judge(module(), shipped({ release: 'v0.29.0' }), '2.178.0')?.why).toBe('v0.30.0 is tagged, but no release is published for it')
    expect(judge(module(), shipped({ release: null }), '2.178.0')?.why).toBe('v0.30.0 is tagged, but no release is published for it')
  })

  test('merged since the release, with no new version', () => {
    expect(judge(module(), shipped({ ahead: 2 }), '2.178.0')?.why).toBe('2 commits since the release, with no new version: nothing releases them until one is set')
    expect(judge(module(), shipped({ ahead: 1 }), '2.178.0')?.why).toStartWith('1 commit since')
  })

  test('what could not be read is listed as that, never left out as fine', () => {
    expect(judge(module(), shipped({ ahead: null }), '2.178.0')?.why).toBe('could not compare main with v0.30.0')
    expect(judge(module({ version: null }), shipped(), '2.178.0')?.why).toBe('main has no X.Y.Z version')
  })
})

describe('what it reads', () => {
  const get = (files: Record<string, unknown>): Get => async (path) => {
    if (!(path in files)) throw new Error(`GitHub answered 404 for ${path}`)
    return JSON.stringify(files[path])
  }

  test('the repositories on the app’s list, and those named, once each', async () => {
    const list = get({ 'repos/Jalez/kehikko/contents/modules.json?ref=main': { modules: [{ repo: 'Jalez/kehikko-b' }, { repo: 'Jalez/kehikko-a' }] } })
    expect(await listed(list, ['some/kehikko-c', 'Jalez/kehikko-a'])).toEqual(['Jalez/kehikko-a', 'Jalez/kehikko-b', 'some/kehikko-c'])
  })

  test('the newest release, and how far main is past it', async () => {
    const files = { 'repos/o/r/releases/latest': { tag_name: 'v1.0.0' }, 'repos/o/r/compare/v1.0.0...abc': { ahead_by: 4 } }
    expect(await readShipped('o/r', 'abc', get(files))).toEqual({ release: 'v1.0.0', ahead: 4 })
  })

  test('no release at all is null; a read that failed otherwise is thrown, not taken for none', async () => {
    expect(await readShipped('o/r', 'abc', get({}))).toEqual({ release: null, ahead: null })
    const limited: Get = async () => { throw new Error('GitHub answered 403 (rate limited) for x') }
    await expect(readShipped('o/r', 'abc', limited)).rejects.toThrow('rate limited')
  })
})

test('what it prints: the count first, then a line each', () => {
  expect(table([], 30, '0.22.2', '2.191.0', [])).toBe('30 modules read, all released. The newest app (v0.22.2) speaks protocol 2.191.0.')
  const said = table([{ repo: 'o/kehikko-x', main: '1.1.0', release: 'v1.0.0', ahead: 2, why: 'because' }], 30, '0.22.2', '2.191.0', ['o/kehikko-y: GitHub answered 500'])
  expect(said).toBe([
    '1 of 30 modules has a main newer than its release. The newest app (v0.22.2) speaks protocol 2.191.0.',
    '  o/kehikko-x  main 1.1.0, released v1.0.0  because',
    'Not read: 1',
    '  o/kehikko-y: GitHub answered 500',
  ].join('\n'))
})
