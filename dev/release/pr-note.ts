/**
 * Read the `## Release note` section of a pull request description and check
 * what the app's release page will carry for it. Used by the
 * `release-note` action on every host and app pull request, with the same
 * parser the automatic release collects notes with (`parsePrNote`).
 *
 * In a workflow the description is the event file's, and it is never printed: a
 * step's inputs and environment are in its log, and the log is public and keeps
 * what is later edited out of a description. By hand, BODY is the description:
 *
 *   BODY="$(gh pr view 12 --json body --jq .body)" bun dev/release/pr-note.ts --out note.md
 *
 * Exits 1 when the section is missing or empty, or does not start with its kind
 * (`Kind: breaking | feature | fix | none`), the kind the app's version follows.
 * With --out, writes the note as the bullet(s) it becomes (an empty file for
 * `none`).
 */
import { readFileSync, writeFileSync } from 'node:fs'

import { KIND_HELP, parsePrNote } from './lib'

const i = process.argv.indexOf('--out')
const out = i >= 0 ? process.argv[i + 1] : undefined

/** The description, '' for none. Undefined when the event cannot be read or is no pull request. */
function description(): string | undefined {
  if (process.env.BODY !== undefined) return process.env.BODY
  try {
    const { pull_request: pull } = JSON.parse(readFileSync(process.env.GITHUB_EVENT_PATH ?? '', 'utf8')) as { pull_request?: { body?: string | null } }
    return pull && (pull.body ?? '')
  } catch {
    /* Not why: the error may quote the file. */
    return undefined
  }
}

const body = description()
if (body === undefined) {
  console.log('::error::The description of this pull request could not be read from the event.')
  process.exit(1)
}
const note = parsePrNote(body)

if (note.kind === 'missing') {
  console.log('::error::The description has no "## Release note" section, or it is empty. Start it with its kind (`Kind: breaking`, `Kind: feature`, `Kind: fix` or `Kind: none`), then one line on what a person using Kehikot notices (**Headline of 2-4 words.** One plain sentence.).')
  process.exit(1)
}
if (note.kind === 'invalid') {
  console.log(`::error::The "## Release note" section: ${note.reason}`)
  process.exit(1)
}
if (!note.declared) {
  const example = note.kind === 'none' ? 'replace `none` with `Kind: none`' : 'put `Kind: fix` (or `feature`, `breaking`) on the line above the note'
  console.log(`::error::The "## Release note" section does not say its kind, which the app's version follows (semver). ${KIND_HELP} Here: ${example}.`)
  process.exit(1)
}
const text = note.kind === 'none' ? '' : note.lines.map((line) => `- ${line}`).join('\n') + '\n'
/* The file the gate checks says its kind, which the headline check holds each change to (notes-gate.sh). */
if (out) writeFileSync(out, note.kind === 'none' ? '' : `Kind: ${note.change}\n\n${text}`)
console.log(note.kind === 'none' ? 'Release note: Kind: none (this change is not mentioned on the release page, and releases nothing by itself).' : `Release note: Kind: ${note.change}, ${note.lines.length} line(s).`)
