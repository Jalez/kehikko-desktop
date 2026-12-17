import { execFileSync } from 'node:child_process'
import { readFileSync } from 'node:fs'

/**
 * Our repositories are public, and so is the text of their pull requests. This finds a path that names a person's home
 * or another project's folder on their computer, by its shape, never by a list of names (the list would be the leak).
 * `public-text.sh` runs it, for `.github/actions/public-text`, on a pull request's title, description, commit messages
 * and added lines. Its log is public too: it says where a path is and never repeats it.
 */

/** A name as a folder has it. `<name>`, `$USER`, `*` and `…` are not one. */
const NAME = String.raw`([\p{L}\p{N}][\p{L}\p{N}._-]*)`
const HOMES = [
  /* macOS and Windows, anywhere in a line: no web address is spelled with this capital. */
  new RegExp(String.raw`[\\/]+Users[\\/]+${NAME}`, 'gu'),
  /* The same made into one folder name, as agents' programs keep a project's records. */
  new RegExp(String.raw`(?<![\p{L}\p{N}])-Users-([\p{L}\p{N}]+)`, 'gu'),
  /* Linux. Only where a path begins, with something below it: `/home/` is also a page of a site and a folder of an app. */
  new RegExp(String.raw`(?<![\p{L}\p{N}_.}…-])/home/${NAME}/`, 'gu'),
]
const PROJECTS = new RegExp(String.raw`(?:~|\$HOME|\$\{HOME\})/Projects/${NAME}`, 'gu')

/** Names an example or a build machine has, and no person. One letter is an example too. */
const NOBODY = new Set(['Shared', 'me', 'name', 'person', 'real', 'runner', 'someone', 'user', 'username', 'you'])

export function namesAPlace(line: string): boolean {
  const somebody = HOMES.some((home) => [...line.matchAll(home)].some(([, name]) => [...name!].length > 1 && !NOBODY.has(name!)))
  return somebody || [...line.matchAll(PROJECTS)].some(([, name]) => [...name!].length > 1 && !name!.startsWith('kehikko'))
}

export interface Added {
  path: string
  line: number
  text: string
}

export interface PublicText {
  title: string
  body: string | null
  commits: { sha: string; message: string }[]
  added: Added[]
}

/** Where such a path is, in words: the field and the line, never the text. */
export function check(text: PublicText): string[] {
  const lines = (what: string, all: string) => all.split(/\r\n|\r|\n/).flatMap((line, at) => (namesAPlace(line) ? [`${what}, line ${at + 1}`] : []))
  return [
    ...(namesAPlace(text.title) ? ['the title'] : []),
    ...lines('the description', text.body ?? ''),
    ...text.commits.flatMap(({ sha, message }) => lines(`the message of commit ${sha.slice(0, 7)}`, message)),
    ...text.added
      .filter((one) => namesAPlace(one.text))
      .map(({ path, line }) => (namesAPlace(path) ? `an added line ${line} of a file whose name is such a path` : `the added line ${path}:${line}`)),
  ]
}

/** The lines a unified diff adds. Counted by its hunks, so an added line that looks like a header is a line. */
export function addedIn(diff: string): Added[] {
  const added: Added[] = []
  let path = ''
  let line = 0
  let removed = 0
  let left = 0
  for (const text of diff.split('\n')) {
    if (left > 0 && text.startsWith('+')) {
      added.push({ path, line: line++, text: text.slice(1) })
      left--
    } else if (removed > 0 && text.startsWith('-')) removed--
    else if (text.startsWith('+++ ')) path = text.slice(4).replace(/^b\//, '').replace(/\t$/, '')
    else {
      const hunk = /^@@ -\d+(?:,(\d+))? \+(\d+)(?:,(\d+))? @@/.exec(text)
      if (!hunk) continue
      removed = Number(hunk[1] ?? 1)
      line = Number(hunk[2])
      left = Number(hunk[3] ?? 1)
    }
  }
  return added
}

/** What the event file says of the pull request, with its commits and diff from the git here. Throws when it is none. */
function read(): PublicText {
  const pull = (JSON.parse(readFileSync(process.env.GITHUB_EVENT_PATH ?? '', 'utf8')) as { pull_request?: { title: string; body: string | null; base: { sha: string }; head: { sha: string } } }).pull_request
  if (!pull) throw new Error('This event is no pull request.')
  const { base, head } = pull
  for (const { sha } of [base, head]) if (!/^[0-9a-f]{40,64}$/.test(sha)) throw new Error('The event names no commit.')
  const git = (...args: string[]) => execFileSync('git', args, { encoding: 'utf8', maxBuffer: 1 << 28, stdio: ['ignore', 'pipe', 'ignore'] })
  const commits = git('log', '-z', '--format=%H%n%B', `${base.sha}..${head.sha}`)
    .split('\0')
    .filter((one) => one !== '')
    .map((one) => ({ sha: one.slice(0, one.indexOf('\n')), message: one.slice(one.indexOf('\n') + 1) }))
  const diff = git('diff', '--unified=0', '--no-color', '--no-ext-diff', '--no-textconv', '--src-prefix=a/', '--dst-prefix=b/', `${base.sha}...${head.sha}`)
  return { title: pull.title, body: pull.body, commits, added: addedIn(diff) }
}

if (import.meta.main) {
  let found: string[]
  try {
    found = check(read())
  } catch {
    /* Not why: the error of a failed read may quote what it read. */
    console.log('::error::The text of this pull request could not be read, so it was not checked.')
    process.exit(1)
  }
  for (const where of found) console.log(`::error::A path that names a person's home or another project's folder is in ${where.replaceAll('%', '%25')}.`)
  if (found.length) {
    console.log('This text is already public. Say the place in words ("the project folder", "an npm app"), or write <name> for the name. An edited description keeps its old text in its history.')
    process.exit(1)
  }
  console.log('No such path in the title, the description, the commit messages or the added lines.')
}
