// The fixture is a checkout host the real shell adopts. Only CI launches it.
import { join } from 'node:path'

export async function nativeScenario(app: string) {
  const result = Promise.withResolvers<Record<string, unknown>>()
  const server = Bun.serve({
    hostname: '127.0.0.1', port: 0,
    async fetch(req) {
      if (req.method === 'POST' && new URL(req.url).pathname === '/result') {
        result.resolve(await req.json())
        return new Response('ok')
      }
      return new Response(Bun.file(join(import.meta.dir, 'native.html')))
    },
  })
  const executable = join(app, 'Contents/MacOS/kehikko-desktop')
  const shell = Bun.spawn([executable], {
    env: { ...process.env, KEHIKKO_API_PORT: String(server.port! - 1) },
    stdout: 'inherit', stderr: 'inherit',
  })
  const timer = setTimeout(() => result.reject(new Error('Native shell timed out')), 60000)
  try {
    const report = await Promise.race([result.promise, shell.exited.then(code => { throw new Error('Shell exited ' + code) })])
    if (report.error) throw new Error(String(report.error))
    return report
  } finally {
    clearTimeout(timer)
    server.stop(true)
    shell.kill()
    await shell.exited
  }
}
