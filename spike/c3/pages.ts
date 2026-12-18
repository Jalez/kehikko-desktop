// The Browser module's bench pages, each with the bench's timing script inlined first, as files the CEF spike
// serves: the same pages and the same in-page numbers as the bench takes from Chrome.
//
//   bun spike/c3/pages.ts <kehikko-browser checkout> <out dir>
import { mkdirSync, writeFileSync } from 'node:fs'
import { join, resolve } from 'node:path'

const [repo, out] = process.argv.slice(2).map((p) => resolve(p))
const { PAGES, REF_INIT } = await import(join(repo!, 'bench/smooth/pages.ts'))
mkdirSync(out!, { recursive: true })
for (const [path, html] of Object.entries(PAGES as Record<string, string>)) {
  writeFileSync(join(out!, `${path.slice(1)}.html`), html.replace(/<!doctype html>/i, (m) => `${m}<script>${REF_INIT}</script>`))
}
console.log(`wrote ${Object.keys(PAGES).length} pages to ${out}`)
