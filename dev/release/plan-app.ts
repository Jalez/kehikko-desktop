/**
 * Plan the next automatic app release: what has been merged since the latest
 * release, and what its notes say. Reads GitHub through `gh api` (GH_TOKEN),
 * writes nothing there. `.github/workflows/auto-release.yml` runs it; anyone can
 * run it locally to see what the next release would be:
 *
 *   GH_TOKEN=$(gh auth token) bun dev/release/plan-app.ts
 *
 * `--from vX.Y.Z` plans from an older release instead of the latest (dry runs
 * only: the version it names is then not the real next one).
 *
 * The version follows semver from the LARGEST kind among the notes (each PR's
 * `Kind:` line; a note merged before kinds counts as a fix): while 0.x, a
 * breaking change or a feature is the next minor and a fix the next patch; from
 * 1.0, breaking → major, feature → minor, fix → patch (`bump` in lib.ts, the
 * protocol's `bumpFor`).
 *
 * A host protocol pin newer than the latest app's is released too, as a fix, with
 * no note merged: modules are held for it (`app-plan.ts`).
 *
 * Writes `notes/<version>.md` into --notes-dir (default: a temp dir) when there
 * is something to release, prints a summary, and, under GitHub Actions, sets
 * the step outputs `release`, `reason`, `version`, `tag`, `host_sha` and
 * `notes_file`. Exits 1 when a person has to look (a release stuck as a draft,
 * a host `main` that moved backwards); exits 0 with `release=false` when there is
 * simply nothing to release yet.
 */
import { appendFileSync, mkdirSync, mkdtempSync, readFileSync, writeFileSync } from 'node:fs'
import { tmpdir } from 'node:os'
import { join } from 'node:path'

import { newerProtocol, planApp, type ProtocolMove } from './app-plan'
import { baseline, collectNotes, type MergedPr, prsInRange, type ReleaseInfo, versionText } from './lib'
import { githubGet, hostProtocol } from './protocol-order'
import { type ModuleState, moduleRepos, readModule } from './release-held'
import { type AutoRun, type Job, releaseRuns, type RunsApi } from './release-runs'

const ROOT = join(import.meta.dir, '..', '..')
const DESKTOP = process.env.DESKTOP_REPO || process.env.GITHUB_REPOSITORY || 'Jalez/kehikko-desktop'
const HOST = process.env.HOST_REPO || 'Jalez/kehikko'

function arg(name: string): string | undefined {
  const i = process.argv.indexOf(`--${name}`)
  return i >= 0 ? process.argv[i + 1] : undefined
}

async function gh(args: string[]): Promise<string> {
  const child = Bun.spawn(['gh', 'api', ...args], { stdout: 'pipe', stderr: 'pipe' })
  const [out, err, code] = await Promise.all([new Response(child.stdout).text(), new Response(child.stderr).text(), child.exited])
  if (code !== 0) throw new Error(`gh api ${args.filter((a) => !a.startsWith('query=')).join(' ')} failed: ${err.trim()}`)
  return out
}

const lines = (text: string) => text.split('\n').map((line) => line.trim()).filter(Boolean)

async function sh(cmd: string[]): Promise<string> {
  const child = Bun.spawn(cmd, { cwd: ROOT, stdout: 'pipe', stderr: 'pipe' })
  const [out, code] = await Promise.all([new Response(child.stdout).text(), child.exited])
  return code === 0 ? out.trim() : ''
}

async function compare(repo: string, base: string, head: string): Promise<{ status: string; commits: Set<string>; since: string }> {
  const first = JSON.parse(await gh([`repos/${repo}/compare/${base}...${head}?per_page=1`, '--jq', '{status, total: .total_commits, date: .merge_base_commit.commit.committer.date}'])) as { status: string; total: number; date: string }
  if (first.status === 'identical' || first.total === 0) return { status: first.status, commits: new Set(), since: first.date }
  const commits = new Set(lines(await gh(['--paginate', `repos/${repo}/compare/${base}...${head}?per_page=100`, '--jq', '.commits[].sha'])))
  return { status: first.status, commits, since: first.date }
}

/**
 * The runs of a workflow that have not ended. One request, not one per status: a run that changes its status in between
 * would be missed.
 */
const activeRuns = async (workflow: string) =>
  lines(await gh([`repos/${DESKTOP}/actions/workflows/${workflow}/runs?per_page=100`, '--jq', '.workflow_runs[] | select(.status != "completed") | {id, event, status} | @json'])).map((line) => JSON.parse(line) as AutoRun)

const runsApi: RunsApi = {
  releaseYml: async () => (await activeRuns('release.yml')).length,
  autoRelease: () => activeRuns('auto-release.yml'),
  jobs: async (run) => lines(await gh([`repos/${DESKTOP}/actions/runs/${run}/jobs?per_page=100`, '--jq', '.jobs[] | {name, status, conclusion} | @json'])).map((line) => JSON.parse(line) as Job),
}

const SEARCH = `query($q: String!, $endCursor: String) {
  search(query: $q, type: ISSUE, first: 100, after: $endCursor) {
    pageInfo { hasNextPage endCursor }
    nodes { ... on PullRequest { number title url body mergedAt mergeCommit { oid } } }
  }
}`

/** Merged pull requests into main since a day before `since` (the range check below is exact; the date only narrows the search). */
async function mergedPrs(repo: string, since: string): Promise<MergedPr[]> {
  const day = new Date(new Date(since).getTime() - 86_400_000).toISOString().slice(0, 10)
  const q = `repo:${repo} is:pr is:merged base:main merged:>=${day}`
  const out = await gh(['graphql', '--paginate', '-f', `query=${SEARCH}`, '-f', `q=${q}`, '--jq', '.data.search.nodes[] | @json'])
  return lines(out).map((line) => {
    const pr = JSON.parse(line) as { number: number; title: string; url: string; body: string | null; mergedAt: string; mergeCommit: { oid: string } | null }
    return { repo, number: pr.number, title: pr.title, url: pr.url, body: pr.body, mergedAt: pr.mergedAt, mergeCommit: pr.mergeCommit?.oid ?? null }
  })
}

/**
 * The protocol the latest app speaks and the one the next would, and, when that is newer, the modules as they
 * are now. Nothing here stops a plan: what cannot be read is said in `warnings`, and the rest decides.
 */
async function readProtocol(fromSha: string, toSha: string): Promise<{ move: ProtocolMove | null; modules: ModuleState[]; warnings: string[] }> {
  const get = githubGet(process.env.GH_TOKEN ?? process.env.GITHUB_TOKEN)
  const [from, to] = await Promise.all([hostProtocol(get, HOST, fromSha), hostProtocol(get, HOST, toSha)])
  if (!from.ok || !to.ok) return { move: null, modules: [], warnings: [from, to].flatMap((one) => (one.ok ? [] : [`Protocol pin not compared: ${one.why}.`])) }
  const move = { from: from.version, to: to.version }
  if (!newerProtocol(move)) return { move, modules: [], warnings: [] }
  const modules: ModuleState[] = []
  const warnings: string[] = []
  try {
    for (const repo of await moduleRepos(get)) {
      try {
        const state = await readModule(repo, get)
        if (state) modules.push(state)
      } catch (error) {
        warnings.push(`${repo} not read: ${(error as Error).message}.`)
      }
    }
  } catch (error) {
    warnings.push(`Held modules not read: ${(error as Error).message}.`)
  }
  return { move, modules, warnings }
}

function output(values: Record<string, string>) {
  const file = process.env.GITHUB_OUTPUT
  if (!file) return
  for (const [key, value] of Object.entries(values)) {
    if (value.includes('\n')) appendFileSync(file, `${key}<<KEHIKOT_PLAN_END\n${value}\nKEHIKOT_PLAN_END\n`)
    else appendFileSync(file, `${key}=${value}\n`)
  }
}

function summary(text: string) {
  console.log(text)
  if (process.env.GITHUB_STEP_SUMMARY) appendFileSync(process.env.GITHUB_STEP_SUMMARY, `${text}\n`)
}

async function main() {
  const desktopSha = process.env.DESKTOP_SHA || process.env.GITHUB_SHA || (await sh(['git', 'rev-parse', 'HEAD']))
  const hostRef = (process.env.HOST_REF || readFileSync(join(ROOT, 'host.ref'), 'utf8')).trim()

  const tags = lines(await gh(['--paginate', `repos/${DESKTOP}/git/matching-refs/tags/v`, '--jq', '.[].ref']))
  // --from vX.Y.Z plans as if that were the latest release: a dry run's way to
  // see the notes a range would get. The workflow passes it only in a dry run.
  const from = arg('from') || process.env.PLAN_FROM || ''
  // The runs before the releases: one that publishes in between is then seen as published, not as a draft nobody builds.
  const runs = from ? 'none' : await releaseRuns(runsApi, Number(process.env.GITHUB_RUN_ID))
  const releases = lines(await gh([`repos/${DESKTOP}/releases?per_page=30`, '--jq', '.[] | {tag: .tag_name, draft, body} | @json'])).map((line) => JSON.parse(line) as ReleaseInfo)
  const base = baseline({ tags: from ? [from] : tags, releases, runs, hostRepo: HOST, desktopRepo: DESKTOP })

  if (!base.ok) {
    summary(`## No release\n\n${base.reason}`)
    output({ release: 'false', reason: base.reason })
    process.exit(base.wait ? 0 : 1)
  }

  const hostSha = /^[0-9a-f]{40}$/.test(hostRef) ? hostRef : (await gh([`repos/${HOST}/commits/${hostRef}`, '--jq', '.sha'])).trim()
  const host = await compare(HOST, base.hostSha, hostSha)
  if (host.status !== 'ahead' && host.status !== 'identical') {
    const reason = `${HOST}@${hostRef} (${hostSha.slice(0, 7)}) is ${host.status} of ${base.hostSha.slice(0, 7)}, the commit ${base.tag} was built from; a release only moves the host forward.`
    summary(`## No release\n\n${reason}`)
    output({ release: 'false', reason })
    process.exit(1)
  }
  const desktop = await compare(DESKTOP, base.tag, desktopSha)

  const prs = [
    ...(host.commits.size ? prsInRange(await mergedPrs(HOST, host.since), host.commits) : []),
    ...(desktop.commits.size ? prsInRange(await mergedPrs(DESKTOP, desktop.since), desktop.commits) : []),
  ]
  const collected = collectNotes(prs)
  const protocol = await readProtocol(base.hostSha, hostSha)
  for (const warning of protocol.warnings) console.log(`::warning::${warning}`)
  const { next, change, notes, freed } = planApp({ version: base.version, collected, protocol: protocol.move, modules: protocol.modules })
  const pinMoved = newerProtocol(protocol.move) ? `protocol ${protocol.move.from} → ${protocol.move.to}` : ''
  const version = next ? versionText(next) : ''
  const tag = `v${version}`
  const say = (pr: MergedPr) => `${pr.repo}#${pr.number} ${pr.title}`

  const report = [
    `## Next app release: ${next ? `${tag} (${change}, the largest kind)` : 'none'}`,
    '',
    `- Latest release: ${base.tag}, built from ${HOST}@${base.hostSha.slice(0, 7)}`,
    `- Host now: ${HOST}@${hostSha.slice(0, 7)} (${hostRef}), ${host.commits.size} commit(s) ahead`,
    `- App now: ${DESKTOP}@${desktopSha.slice(0, 7)}, ${desktop.commits.size} commit(s) since ${base.tag}`,
    `- Host protocol pin: ${protocol.move ? pinMoved || `${protocol.move.to} (${base.tag} speaks ${protocol.move.from})` : 'not read'}${pinMoved ? `, a reason to release by itself; ${freed.length} held module(s) wait for it` : ''}`,
    ...freed.map((one) => `  - ${one.repo}: ${one.why}`),
    `- Merged pull requests: ${prs.length} (${collected.notes.length} with a note, ${collected.none.length} \`none\`, ${collected.missing.length} without a Release note section)`,
    ...collected.notes.map(({ pr, change: kind, declared, lines: said }) => `  - ${kind}${declared ? '' : ' (no Kind line, counted as a fix)'}: ${say(pr)}: ${said.join(' / ')}`),
    ...collected.none.map((pr) => `  - none: ${say(pr)}`),
    ...collected.missing.map((pr) => `  - no section (skipped): ${say(pr)}`),
  ]

  if (!next || notes === null) {
    const reason = prs.length ? `None of the ${prs.length} merged pull request(s) has a release note.` : `Nothing merged since ${base.tag}.`
    summary([...report, '', reason].join('\n'))
    output({ release: 'false', reason, host_sha: hostSha })
    return
  }

  const dir = arg('notes-dir') || mkdtempSync(join(tmpdir(), 'kehikot-notes-'))
  mkdirSync(dir, { recursive: true })
  const file = join(dir, `${version}.md`)
  writeFileSync(file, notes)
  summary([...report, '', `### notes/${version}.md`, '', '```markdown', notes.trimEnd(), '```'].join('\n'))
  output({ release: 'true', reason: `${collected.notes.length} merged pull request(s) with a release note; the largest kind is ${change}${pinMoved ? `; ${pinMoved}, ${freed.length} held module(s)` : ''}.`, version, tag, host_sha: hostSha, notes_file: file })
}

await main()
