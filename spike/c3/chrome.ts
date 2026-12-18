// Chrome on the same runner, measured by the Browser module's bench itself (`measureChrome`), at 1x and 2x: the
// numbers the CEF spike is set against.
//
//   bun spike/c3/chrome.ts <kehikko-browser checkout> <out dir>
import { writeFileSync } from 'node:fs'
import { join, resolve } from 'node:path'

const [repo, out] = process.argv.slice(2).map((p) => resolve(p))
const { PAGES } = await import(join(repo!, 'bench/smooth/pages.ts'))
const { measureChrome } = await import(join(repo!, 'bench/smooth/chrome.ts'))
const server = Bun.serve({
  port: 0,
  fetch: (request) => {
    const html = (PAGES as Record<string, string>)[new URL(request.url).pathname]
    return html ? new Response(html, { headers: { 'content-type': 'text/html' } }) : new Response(null, { status: 204 })
  },
})
for (const scale of [1, 2]) {
  const r = await measureChrome(scale, (path: string) => `http://127.0.0.1:${server.port}${path}`)
  const png = String(r.png ?? '')
  if (png.startsWith('data:image/png;base64,')) writeFileSync(join(out!, `chrome-${scale}.png`), Buffer.from(png.split(',')[1]!, 'base64'))
  writeFileSync(join(out!, `chrome-${scale}.json`), JSON.stringify({ ...r, png: undefined, reference: undefined }, null, 2))
  console.log(`chrome ${scale}x measured`)
}
server.stop()
