// Run from the built, clean Browser checkout. No browser is started by the checks.
import { mkdtempSync, writeFileSync, linkSync, unlinkSync, existsSync } from 'node:fs'
import { tmpdir } from 'node:os'
import { join, resolve } from 'node:path'
import { strict as assert } from 'node:assert'
import { createInterface } from 'node:readline'
import { Readable } from 'node:stream'

const [out, ...parents] = Bun.argv.slice(2)
assert(out && parents.length, 'usage: bun b1-fixture.ts OUTPUT.json PARENT_ORIGIN [ANCESTOR_ORIGIN ...]')
for (const origin of parents) assert(/^(tauri:\/\/localhost|https?:\/\/(?:127\.0\.0\.1|localhost|tauri\.localhost)(?::\d{1,5})?)$/.test(origin), 'expected exact shell or loopback origin')
const cwd = process.cwd()
const file = resolve(out)
assert(!existsSync(file), 'choose an unused private output path')
assert(existsSync('dist/.kehikot-built'), 'run bun run build in the Browser checkout first')
const { mintLaunchSecret, ticketIn, withFrameCode } = await import(Bun.resolveSync('kehikot-module-protocol/serve', cwd))
const scratch = mkdtempSync(join(tmpdir(), 'b1-ci-'))
const secret = mintLaunchSecret()
const child = Bun.spawn([process.execPath, 'serve.ts'], {
  cwd, stdin: 'ignore', stdout: 'pipe', stderr: 'ignore',
  env: {
    PATH: process.env.PATH, HOME: scratch, TMPDIR: scratch, TMP: scratch, TEMP: scratch,
    XDG_CONFIG_HOME: scratch, XDG_DATA_HOME: scratch, XDG_CACHE_HOME: scratch,
    PORT: '0', KEHIKOT_LAUNCH_SECRET: secret, KEHIKOT_ORIGINS: parents.join(' '),
    KEHIKOT_BROWSER_PROFILE: join(scratch, 'profile'), KEHIKOT_BROWSER_CACHE: join(scratch, 'cache'),
    KEHIKOT_BROWSER_HEADLESS: '1', KEHIKOT_MODULES_DIR: join(scratch, 'modules'),
    KEHIKOT_FRAME_DB: join(scratch, 'frame.sqlite'), KEHIKOT_LOGS_DIR: join(scratch, 'logs'),
  },
})
let stopping = false
function stop() {
  stopping = true
  if (child.exitCode === null) child.kill('SIGTERM')
}
process.once('SIGINT', stop)
process.once('SIGTERM', stop)
const lines = createInterface({ input: Readable.fromWeb(child.stdout as any) })
let published = false
const deadline = setTimeout(stop, 25000)
try {
  const app = await new Promise<string>((ok, fail) => {
    lines.on('line', line => {
      const match = /^kehikot\.browser serves its built page on (http:\/\/127\.0\.0\.1:\d+\/app) \([0-9a-f]+\)/.exec(line)
      if (match) ok(match[1]!)
    })
    child.exited.then(() => fail(Error('Browser module exited before ready. Check the build stamp and dependencies.')))
  })
  const origin = new URL(app).origin
  const mint = () => withFrameCode(app, secret, 'kehikot.browser')
  async function check(url: string, ticket: boolean) {
    const response = await fetch(url, { redirect: 'error', signal: AbortSignal.timeout(4000) })
    assert(response.ok, 'viewer response failed')
    const policy = response.headers.get('content-security-policy') ?? ''
    for (const parent of parents) assert(policy.split(/\s+/).includes(parent), 'parent origin not in frame-ancestors')
    const html = await response.text()
    assert(Boolean(ticketIn(html)) === ticket, 'unexpected ticket access')
    return html
  }
  await check(app, false)
  const probe = mint()
  const html = await check(probe, true)
  await check(probe, false)
  const assets = [...html.matchAll(/(?:src|href)="([^"]*assets\/[^"]+\.(?:js|css))"/g)]
  assert(assets.length >= 2, 'missing built assets')
  for (const [, path] of assets) {
    const url = new URL(path!, app)
    assert(url.origin === origin)
    const result = await fetch(url, { redirect: 'error', signal: AbortSignal.timeout(4000) })
    assert(result.ok && (await result.arrayBuffer()).byteLength > 0, 'asset unavailable')
  }
  clearTimeout(deadline)
  assert(!stopping, 'startup interrupted')
  const tmp = file + '.' + crypto.randomUUID()
  writeFileSync(tmp, JSON.stringify({ origin, viewerUrl: mint(), expiresAt: Date.now() + 60000 }), { flag: 'wx', mode: 0o600 })
  linkSync(tmp, file)
  published = true
  unlinkSync(tmp)
  console.log('B1 ready. Anonymous denial, single-use viewer ticket and built assets checked.')
  if (process.env.B1_HTTP_ONLY === '1') stop()
  const code = await child.exited
  if (!stopping || code !== 0) throw Error('Browser module stopped unexpectedly')
} finally {
  clearTimeout(deadline)
  stop()
  await child.exited
  lines.close()
  if (published && existsSync(file)) unlinkSync(file)
}
