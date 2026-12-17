/**
 * Does this module call the shared public-text workflow? Its ci.yml does not run when a description is edited, so
 * without a caller a path that an edit brings in is seen only at the next push.
 *
 *   bun public-text-caller.ts <checkout>
 *
 * Judged by what a job `uses`, read as YAML: not by a file's name, nor a comment that says it. Prints one warning with
 * the file to add, or a line that all is well. Exits 1, saying nothing, when it cannot tell.
 */
import { readdirSync, readFileSync } from 'node:fs'
import { join } from 'node:path'

const SHARED = 'Jalez/kehikko-desktop/.github/workflows/public-text.yml'
const FILE = '.github/workflows/public-text.yml'

/** What to paste. kehikko-module-template has the same file. */
export const CALLER = `name: public-text
on:
  pull_request:
    types: [opened, edited, synchronize, reopened]
permissions:
  contents: read
jobs:
  public-text:
    uses: ${SHARED}@main
`

export function calls(workflow: unknown): boolean {
  const jobs = (workflow as { jobs?: unknown } | null)?.jobs
  if (!jobs || typeof jobs !== 'object') return false
  return Object.values(jobs).some((job) => {
    const uses = (job as { uses?: unknown } | null)?.uses
    return typeof uses === 'string' && uses.toLowerCase().startsWith(`${SHARED.toLowerCase()}@`)
  })
}

function found(checkout: string): boolean | 'unknown' {
  const folder = join(checkout, '.github/workflows')
  let unread = false
  for (const entry of readdirSync(folder, { withFileTypes: true })) {
    /* A file only: a link may lead out of the checkout. */
    if (!entry.isFile() || !/\.ya?ml$/i.test(entry.name)) continue
    try {
      if (calls(Bun.YAML.parse(readFileSync(join(folder, entry.name), 'utf8')))) return true
    } catch {
      unread = true
    }
  }
  return unread ? 'unknown' : false
}

if (import.meta.main) {
  let has: boolean | 'unknown' = 'unknown'
  try {
    has = found(process.argv[2] ?? '')
  } catch {}
  if (has === 'unknown') process.exit(1)
  if (has) console.log('An edited description is checked too: this repository calls the shared public-text workflow.')
  else {
    const says = `An edited description is not checked for paths of somebody's computer here. Add ${FILE}, copied from https://github.com/Jalez/kehikko-module-template/blob/main/${FILE}, or paste this:\n\n${CALLER}`
    console.log(`::warning title=${FILE} is missing::${says.trimEnd().replaceAll('%', '%25').replaceAll('\r', '%0D').replaceAll('\n', '%0A')}`)
  }
}
