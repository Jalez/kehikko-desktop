import { describe, expect, test } from 'bun:test'

import { planApp } from './app-plan'
import { collectNotes, type MergedPr } from './lib'
import { checkReleaseNote } from './protocol/src/release-notes.ts'
import type { ModuleState } from './release-held'

const pr = (number: number, body: string): MergedPr => ({ repo: 'Jalez/kehikko', number, title: `change ${number}`, url: '', body, mergeCommit: 'c', mergedAt: '2026-12-17T00:00:00Z' })
const none = collectNotes([pr(991, '## Release note\nKind: none'), pr(183, '## Release note\nKind: none')])
const fix = collectNotes([pr(991, '## Release note\nKind: none'), pr(992, '## Release note\nKind: fix\n**Quieter at rest.** Less work.')])

const held = (name: string, version: string, over: Partial<ModuleState> = {}): ModuleState => ({
  repo: `Jalez/kehikko-${name}`,
  version,
  tags: ['v0.1.0'],
  pin: '2.190.0',
  lastRun: { sha: 'abc', conclusion: 'success' },
  head: 'abc',
  ...over,
})
const waiting = [held('checklist', '2.22.0'), held('try', '0.7.0')]
const moved = { from: '2.189.0', to: '2.190.0' }

describe('a host protocol pin newer than the last app is a reason to release', () => {
  test('a range with only the pin in it releases, for the modules held for it', () => {
    const plan = planApp({ version: [0, 22, 0], collected: none, protocol: moved, modules: waiting })
    expect(plan.next).toEqual([0, 22, 1])
    expect(plan.change).toBe('fix')
    expect(plan.notes).toBe('#### Fixed\n\n- **Held updates released.** 2 module updates were waiting for this version of Kehikot. Each appears in the Updates menu once it is out.\n')
    expect(plan.freed.map((one) => one.repo)).toEqual(['Jalez/kehikko-checklist', 'Jalez/kehikko-try'])
  })

  test('one held module is said as one', () => {
    expect(planApp({ version: [0, 22, 0], collected: none, protocol: moved, modules: waiting.slice(0, 1) }).notes).toContain('1 module update was waiting for this version of Kehikot. It appears')
  })

  test('nothing held yet: the pin alone still releases', () => {
    const plan = planApp({ version: [0, 22, 0], collected: none, protocol: moved, modules: [] })
    expect(plan.next).toEqual([0, 22, 1])
    expect(plan.notes).toContain('**Ready for newer modules.**')
  })

  test('its lines pass the release-note check', () => {
    for (const modules of [waiting, waiting.slice(0, 1), []]) {
      const said = checkReleaseNote(planApp({ version: [0, 22, 0], collected: none, protocol: moved, modules }).notes ?? '')
      expect({ failures: said.failures, warnings: said.warnings }).toEqual({ failures: [], warnings: [] })
    }
  })

  test('with other notes: the held line joins them, and the generic one is left out', () => {
    const both = planApp({ version: [0, 22, 0], collected: fix, protocol: moved, modules: waiting }).notes
    expect(both).toContain('**Quieter at rest.**')
    expect(both).toContain('2 module updates')
    expect(planApp({ version: [0, 22, 0], collected: fix, protocol: moved, modules: [] }).notes).toBe('#### Fixed\n\n- **Quieter at rest.** Less work.\n')
  })

  test('only modules this app frees count: not one the last app spoke for, one still ahead, or one that is red', () => {
    const modules = [...waiting, held('a', '0.2.0', { pin: '2.189.0' }), held('b', '0.2.0', { pin: '2.191.0' }), held('c', '0.2.0', { lastRun: { sha: 'abc', conclusion: 'failure' } })]
    expect(planApp({ version: [0, 22, 0], collected: none, protocol: moved, modules }).freed).toHaveLength(2)
  })
})

describe('no newer pin, no release of its own', () => {
  test('the same or an older pin, even with a module waiting: nothing, so an app never releases twice for one pin', () => {
    for (const protocol of [{ from: '2.190.0', to: '2.190.0' }, { from: '2.190.0', to: '2.189.0' }]) {
      expect(planApp({ version: [0, 22, 1], collected: none, protocol, modules: waiting })).toMatchObject({ next: null, notes: null, freed: [] })
    }
  })

  test('a pin that cannot be read: the notes alone decide', () => {
    expect(planApp({ version: [0, 22, 0], collected: none, protocol: null, modules: [] }).next).toBeNull()
    expect(planApp({ version: [0, 22, 0], collected: fix, protocol: null, modules: [] }).next).toEqual([0, 22, 1])
  })
})
