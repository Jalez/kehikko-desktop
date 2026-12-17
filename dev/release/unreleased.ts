/**
 * Which modules have something merged that no release carries, and why. Read-only: it asks GitHub and prints,
 * and starts, opens and edits nothing (`release-held.ts --dry-run` keeps its issue, so it is not this).
 *
 *   bun dev/release/unreleased.ts                  # every module on the app's list (Jalez/kehikko's modules.json)
 *   bun dev/release/unreleased.ts owner/repo …     # and these
 *
 * Reads with GH_TOKEN or GITHUB_TOKEN, else the `gh` login. Exit 0 when everything was read, whatever it found;
 * 1 when something was not, since "all released" would then be a guess.
 *
 * The reasons for a version that is ahead are `pending`'s, the same judgement that releases a held module. Two more
 * are this file's: a tag with no release published for it, and commits merged with no new version.
 */
import { latestTag, parseVersion } from './lib'
import { appProtocol, type Get, githubGet, HOST_REPO } from './protocol-order'
import { type ModuleState, NO_RUN, pending, readModule } from './release-held'

export interface Shipped {
  /** The tag of the newest published release, or null for none. */
  release: string | null
  /** How many commits main is past that release; null when it could not be compared. */
  ahead: number | null
}

export interface Unreleased extends Shipped {
  repo: string
  main: string | null
  why: string
}

/** Why main is newer than what is released, or null when it is not. */
export function judge(m: ModuleState, shipped: Shipped, appProtocolVersion: string): Unreleased | null {
  const said = (why: string): Unreleased => ({ repo: m.repo, main: m.version, ...shipped, why })
  const tagged = latestTag(m.tags)
  const verdict = pending(m, appProtocolVersion)
  if (!m.version || !parseVersion(m.version)) return said(verdict.why)
  if (verdict.go) return said(`${verdict.why}: release-held-modules starts it within the hour`)
  if (verdict.why === NO_RUN) return said(`${m.version} is not released: release.yml has never run on main, so nothing there starts it by itself`)
  if (!tagged || !verdict.why.includes('already tagged')) return said(verdict.why)
  if (shipped.release !== tagged.tag) return said(`${tagged.tag} is tagged, but no release is published for it`)
  if (shipped.ahead === null) return said(`could not compare main with ${shipped.release}`)
  if (shipped.ahead > 0) return said(`${shipped.ahead} commit${shipped.ahead === 1 ? '' : 's'} since the release, with no new version: nothing releases them until one is set`)
  return null
}

/** The repositories on the app's list of modules, and the ones named, once each. */
export async function listed(get: Get, named: readonly string[] = []): Promise<string[]> {
  const list = JSON.parse(await get(`repos/${HOST_REPO}/contents/modules.json?ref=main`, true)) as { modules: { repo: string }[] }
  return [...new Set([...list.modules.map((one) => one.repo), ...named])].sort()
}

const missing = (error: unknown): boolean => /answered 404\b/.test((error as Error).message)

export async function readShipped(repo: string, head: string, get: Get): Promise<Shipped> {
  let release: string
  try {
    release = (JSON.parse(await get(`repos/${repo}/releases/latest`)) as { tag_name: string }).tag_name
  } catch (error) {
    if (missing(error)) return { release: null, ahead: null }
    throw error
  }
  try {
    return { release, ahead: (JSON.parse(await get(`repos/${repo}/compare/${release}...${head}`)) as { ahead_by: number }).ahead_by }
  } catch (error) {
    if (missing(error)) return { release, ahead: null }
    throw error
  }
}

export function table(found: readonly Unreleased[], read: number, app: string, protocol: string, unread: readonly string[]): string {
  const speaks = `The newest app (v${app}) speaks protocol ${protocol}.`
  const count = found.length === 0 ? `${read} modules read, all released.` : `${found.length} of ${read} modules ${found.length === 1 ? 'has a main newer than its release' : 'have a main newer than their release'}.`
  return [
    `${count} ${speaks}`,
    ...found.map((one) => `  ${one.repo}  main ${one.main ?? '?'}, released ${one.release ?? 'never'}  ${one.why}`),
    ...(unread.length ? [`Not read: ${unread.length}`, ...unread.map((line) => `  ${line}`)] : []),
  ].join('\n')
}

if (import.meta.main) {
  const gh = () => Bun.spawnSync(['gh', 'auth', 'token'], { stdout: 'pipe', stderr: 'ignore' }).stdout.toString().trim()
  const get = githubGet(process.env.GH_TOKEN || process.env.GITHUB_TOKEN || gh() || undefined)
  const app = await appProtocol(get)
  if (!app.ok) {
    console.error(`Not checked: ${app.why}.`)
    process.exit(1)
  }
  const { release, protocol } = app.app
  const repos = await listed(get, process.argv.slice(2))
  const unread: string[] = []
  const answers = await Promise.all(
    repos.map(async (repo) => {
      try {
        const state = await readModule(repo, get)
        if (!state) throw new Error('main could not be read')
        return { found: judge(state, await readShipped(repo, state.head, get), protocol) }
      } catch (error) {
        unread.push(`${repo}: ${(error as Error).message}`)
        return null
      }
    }),
  )
  const read = answers.filter((one) => one !== null)
  console.log(table(read.flatMap((one) => one.found ?? []), read.length, release, protocol, unread.sort()))
  process.exit(unread.length ? 1 : 0)
}
