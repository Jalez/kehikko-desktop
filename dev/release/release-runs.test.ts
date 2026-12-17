import { describe, expect, test } from 'bun:test'

import { type AutoRun, type Job, releaseRuns, type RunsApi } from './release-runs'

const SELF = 1
/** The jobs as GitHub lists them: a job whose needs are not done yet is not in the list. */
const DONE: Job[] = [{ name: 'mode', status: 'completed', conclusion: 'success' }, { name: 'plan', status: 'completed', conclusion: 'success' }]
const PLANNING: Job[] = [DONE[0], { name: 'plan', status: 'in_progress', conclusion: null }]
const NOTHING_TO_RELEASE: Job[] = [...DONE, { name: 'tag', status: 'completed', conclusion: 'skipped' }, { name: 'build', status: 'completed', conclusion: 'skipped' }]
const TAGGED: Job[] = [...DONE, { name: 'tag', status: 'completed', conclusion: 'success' }]
const BUILDING: Job[] = [...TAGGED, { name: 'build / draft', status: 'completed', conclusion: 'success' }, { name: 'build / build (x86_64-apple-darwin)', status: 'in_progress', conclusion: null }]

function api(auto: (AutoRun & { jobs: Job[] })[], own = 0): RunsApi & { asked: number[] } {
  const asked: number[] = []
  return {
    asked,
    releaseYml: async () => own,
    autoRelease: async () => auto.map(({ id, event, status }) => ({ id, event, status })),
    jobs: async (id) => {
      asked.push(id)
      return auto.find((run) => run.id === id)!.jobs
    },
  }
}
const run = (jobs: Job[], more: Partial<AutoRun> = {}) => ({ id: 2, event: 'workflow_dispatch', status: 'in_progress', jobs, ...more })
const planning = run(PLANNING, { id: SELF, event: 'schedule' })

describe('is a release being built', () => {
  test('release.yml running by itself builds one', async () => {
    expect(await releaseRuns(api([], 1), SELF)).toBe('building')
  })

  test('auto-release.yml building one in its own run does too', async () => {
    expect(await releaseRuns(api([planning, run(BUILDING)]), SELF)).toBe('building')
  })

  test('also between the tag and the build, and while its builds wait for a runner', async () => {
    expect(await releaseRuns(api([run(TAGGED)]), SELF)).toBe('building')
    expect(await releaseRuns(api([run(BUILDING, { status: 'queued' })]), SELF)).toBe('building')
  })

  test('no run at all: none', async () => {
    expect(await releaseRuns(api([]), SELF)).toBe('none')
  })

  test('the run that asks is no build', async () => {
    const own = api([planning])
    expect(await releaseRuns(own, SELF)).toBe('none')
    expect(own.asked).toEqual([])
  })

  test('a pull request only plans, whatever it is at', async () => {
    const pulls = api([run(PLANNING, { event: 'pull_request' })])
    expect(await releaseRuns(pulls, SELF)).toBe('none')
    expect(pulls.asked).toEqual([])
  })

  test('a run that had nothing to release is no build', async () => {
    expect(await releaseRuns(api([run(NOTHING_TO_RELEASE)]), SELF)).toBe('none')
  })

  test('a run that is still planning is said as one, not as a build', async () => {
    expect(await releaseRuns(api([run(PLANNING)]), SELF)).toBe('planning')
    expect(await releaseRuns(api([run([])]), SELF)).toBe('planning')
    expect(await releaseRuns(api([run(PLANNING), run(BUILDING, { id: 3 })]), SELF)).toBe('building')
  })

  test('a run that has not started hides nothing: it waits behind this one, and tagged nothing', async () => {
    for (const status of ['queued', 'pending', 'waiting']) expect(await releaseRuns(api([run([], { status })]), SELF)).toBe('none')
  })
})

describe('a list that could not be read', () => {
  const fails = async () => {
    throw new Error('HTTP 502')
  }
  test('is said as that, never as none', async () => {
    expect(await releaseRuns({ ...api([]), releaseYml: fails }, SELF)).toBe('unread')
    expect(await releaseRuns({ ...api([]), autoRelease: fails }, SELF)).toBe('unread')
    expect(await releaseRuns({ ...api([run(BUILDING)]), jobs: fails }, SELF)).toBe('unread')
  })

  test('unless another one already says a release is being built', async () => {
    expect(await releaseRuns({ ...api([], 1), autoRelease: fails }, SELF)).toBe('building')
    expect(await releaseRuns({ ...api([run(BUILDING)]), releaseYml: fails }, SELF)).toBe('building')
  })
})
