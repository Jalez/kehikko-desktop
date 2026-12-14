/**
 * Held module releases, released. A module whose release ran while it pinned a
 * protocol newer than the newest app release was HELD (module-release.yml,
 * protocol-order.ts --mode hold): a green run, nothing tagged. Once an app that
 * speaks that protocol is out, this starts the module's release again
 * (`workflow_dispatch` on its release.yml, at main), which now tags and publishes.
 *
 *   bun release-held.ts            # dispatch every held module that can go now
 *   bun release-held.ts --dry-run  # say which, dispatch nothing
 *
 * A module is released again only when ALL of these hold, so a module that is
 * red for another reason (notes, tests) is never re-run into red again and again:
 *   - main's package.json version is newer than its newest vX.Y.Z tag,
 *   - its pin is within what the newest app release speaks,
 *   - the newest run of its release workflow on main was green and ran on
 *     main's head (a held run is green; a refused or failing one is not).
 *
 * GH_TOKEN reads the repositories and dispatches; dispatching needs a token with
 * Actions: write on the module repositories (MODULE_RELEASE_TOKEN in
 * release-held-modules.yml). `pending` is pure and tested in release-held.test.ts.
 */
import { compareVersions, latestTag, parseVersion, type Version } from './lib'
import { appProtocol, type Get, githubGet, parsePin, pinSpec, resolvePin } from './protocol-order'

export interface ModuleState {
  repo: string
  /** main's package.json version, or null when unreadable. */
  version: string | null
  tags: readonly string[]
  /** The protocol main pins, resolved to a version, or null when unreadable. */
  pin: string | null
  /** The newest run of release.yml on main: its head and conclusion. */
  lastRun: { sha: string; conclusion: string | null } | null
  /** main's head commit. */
  head: string
}

export type Verdict = { repo: string; go: boolean; why: string }

/** Whether a held module can be released now, against the protocol the newest app speaks. */
export function pending(m: ModuleState, appProtocolVersion: string): Verdict {
  const v = m.version ? parseVersion(m.version) : null
  if (!v) return { repo: m.repo, go: false, why: 'main has no X.Y.Z version' }
  const latest = latestTag(m.tags)
  if (latest && compareVersions(v, latest.version) <= 0) return { repo: m.repo, go: false, why: `${m.version} is already tagged (${latest.tag})` }
  const pin = m.pin ? parseVersion(m.pin) : null
  const app = parseVersion(appProtocolVersion) as Version
  if (!pin) return { repo: m.repo, go: false, why: 'its protocol pin cannot be read' }
  if (compareVersions(pin, app) > 0) return { repo: m.repo, go: false, why: `still waits: needs protocol ${m.pin}, the app speaks ${appProtocolVersion}` }
  if (!m.lastRun) return { repo: m.repo, go: false, why: 'no release run on main to resume' }
  if (m.lastRun.sha !== m.head) return { repo: m.repo, go: false, why: 'main moved since its last release run; that push runs its own release' }
  if (m.lastRun.conclusion !== 'success') return { repo: m.repo, go: false, why: `its last release run was ${m.lastRun.conclusion ?? 'not finished'}, not held: fix that first` }
  return { repo: m.repo, go: true, why: `${m.version} (protocol ${m.pin}) was held; the app now speaks ${appProtocolVersion}` }
}

async function readModule(repo: string, get: Get): Promise<ModuleState | null> {
  let head: string
  try {
    head = (JSON.parse(await get(`repos/${repo}/commits/main`)) as { sha: string }).sha
  } catch {
    return null
  }
  let pkg: string | null = null
  try {
    pkg = await get(`repos/${repo}/contents/package.json?ref=${head}`, true)
  } catch {}
  let version: string | null = null
  try {
    version = (JSON.parse(pkg ?? '') as { version?: string }).version ?? null
  } catch {}
  const spec = pinSpec(pkg)
  const resolved = spec === undefined ? null : await resolvePin(parsePin(spec), get)
  const tags = (JSON.parse(await get(`repos/${repo}/tags?per_page=100`)) as { name: string }[]).map((t) => t.name)
  let lastRun: ModuleState['lastRun'] = null
  try {
    const runs = JSON.parse(await get(`repos/${repo}/actions/workflows/release.yml/runs?branch=main&per_page=1`)) as { workflow_runs: { head_sha: string; conclusion: string | null }[] }
    const run = runs.workflow_runs[0]
    if (run) lastRun = { sha: run.head_sha, conclusion: run.conclusion }
  } catch {}
  return { repo, version, tags, pin: resolved?.ok ? resolved.version : null, lastRun, head }
}

if (import.meta.main) {
  const dry = process.argv.includes('--dry-run')
  const token = process.env.GH_TOKEN ?? process.env.GITHUB_TOKEN
  const get = githubGet(token)
  const app = await appProtocol(get)
  if (!app.ok) {
    console.log(`::warning::Held releases not checked: ${app.why}.`)
    process.exit(0)
  }
  const owner = process.env.MODULES_OWNER ?? 'Jalez'
  const repos = (JSON.parse(await get(`users/${owner}/repos?per_page=100&type=owner`)) as { full_name: string; name: string; archived: boolean }[])
    .filter((r) => r.name.startsWith('kehikko-') && !r.archived && r.name !== 'kehikko-desktop' && r.name !== 'kehikko-protocol' && r.name !== 'kehikko-module-template')
    .map((r) => r.full_name)
    .sort()
  let failed = 0
  for (const repo of repos) {
    const state = await readModule(repo, get)
    if (!state) continue
    const verdict = pending(state, app.app.protocol)
    if (!verdict.go) {
      if (state.version && !verdict.why.includes('already tagged')) console.log(`${repo}: ${verdict.why}`)
      continue
    }
    if (dry) {
      console.log(`${repo}: would release — ${verdict.why}`)
      continue
    }
    const response = await fetch(`https://api.github.com/repos/${repo}/actions/workflows/release.yml/dispatches`, {
      method: 'POST',
      headers: { accept: 'application/vnd.github+json', authorization: `Bearer ${token}`, 'user-agent': 'kehikot-release-held' },
      body: JSON.stringify({ ref: 'main' }),
    })
    if (response.ok) console.log(`::notice::${repo}: released again — ${verdict.why}`)
    else {
      failed++
      console.log(`::error::${repo}: could not start its release (${response.status}): ${verdict.why}`)
    }
  }
  process.exit(failed ? 1 : 0)
}
