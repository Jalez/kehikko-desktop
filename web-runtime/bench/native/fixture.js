// Runs in the host webview. All input goes through the public DevTools URL.
async function bench({send,evaluate,place,url}) {
  const phase = async label => {
    const result = await fetch('/bench/'+label)
    if (!result.ok) throw new Error(await result.text())
  }
  // The marker scrolls with the document so compositor scrolls are
  // observable even before the renderer receives the wheel event.
  await evaluate(`document.body.style="margin:0";
    document.body.innerHTML='<div style="height:60000px;background:repeating-linear-gradient(#eee 0 15px,#999 15px 30px)"></div><div id="mark" style="position:absolute;left:0;top:0;width:20px;height:60000px;background:repeating-linear-gradient(black,white 251px,black 502px)"></div>';
    window.flips=0;
    for(const name of ['mousedown','keydown']) addEventListener(name,()=>document.getElementById('mark').style.filter='invert('+(++flips%2)+')'); true`)
  await wait(800)
  await phase('idle')
  await wait(3000)
  await phase('endIdle')
  const mouse = (type,args) => send('Input.dispatchMouseEvent',{x:80,y:70,type,...args})
  const wheel = () => mouse('mouseWheel',{deltaX:0,deltaY:23})
  for (let i=0;i<7;i++) {
    await mouse('mousePressed',{button:'left',clickCount:1})
    await mouse('mouseReleased',{button:'left',clickCount:1})
    await wait(900)
    await send('Input.dispatchKeyEvent',{type:'keyDown',key:'a',code:'KeyA',windowsVirtualKeyCode:65})
    await send('Input.dispatchKeyEvent',{type:'keyUp',key:'a',code:'KeyA',windowsVirtualKeyCode:65})
    await wait(900)
    await wheel()
    await wait(900)
  }
  await phase('scroll')
  const start = performance.now()
  // Real pointer input continues while Chromium acknowledges prior events.
  const replies=[]
  for (let i=0;i<180;i++) {
    replies.push(wheel())
    await wait(Math.max(0,start+(i+1)*1000/60-performance.now()))
  }
  await Promise.all(replies)
  await phase('endScroll')
  await evaluate(`document.body.style='margin:0;background:repeating-linear-gradient(90deg,magenta 0 2px,cyan 2px 4px)';document.body.innerHTML='';true`)
  document.body.style='margin:0;background:#222'
  const card = document.createElement('div')
  card.style='position:absolute;left:32px;top:72px;width:320px;height:240px;border:8px solid lime;box-shadow:0 0 0 2000px #222'
  document.body.style.background='transparent'
  document.body.append(card)
  const menu = document.createElement('div')
  menu.style='position:absolute;top:100px;left:120px;width:80px;height:40px;background:yellow'
  card.append(menu)
  await wait(500)
  await phase('live')
  const img = new Image()
  img.src=url+'?move'
  await img.decode()
  img.style='width:100%;height:100%'
  card.replaceChildren(img)
  await new Promise(resolve=>requestAnimationFrame(()=>requestAnimationFrame(resolve)))
  await place(40,true)
  const moveStart=performance.now()
  let moving=true
  function move(t){
    card.style.transform='translateX('+Math.round(100+100*Math.sin((t-moveStart)/250))+'px)'
    if(moving) requestAnimationFrame(move)
  }
  requestAnimationFrame(move)
  await phase('move')
  moving=false
  card.replaceChildren()
  card.style.background='#222'
  await wait(300)
  await phase('hidden')
}
