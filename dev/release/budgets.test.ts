import { describe, expect, test } from 'bun:test'
import { readFileSync } from 'node:fs'

import { check, loosened, measuredFrom, parseBudgets } from './budgets'

const B = { most: { 'aarch64.initMs': 400, 'x86_64.initMs': 600 }, least: { 'aarch64.fps': 50 } }

describe('a measure against its budget', () => {
  test('within passes, over fails, and only that scope is read', () => {
    const lines = check(B, 'aarch64', { initMs: 380, fps: 49 })
    expect(lines.map((l) => [l.key, l.ok])).toEqual([['aarch64.initMs', true], ['aarch64.fps', false]])
  })

  test('a budget nothing measured fails: a bench cannot drop a measure quietly', () => {
    expect(check(B, 'x86_64', {})).toEqual([{ key: 'x86_64.initMs', kind: 'most', budget: 600, measured: null, ok: false }])
  })

  test('measures come as key=value or as a JSON file of numbers', () => {
    expect(measuredFrom(['dmg=5', 'tar=7'])).toEqual({ dmg: 5, tar: 7 })
  })
})

describe('a budget only tightens', () => {
  test('lowering a most, raising a least or adding one passes', () => {
    expect(loosened(B, { most: { 'aarch64.initMs': 350, 'x86_64.initMs': 600, 'aarch64.new': 1 }, least: { 'aarch64.fps': 55 } })).toEqual([])
  })

  test('raising a most, lowering a least or removing one fails', () => {
    expect(loosened(B, { most: { 'aarch64.initMs': 401 }, least: { 'aarch64.fps': 49 } })).toEqual([
      { key: 'aarch64.initMs', kind: 'most', base: 400, now: 401 },
      { key: 'x86_64.initMs', kind: 'most', base: 600, now: null },
      { key: 'aarch64.fps', kind: 'least', base: 50, now: 49 },
    ])
  })
})

describe('the budget files', () => {
  test('parse, with every key <scope>.<measure>', () => {
    for (const file of ['size-budget.json', 'web-runtime/budgets.json']) {
      expect(() => parseBudgets(readFileSync(file, 'utf8'), file)).not.toThrow()
    }
    expect(() => parseBudgets('{"most":{"initMs":1}}', 'x')).toThrow('<scope>.<measure>')
  })
})
