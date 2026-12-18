/**
 * `dev/make-update-key.sh`, the one-time maker of the update feed's signing key, run against a stand-in `gh` and
 * `minisign` on PATH: no real key is made and no real secret is set. What it must hold: the secret half reaches
 * `gh secret set` on stdin and nowhere else (not printed, not left on disk), the public half is printed, an existing
 * secret is kept unless `--replace`, and a missing tool or login stops it before anything is made.
 */
import { afterAll, expect, test } from 'bun:test'
import { spawnSync } from 'node:child_process'
import { chmodSync, existsSync, mkdirSync, mkdtempSync, readdirSync, readFileSync, rmSync, symlinkSync, writeFileSync } from 'node:fs'
import { tmpdir } from 'node:os'
import { join } from 'node:path'

const SCRIPT = join(import.meta.dir, 'make-update-key.sh')
const root = mkdtempSync(join(tmpdir(), 'make-update-key-'))
afterAll(() => rmSync(root, { recursive: true, force: true }))

/* The only programs the script and the stand-ins find: never the machine's own gh or minisign (/usr/bin/gh on CI). */
const TOOLS = join(root, 'tools')
mkdirSync(TOOLS)
for (const tool of ['mktemp', 'chmod', 'sed', 'grep', 'rm', 'cat', 'dirname', 'ls', 'cut']) {
  const found = Bun.which(tool, { PATH: '/usr/bin:/bin' })
  if (!found) throw new Error(`${tool} is not in /usr/bin or /bin`)
  symlinkSync(found, join(TOOLS, tool))
}
const BASH = Bun.which('bash', { PATH: '/bin:/usr/bin' })!

const SECRET = 'untrusted comment: minisign encrypted secret key\nRWRTY0Iy-THE-SECRET-HALF-NEVER-SHOWN\n'
const PUBLIC = 'RWQf6LRCGA9i53mlYecO4IzT51TGPpvWucNSCh1CBM0QTaLn73Y7GFO3'

interface Stand {
  /** `gh auth status` succeeds. */
  loggedIn?: boolean
  /** The secrets `gh secret list` names. */
  secrets?: string[]
  /** `gh secret set` fails. */
  setFails?: boolean
  /** Which tools are on PATH. */
  without?: 'gh' | 'minisign'
}

function run(args: string[], stand: Stand = {}) {
  const dir = mkdtempSync(join(root, 'run-'))
  const bin = join(dir, 'bin')
  const tmp = join(dir, 'tmp')
  mkdirSync(bin)
  mkdirSync(tmp)
  const log = join(dir, 'calls')
  const sent = join(dir, 'sent')
  if (stand.without !== 'gh') {
    writeFileSync(
      join(bin, 'gh'),
      `#!/bin/sh
echo "gh $*" >> '${log}'
case "$1 $2" in
  "auth status") exit ${stand.loggedIn === false ? 1 : 0} ;;
  "secret list") printf '%s\\n' ${(stand.secrets ?? []).map((one) => `'${one}'`).join(' ') || "''"} ;;
  "secret set") cat > '${sent}'; exit ${stand.setFails ? 1 : 0} ;;
  *) exit 3 ;;
esac
`,
    )
    chmodSync(join(bin, 'gh'), 0o755)
  }
  if (stand.without !== 'minisign') {
    /* As minisign -G -W -p <pub> -s <key> makes them: the folder they land in is kept for the test to look at. */
    writeFileSync(
      join(bin, 'minisign'),
      `#!/bin/sh
echo "minisign $*" >> '${log}'
pub=; key=
while [ $# -gt 0 ]; do case "$1" in -p) pub="$2"; shift ;; -s) key="$2"; shift ;; esac; shift; done
dirname "$key" > '${join(dir, 'keydir')}'
ls -ld "$(dirname "$key")" | cut -c1-10 > '${join(dir, 'keymode')}'
printf 'untrusted comment: minisign public key 539B4A97\\n${PUBLIC}\\n' > "$pub"
printf '${SECRET.replace(/\n/g, '\\n')}' > "$key"
echo "The secret key was saved as $key - Keep it secret!"
echo "${PUBLIC}"
`,
    )
    chmodSync(join(bin, 'minisign'), 0o755)
  }
  const ran = spawnSync(BASH, [SCRIPT, ...args], { encoding: 'utf8', env: { PATH: `${bin}:${TOOLS}`, HOME: dir, TMPDIR: tmp } })
  const read = (file: string) => (existsSync(join(dir, file)) ? readFileSync(join(dir, file), 'utf8') : null)
  return {
    code: ran.status,
    out: ran.stdout,
    said: ran.stdout + ran.stderr,
    calls: read('calls') ?? '',
    sent: read('sent'),
    keyMode: read('keymode')?.trim() ?? null,
    left: readdirSync(tmp),
  }
}

test('the secret half goes to the repository secret on stdin, and only the public half is printed', () => {
  const ran = run([])
  expect(ran.code).toBe(0)
  expect(ran.calls).toContain('gh secret set UPDATE_FEED_MINISIGN_KEY -R Jalez/kehikko')
  expect(ran.sent).toBe(SECRET)
  expect(ran.said).not.toContain('THE-SECRET-HALF')
  expect(ran.out).toContain(`\n${PUBLIC}\n`)
  expect(ran.out).toContain('UPDATE_FEED_PUBLIC_KEY')
  expect(ran.out).toContain('server/modules/updateFeed.ts')
})

test('the key pair is made with no password, in a folder only this user can open, and nothing is left behind', () => {
  const ran = run([])
  expect(ran.calls).toMatch(/minisign -G -W -p \S+ -s \S+/)
  expect(ran.keyMode).toBe('drwx------')
  expect(ran.left).toEqual([])
})

test('an existing secret is kept, and nothing is made, unless --replace', () => {
  const kept = run([], { secrets: ['OTHER', 'UPDATE_FEED_MINISIGN_KEY'] })
  expect(kept.code).toBe(1)
  expect(kept.said).toContain('already has UPDATE_FEED_MINISIGN_KEY')
  expect(kept.said).toContain('--replace')
  expect(kept.calls).not.toContain('minisign')
  expect(kept.sent).toBeNull()

  const replaced = run(['--replace'], { secrets: ['UPDATE_FEED_MINISIGN_KEY'] })
  expect(replaced.code).toBe(0)
  expect(replaced.sent).toBe(SECRET)
})

test('a secret that could not be set leaves no key behind and prints none', () => {
  const ran = run([], { setFails: true })
  expect(ran.code).toBe(1)
  expect(ran.said).toContain('could not set UPDATE_FEED_MINISIGN_KEY')
  expect(ran.said).not.toContain('THE-SECRET-HALF')
  expect(ran.out).not.toContain(PUBLIC)
  expect(ran.left).toEqual([])
})

test('a missing tool or login stops it before anything is made, saying what to do', () => {
  const noMinisign = run([], { without: 'minisign' })
  expect(noMinisign.code).toBe(1)
  expect(noMinisign.said).toContain('brew install minisign')
  expect(noMinisign.calls).not.toContain('secret')

  const noGh = run([], { without: 'gh' })
  expect(noGh.code).toBe(1)
  expect(noGh.said).toContain('brew install gh')

  const loggedOut = run([], { loggedIn: false })
  expect(loggedOut.code).toBe(1)
  expect(loggedOut.said).toContain('gh auth login')
  expect(loggedOut.calls).not.toContain('minisign')
})

test('an unknown argument is refused with the usage', () => {
  const ran = run(['--force'])
  expect(ran.code).toBe(2)
  expect(ran.said).toContain('usage: bash dev/make-update-key.sh [--replace]')
  expect(ran.calls).toBe('')
})
