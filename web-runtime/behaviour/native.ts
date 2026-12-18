// The fixture is a checkout host the real shell adopts. Only CI launches it.
import { Bench } from '../bench/native/run'
import { join } from 'node:path'

export async function nativeScenario(app: string) {
  const output=process.env.NATIVE_RESULTS
  const bench=output ? new Bench() : undefined
  const result = Promise.withResolvers<Record<string, unknown>>()
  const server = Bun.serve({
    hostname: '127.0.0.1', port: 0,
    async fetch(req) {
      const path=new URL(req.url).pathname
      if(path==='/fixture.js') return bench ? new Response(Bun.file(join(import.meta.dir,'../bench/native/fixture.js'))) : new Response('')
      if(bench && path.startsWith('/bench/')){
        try { await bench.phase(path.slice(7)); return new Response('ok') }
        catch(e){ return new Response(String(e),{status:500}) }
      }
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
    stdout: 'pipe', stderr: 'inherit',
  })
  if (bench) bench.pid=shell.pid
  const lines=(async()=>{
    let tail=''
    for await(const chunk of shell.stdout.pipeThrough(new TextDecoderStream())){
      const rows=(tail+chunk).split('\n')
      tail=rows.pop()!
      for(const row of rows) bench?.line(row)
    }
  })()
  const timer = setTimeout(() => result.reject(new Error('Native shell timed out')), 90000)
  try {
    const report = await Promise.race([result.promise, shell.exited.then(code => { throw new Error('Shell exited ' + code) })])
    console.log('Native scenario',report)
    if (report.error) throw new Error(String(report.error))
    if (bench && output) bench.finish(output)
    return report
  } finally {
    clearTimeout(timer)
    server.stop(true)
    shell.kill()
    await shell.exited
    await lines
  }
}
