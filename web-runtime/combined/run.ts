import {join,resolve} from 'node:path'
import {mkdtempSync,existsSync} from 'node:fs'
import {tmpdir} from 'node:os'
const [app,browser,host]=Bun.argv.slice(2)
const dir=mkdtempSync(join(tmpdir(),'combined-'))
const config=join(dir,'private.json')
const result=Promise.withResolvers<void>()
let visited=false, received=false, viewer=''
const server=Bun.serve({
  hostname:'127.0.0.1',port:0,
  async fetch(req){
    const path=new URL(req.url).pathname
    if(path==='/viewer'){
      const value=viewer
      viewer=''
      return new Response(value,{headers:{'Cache-Control':'no-store'}})
    }
    if(path==='/result'){
      const report=await req.json()
      if(report.ok) result.resolve()
      else result.reject(Error('Combined check failed at '+report.error))
    }
    if(path==='/loaded') visited=true
    if(path==='/input') received=true
    if(path==='/visited'||path==='/received'){
      return new Response('',{status:(path==='/visited'?visited:received)?200:404})
    }
    if(path==='/h1.js')return new Response(Bun.file(join(host,'h1-harness.js')))
    if(path==='/'||path==='/site')return new Response(Bun.file(join(import.meta.dir,path==='/'?'page.html':'site.html')))
    return new Response('ok')
  }
})
const fixture=Bun.spawn([process.execPath,join(import.meta.dir,'b1-fixture.ts'),config,'http://127.0.0.1:'+server.port],
  {cwd:browser,stdout:'inherit',stderr:'inherit'})
let shell
const timeout=setTimeout(()=>result.reject(Error('Combined timeout')),65000)
try {
  for(let i=0;i<300&&!existsSync(config)&&fixture.exitCode===null;i++)await Bun.sleep(100)
  viewer=(await Bun.file(config).json()).viewerUrl
  shell=Bun.spawn([resolve(app,'Contents/MacOS/kehikko-desktop')],{stdout:'ignore',stderr:'ignore',
    env:{...process.env,KEHIKKO_API_PORT:String(server.port!-1),HOME:dir,TMPDIR:dir}})
  await Promise.race([result.promise,shell.exited.then(()=>{throw Error('Desktop exited')})])
  console.log('Combined H1/B1/D2 placement, navigation, input, snapshot, switching, cleanup and socket checks passed')
} finally {
  clearTimeout(timeout)
  server.stop(true)
  shell?.kill()
  fixture.kill()
  await Promise.all([fixture.exited,shell?.exited])
}
