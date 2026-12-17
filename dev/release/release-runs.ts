/**
 * Is an app release being built right now? `plan-app.ts` asks when the latest tag has no published release: one that is
 * being built must wait, and one that nothing builds is for a person.
 *
 * A release is built by release.yml, in a run of its own (a tag pushed or re-run by hand) or called by auto-release.yml,
 * and then GitHub lists it only as a run of auto-release.yml. Most runs of auto-release.yml build nothing: they plan,
 * find nothing to release and stop, and a pull request's only plans. So those are judged by their jobs.
 */

export interface AutoRun {
  id: number
  event: string
  status: string
}

export interface Job {
  name: string
  status: string
  conclusion: string | null
}

/** What is read from GitHub; each throws when it cannot be read. */
export interface RunsApi {
  /** How many runs of release.yml itself have not ended. */
  releaseYml(): Promise<number>
  /** The runs of auto-release.yml that have not ended. */
  autoRelease(): Promise<AutoRun[]>
  jobs(run: number): Promise<Job[]>
}

/**
 * - `building`: a run is building a release, or has tagged one and is about to.
 * - `planning`: none is, but a run has not yet decided whether it will.
 * - `none`: no run is.
 * - `unread`: it could not be read, so nobody knows.
 */
export type ReleaseRuns = 'building' | 'planning' | 'none' | 'unread'

function judge(run: AutoRun, jobs: readonly Job[]): ReleaseRuns {
  const releases = jobs.filter((job) => job.name === 'tag' || job.name === 'build' || job.name.startsWith('build / '))
  if (releases.some((job) => job.conclusion !== 'skipped')) return 'building'
  if (releases.length) return 'none'
  /* A run can say `queued` again while its jobs wait for a runner, so only one with no job at all has not started. It
     waits behind another run and has tagged nothing: counted, a queue of them would hide a stuck release. */
  return jobs.length || run.status === 'in_progress' ? 'planning' : 'none'
}

/** `self` is the run that asks: the plan is a job of auto-release.yml too, and is not a build of anything. */
export async function releaseRuns(api: RunsApi, self: number): Promise<ReleaseRuns> {
  const unread = (): ReleaseRuns[] => ['unread']
  const [own, called] = await Promise.all([
    api.releaseYml().then((count): ReleaseRuns[] => [count > 0 ? 'building' : 'none'], unread),
    api
      .autoRelease()
      .then((runs) => Promise.all(runs.filter((run) => run.id !== self && run.event !== 'pull_request').map(async (run) => judge(run, await api.jobs(run.id)))))
      .catch(unread),
  ])
  const said = [...own, ...called]
  return (['building', 'unread', 'planning'] as const).find((one) => said.includes(one)) ?? 'none'
}
