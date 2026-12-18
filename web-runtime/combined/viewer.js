// Runs only in the isolated CI viewer. Never send credentials across frames.
(() => {
  const Base = WebSocket
  let ticket, frames = 0
  window.WebSocket = class extends Base {
    constructor(...args) {
      super(...args)
      if (new URL(this.url).pathname === '/stream') {
        this.addEventListener('message', e => { if (typeof e.data !== 'string') frames++ })
      }
    }
    send(data) {
      if (typeof data === 'string' && data.includes('"hello"')) {
        const hello = JSON.parse(data)
        if (hello.t === 'hello') ticket = hello.ticket
      }
      super.send(data)
    }
  }
  const rejected = key => new Promise(resolve => {
    const ws = new Base('ws://' + location.host + '/stream')
    ws.onopen = () => ws.send(JSON.stringify({t:'hello',ticket:key}))
    ws.onclose = e => resolve(e.code)
  })
  addEventListener('message', async event => {
    if (event.source !== parent || event.data !== 'exercise-native') return
    const box=document.querySelector('[data-testid=viewer][data-native=true]')
    if (!box || !ticket) return
    const r=box.getBoundingClientRect()
    // Synthetic events do not own an OS pointer capture.
    box.setPointerCapture=()=>{}
    for(const type of ['pointerdown','pointerup']) {
      box.dispatchEvent(new PointerEvent(type,{bubbles:true,clientX:r.x+45,clientY:r.y+45,
        pointerId:1,button:0,buttons:type==='pointerdown'?1:0}))
    }
    const area=box.querySelector('textarea')
    for(const type of ['keydown','keyup']) {
      area.dispatchEvent(new KeyboardEvent(type,{bubbles:true,key:'a',code:'KeyA',keyCode:65}))
    }
    for(const [type,data] of [['compositionstart',''],['compositionupdate','にほん'],['compositionend','日本']]) {
      area.dispatchEvent(new CompositionEvent(type,{bubbles:true,data}))
    }
    box.dispatchEvent(new WheelEvent('wheel',{bubbles:true,clientX:r.x+45,clientY:r.y+45,deltaY:30}))
    parent.postMessage({check:'viewer',anonymous:await rejected(''),second:await rejected(ticket),
      frames,transparent:getComputedStyle(box).backgroundColor==='rgba(0, 0, 0, 0)'},event.origin)
  })
})()
