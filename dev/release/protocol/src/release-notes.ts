/**
 * 2.170.0. The release-note format, said once for Kehikot and every module: what a person reads in What's new and
 * the Updates menu is, for each change, a HEADLINE of a few words they take in at a glance, grouped by its kind —
 * the longer explanation optional, shown only when they open that change. Design notes: docs/release-notes.md.
 *
 *     Kind: feature
 *
 *     #### New
 *
 *     - **Space runs chart.** Each space's runs, drawn over time, in its own tab.
 *
 *     #### Fixed
 *
 *     - **Held port on restart.**
 *
 * - Each change is a bullet that opens with its headline in bold: `**Space runs chart.**` — 2 to 4 words is the aim
 *   (`HEADLINE_WORDS`), more than 6 is refused. After it, optionally, the detail: one or two plain sentences.
 * - Its kind is the group heading it sits under — `#### Breaking`, `#### New`, `#### Fixed` (`NOTE_GROUPS`) — or,
 *   with no group headings, the file's `Kind:` line, which every bullet then shares.
 * - A module's `notes/<version>.md` holds 1 to 5 changes (`NOTE_CHANGES_MOST`); the app's notes gather many pull
 *   requests' and are not counted.
 * - The "For agents" section (`agent-changes.ts`) is not a change for people and is left out.
 *
 * Pure: `parseReleaseNote` reads a notes text into changes, `checkReleaseNote` says what is wrong with it, line by
 * line, and `kehikot-check-release-notes` (the bin) prints that for a notes file or a pull request's one line.
 *
 * This file imports nothing, so a release gate can fetch it and its bin and run them with no install: the gate runs
 * before a module's dependencies are installed (Jalez/kehikko-desktop's `notes-gate`).
 */

/** A change's kind, as the version follows it: breaking, a new feature, a fix. */
export type NoteKind = 'breaking' | 'feature' | 'fix'

/** The group headings, in the order a release lists them, and the kind each holds. */
export const NOTE_GROUPS: readonly { kind: NoteKind; heading: string }[] = [
  { kind: 'breaking', heading: 'Breaking' },
  { kind: 'feature', heading: 'New' },
  { kind: 'fix', heading: 'Fixed' },
]

/**
 * A headline's words: up to `aim` reads at a glance; up to `most` is allowed with a warning; more is refused. Four,
 * because a line of the Updates menu (about 40 characters at its narrowest) holds four short words whole, and the
 * person asked for "2-4 words optimal".
 */
export const HEADLINE_WORDS = { aim: 4, most: 6 } as const

/** How much a change's detail may say, in characters: two plain sentences. */
export const NOTE_DETAIL_MOST = 240

/** How many changes one module release may list. */
export const NOTE_CHANGES_MOST = 5

/** One change of a release, as a person is shown it. */
export interface NoteChange {
  kind: NoteKind | null
  /** The bold lead, without its closing full stop; null for a bullet written before this format. */
  headline: string | null
  /** What follows the headline, or the whole bullet for one with no headline; '' when there is none. */
  detail: string
  /** The bullet's line in the text, 1-based. */
  line: number
}

const GROUP = /^\s{0,3}#{1,6}\s+(breaking|new|fixed)\s*#*\s*$/i
/* The "For agents" section (`agent-changes.ts`), as a heading or a `For agents:` label: not a change for people. */
const FOR_AGENTS_START = /^\s{0,3}(?:#{1,6}\s+)?(?:\*\*|__)?for agents(?:\*\*|__)?\s*:?/i
const ANY_HEADING = /^\s{0,3}#{1,6}\s+/
const KIND_LINE = /^\s*[`*_]*kind[`*_]*\s*:\s*[`*_]*\s*(breaking|feature|fix|none)\b/i
const BULLET = /^\s{0,3}[-*+]\s+(.*)$/
const LEAD = /^(\*\*|__)(.+?)\1\s*(.*)$/

const kindOfHeading = (word: string): NoteKind => NOTE_GROUPS.find((one) => one.heading.toLowerCase() === word.toLowerCase())!.kind

/** A headline's words, as a person counts them. */
export const headlineWords = (headline: string): number => headline.split(/\s+/).filter((word) => /[\p{L}\p{N}]/u.test(word)).length

/** One bullet's text as headline and detail: `**Space runs chart.** Each space's…` → `Space runs chart`, `Each space's…`. */
export function splitChange(text: string): { headline: string | null; detail: string } {
  const lead = LEAD.exec(text.trim())
  if (!lead) return { headline: null, detail: text.trim() }
  const headline = lead[2]!.trim().replace(/[.:]$/, '').trim()
  const detail = lead[3]!.replace(/^[—–:-]\s*/, '').trim()
  return { headline: headline || null, detail }
}

/** The changes a notes text lists, in its order; a bullet indented under another continues it. */
export function parseReleaseNote(markdown: string): NoteChange[] {
  /* Comments blanked line for line, so every line keeps its number. */
  const lines = markdown.replace(/<!--[\s\S]*?-->/g, (comment) => comment.replace(/[^\n]/g, '')).replace(/\r\n?/g, '\n').split('\n')
  let fileKind: NoteKind | null = null
  let groupKind: NoteKind | null = null
  /* Whether the line before was a bullet or its continuation: an indented line after it continues it. */
  let continuing = false
  /* Inside "For agents", to the next heading that is not it, or the blank line after a `For agents:` label's lines. */
  let agents: 'heading' | 'label' | null = null
  const changes: NoteChange[] = []
  lines.forEach((raw, at) => {
    if (FOR_AGENTS_START.test(raw)) {
      agents = ANY_HEADING.test(raw) ? 'heading' : 'label'
      continuing = false
      return
    }
    if (agents === 'heading' && !ANY_HEADING.test(raw)) return
    if (agents === 'label' && raw.trim()) return
    agents = null
    const kind = KIND_LINE.exec(raw)
    const group = kind ? null : GROUP.exec(raw)
    const bullet = kind || group ? null : BULLET.exec(raw)
    const last = changes.at(-1)
    if (kind && !changes.length) {
      const word = kind[1]!.toLowerCase()
      fileKind = word === 'none' ? null : (word as NoteKind)
    } else if (group) groupKind = kindOfHeading(group[1]!)
    else if (ANY_HEADING.test(raw)) groupKind = null
    else if (bullet) changes.push({ kind: groupKind ?? fileKind, ...splitChange(bullet[1]!), line: at + 1 })
    else if (continuing && last && /^\s{2,}\S/.test(raw)) last.detail = `${last.detail} ${raw.trim()}`.trim()
    continuing = !!bullet || (continuing && /^\s{2,}\S/.test(raw))
  })
  return changes
}

/** What is wrong with a notes text, line by line, and what is only worth a second look. */
export interface NoteCheck {
  failures: { line: number; message: string }[]
  warnings: { line: number; message: string }[]
  changes: NoteChange[]
}

/**
 * The rules, over a notes text: at least one change, at most `most` (a module release's notes; `Infinity` for the
 * app's), each with a bold headline of at most `HEADLINE_WORDS.most` words (more than `.aim` warns), a kind, and
 * a detail of at most `NOTE_DETAIL_MOST` characters.
 */
export function checkReleaseNote(markdown: string, options: { most?: number } = {}): NoteCheck {
  const most = options.most ?? NOTE_CHANGES_MOST
  const changes = parseReleaseNote(markdown)
  const failures: NoteCheck['failures'] = []
  const warnings: NoteCheck['warnings'] = []
  if (!changes.length) failures.push({ line: 1, message: 'No changes: write each as a bullet that opens with a bold headline, `- **Space runs chart.** …`.' })
  if (changes.length > most) failures.push({ line: changes[most]!.line, message: `${changes.length} changes: a release lists at most ${most}. Keep what a person notices.` })
  for (const change of changes) failures.push(...changeFailures(change).map((message) => ({ line: change.line, message })))
  for (const change of changes) {
    const words = change.headline ? headlineWords(change.headline) : 0
    if (words > HEADLINE_WORDS.aim && words <= HEADLINE_WORDS.most) {
      warnings.push({ line: change.line, message: `"${change.headline}" is ${words} words; ${HEADLINE_WORDS.aim} or fewer reads at a glance.` })
    }
    const hint = kindHint(change)
    if (hint) warnings.push({ line: change.line, message: hint })
  }
  return { failures, warnings, changes }
}

/* Words that say a person can do or see something they could not before. */
const READS_NEW = /\b(can now|now can|now lets|now offers|adds?|added|introduc\w*)\b/i

/**
 * A fix whose words say something new: likely a feature filed as a fix, which the version (a patch instead of a
 * minor) and the release page (under Fixed instead of New) then get wrong. A warning: only the author knows.
 */
export function kindHint(change: Pick<NoteChange, 'kind' | 'headline' | 'detail'>): string | null {
  if (change.kind !== 'fix') return null
  const said = `${change.headline ?? ''} ${change.detail}`
  const words = READS_NEW.exec(said)
  return words ? `Filed as a fix, but it says "${words[0]}": if a person can now do or see something new, it is \`Kind: feature\` (a minor version, listed under New).` : null
}

/** A version: `[major, minor, patch]`. */
export type Version = readonly [number, number, number]

/** `1.2.3` or `v1.2.3`, else null. */
export function parseVersion(text: string): Version | null {
  const match = /^v?(\d+)\.(\d+)\.(\d+)$/.exec(text.trim())
  return match ? [Number(match[1]), Number(match[2]), Number(match[3])] : null
}

export const versionText = (v: Version): string => `${v[0]}.${v[1]}.${v[2]}`

/**
 * The version a change asks for after `v`: semver, the one rule every Kehikot release follows (the app, the
 * protocol, every module), and every gate that picks or checks a version uses this function.
 *
 *   while 0.x: breaking or feature → minor (0.7.100 → 0.8.0); fix → patch
 *   from 1.0:  breaking → major; feature → minor; fix → patch
 *
 * `none` is not a release and asks for no version.
 */
export function bumpFor(v: Version, kind: NoteKind): Version {
  if (v[0] === 0) return kind === 'fix' ? [0, v[1], v[2] + 1] : [0, v[1] + 1, 0]
  if (kind === 'breaking') return [v[0] + 1, 0, 0]
  if (kind === 'feature') return [v[0], v[1] + 1, 0]
  return [v[0], v[1], v[2] + 1]
}

/** The rule above, in words, for messages. */
export const SEMVER_RULE = 'while 0.x: breaking or feature → minor, fix → patch; from 1.0: breaking → major, feature → minor, fix → patch'

/** The largest of several kinds (`breaking` > `feature` > `fix`): the one a release of them all bumps for. Null for none. */
export function largestKind(kinds: readonly NoteKind[]): NoteKind | null {
  const order: readonly NoteKind[] = ['fix', 'feature', 'breaking']
  const best = Math.max(-1, ...kinds.map((kind) => order.indexOf(kind)))
  return best < 0 ? null : order[best]!
}

/** Whether `to` is exactly the version `kind` asks for after `from`: null when it is, else what to say. */
export function checkVersion(from: string, to: string, kind: NoteKind): string | null {
  const before = parseVersion(from)
  const after = parseVersion(to)
  if (!before || !after) return `"${!before ? from : to}" is not a version (X.Y.Z).`
  const want = versionText(bumpFor(before, kind))
  return versionText(after) === want ? null : `Kind: ${kind}, so after ${versionText(before)} the version is ${want}, not ${versionText(after)} (${SEMVER_RULE}).`
}

/** What is wrong with one change. */
export function changeFailures(change: Pick<NoteChange, 'kind' | 'headline' | 'detail'>): string[] {
  const out: string[] = []
  if (!change.headline) out.push('No headline: open the change with a few words in bold, `**Space runs chart.**`, then the detail if any.')
  else if (headlineWords(change.headline) > HEADLINE_WORDS.most) {
    out.push(`"${change.headline}" is ${headlineWords(change.headline)} words: a headline is ${HEADLINE_WORDS.aim} at most (${HEADLINE_WORDS.most} at the very most). Move the rest into the detail after it.`)
  }
  if (!change.kind) out.push('No kind: put the change under `#### New`, `#### Fixed` or `#### Breaking`, or give the file a `Kind:` line.')
  if (change.detail.length > NOTE_DETAIL_MOST) out.push(`The detail is ${change.detail.length} characters: say it in ${NOTE_DETAIL_MOST} or fewer — one or two plain sentences.`)
  return out
}

/** A pull request's one release-note line, checked as a change of the kind its `Kind:` line gives. */
export function checkNoteLine(line: string, kind: NoteKind): string[] {
  const text = line.replace(/^\s*[-*+]\s+/, '')
  return changeFailures({ kind, ...splitChange(text) })
}
