import { contextSchema } from 'kehikot-module-protocol'
import { Conversation } from './src/host/conversation.ts'
import { nativeOnDemand as nativeFrame } from './src/host/nativeOnDemand.ts'

function local(value: string | URL) {
  const url = new URL(value)
  if (!['http:', 'https:'].includes(url.protocol) || !['127.0.0.1','localhost','[::1]'].includes(url.hostname)
    || url.username || url.password) throw new Error('Expected a loopback fixture URL')
  return url
}

/** Copy to H1 checkout root. Call once after body exists, with a fresh B1 frame URL. */
export function mountH1(viewerUrl: string | URL, container: HTMLElement = document.body, siteUrl?: string | URL) {
  const url = local(viewerUrl)
  if (url.origin === location.origin) throw new Error('Serve B1 on a separate loopback port')
  const context = contextSchema.parse({
    appearance: { background: 'none' }, addresses: [], selection: [],
    address: siteUrl ? { url: local(siteUrl).href, intent: 'show', at: new Date().toISOString() } : null,
  })
  const style = document.createElement('style')
  style.textContent = `
    html:has(.h1-viewer), body[data-native]:has(.h1-viewer) { background:transparent !important }
    body[data-native]:has(.h1-viewer)::before {
      content:''; position:fixed; inset:0; z-index:-1; pointer-events:none;
      background:var(--background, white); clip-path:var(--native-clip);
    }
    .h1-viewer { position:relative; isolation:isolate; overflow:hidden; width:100%; height:100% }
    body > .h1-viewer { position:fixed; inset:0 }
    .h1-viewer > iframe { display:block; width:100%; height:100%; border:0; background:transparent }
  `
  const wrapper = document.createElement('div')
  wrapper.className = 'h1-viewer'
  wrapper.dataset.frame = 'kehikot.browser'
  const frame = document.createElement('iframe')
  frame.title = 'B1 viewer'
  frame.setAttribute('sandbox','allow-scripts allow-same-origin')
  frame.src = url.href
  wrapper.append(frame)
  // H1 binds window.__TAURI_INTERNALS__.invoke and tracks this iframe's viewport.
  const native = nativeFrame(frame)
  const methods = ['view.native.open','view.native.place','view.native.close']
  let state: string | null = null
  let disposed = false
  const conversation = new Conversation(frame, 'kehikot.browser', url.origin, async (method, params) => {
    if (methods.includes(method)) return { ok: true, data: await native.request(method, params) }
    if (method === 'state.set' && typeof (params as any)?.state === 'string') {
      state = (params as {state:string}).state
      return { ok: true, data: { kept:true } }
    }
    return { ok:false, reason:'unknown-method', error:'Outside the B1 fixture' }
  }, {
    ready() { wrapper.dataset.status = 'ready' },
    silent() { wrapper.dataset.status = 'silent' },
    fault() { wrapper.dataset.status = 'fault' },
    height() {}, filters() {}, clearable() {}, refreshable() {}, header() {},
  })
  function load() {
    native.reset()
    wrapper.dataset.status = 'greeted'
    conversation.greet(context, state, [...methods,'state.set'])
  }
  function receive(event: MessageEvent) { conversation.receive(event) }
  function setVisible(shown: boolean) {
    wrapper.inert = !shown
    wrapper.style.visibility = shown ? 'visible' : 'hidden'
    conversation.sendVisible(shown)
  }
  function dispose() {
    if (disposed) return
    disposed = true
    frame.removeEventListener('load', load)
    window.removeEventListener('message', receive)
    window.removeEventListener('pagehide', dispose)
    conversation.close()
    native.reset()
    wrapper.remove()
    style.remove()
  }
  document.head.append(style)
  conversation.sendVisible(true)
  window.addEventListener('message', receive)
  window.addEventListener('pagehide', dispose)
  frame.addEventListener('load', load)
  container.append(wrapper)
  return { frame, wrapper, setVisible, dispose }
}
export default mountH1
