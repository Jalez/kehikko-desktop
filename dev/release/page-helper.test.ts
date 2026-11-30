import { expect, test } from 'bun:test'
import { readFileSync } from 'node:fs'
import { join } from 'node:path'

/**
 * The page helper (`kehikko-page/`) ships the way the host does: a second `externalBin`, built
 * before Tauri runs, in the release and in a local install. Tauri refuses to build when a named
 * binary is missing, so forgetting one of these places fails a release rather than a person.
 */
const root = join(import.meta.dir, '../..')
const read = (path: string) => readFileSync(join(root, path), 'utf8')

test('the bundle carries the host and the page helper, and nothing else', () => {
  const conf = JSON.parse(read('src-tauri/tauri.bundled.conf.json'))
  expect(conf.bundle.externalBin).toEqual(['binaries/kehikko-host', 'binaries/kehikko-page'])
})

test('a plain build needs neither of them', () => {
  expect(JSON.parse(read('src-tauri/tauri.conf.json')).bundle.externalBin).toBeUndefined()
})

test('the release builds it for its target before Tauri bundles and signs', () => {
  const release = read('.github/workflows/release.yml')
  const built = release.indexOf('bash dev/build-page.sh ${{ matrix.target }}')
  expect(built).toBeGreaterThan(0)
  expect(built).toBeLessThan(release.indexOf('tauri-apps/tauri-action@'))
})

test('a local install builds it wherever it uses the bundled configuration', () => {
  const install = read('dev/install.sh')
  expect(install.split('dev/build-page.sh').length - 1).toBe(install.split('--config src-tauri/tauri.bundled.conf.json').length - 1)
})

test('it is built from its lock file, to the name Tauri looks for, for the oldest macOS the app runs on', () => {
  const build = read('dev/build-page.sh')
  expect(build).toContain('--locked')
  expect(build).toContain('src-tauri/binaries/kehikko-page-$target')
  const oldest = JSON.parse(read('src-tauri/tauri.conf.json')).bundle.macOS.minimumSystemVersion
  expect(build).toContain(`MACOSX_DEPLOYMENT_TARGET:-${oldest}`)
})

test('the shell hands its path on under one name, the file name being the bundled one', () => {
  const host = read('src-tauri/src/host.rs')
  expect(host).toContain('pub const PAGE_HELPER: &str = "kehikko-page";')
  expect(host).toContain('pub const PAGE_HELPER_VAR: &str = "KEHIKKO_PAGE_HELPER";')
  expect(host.split('tell_page_helper(&mut cmd, page_helper());').length - 1).toBe(2)
})

test('its crate has no Tauri, no wry and no network client', () => {
  const lock = read('kehikko-page/Cargo.lock')
  for (const name of ['tauri', 'wry', 'tao', 'reqwest', 'hyper', 'tokio', 'url', 'rustls', 'openssl', 'curl', 'ureq', 'socket2', 'mio'])
    expect(lock).not.toContain(`name = "${name}"`)
})

test('every pull request runs its checks', () => {
  const checks = read('.github/workflows/release-scripts.yml')
  for (const step of ['cargo fmt --check', 'cargo clippy --locked --all-targets -- -D warnings', 'cargo test --locked', 'dev/build-page.sh'])
    expect(checks).toContain(step)
})
