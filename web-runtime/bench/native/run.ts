import { join } from 'node:path'
import { mkdtempSync, writeFileSync, copyFileSync } from 'node:fs'
import { tmpdir } from 'node:os'
import { processes, treeOf } from '../../bench'
import { metrics } from './metrics'

export class Bench {
  readonly dir = mkdtempSync(join(tmpdir(),'native-ci-'))
  readonly samples:Record<string,{time:number,cpu:number}> = {}
  pid = 0
  window = ''
  log = ''

  line(text:string) {
    if (text.startsWith('native-window ')) this.window = text.split(' ')[1].trim()
    if (text.startsWith('native-trace ') || text.startsWith('native-events ')) this.log += text+'\n'
  }

  run(...cmd:string[]) {
    const p=Bun.spawnSync(cmd,{cwd:this.dir,stderr:'pipe'})
    if (p.exitCode) throw new Error(cmd[0]+': '+p.stderr.toString().slice(-800))
    return p.stdout.toString()
  }

  async phase(label:string) {
    if (label==='live') {
      // The final page starts with opaque magenta (BGRA). A CDP reply
      // acknowledges JavaScript, not the presentation of its pixels.
      const deadline=performance.now()+5000
      while (!this.log.includes(' frame 4294902015\n')) {
        if (performance.now()>deadline) throw new Error('Stripe frame did not arrive')
        await Bun.sleep(20)
      }
      await Bun.sleep(200)
    }
    if (['idle','endIdle','scroll','endScroll'].includes(label)) {
      this.samples[label]={time:performance.now(),cpu:treeOf(this.pid,processes()).reduce((s,p)=>s+p.cpu,0)}
    } else if (['live','hidden','move'].includes(label)) {
      if (!this.window) throw new Error('No shell window number')
      for(let i=0;i<(label==='move'?5:1);i++){
        const name = label==='move' ? label+i : label
        this.run('/usr/sbin/screencapture','-x','-o','-l',this.window,name+'.png')
      }
    } else throw new Error('Unknown phase')
  }

  finish(out:string) {
    const cores = (start:string,end:string) => {
      const a=this.samples[start], b=this.samples[end]
      return 1000*(b.cpu-a.cpu)/(b.time-a.time)
    }
    writeFileSync(out.replace('.json','.log'),this.log)
    console.log('Initial texture changes',this.log.replace(/^native-events .*\n/gm,'').slice(0,2000))
    const cpu={idleCores:cores('idle','endIdle'),scrollCores:cores('scroll','endScroll')}
    console.log('CPU',cpu)
    const page=join(this.dir,'stripes.html')
    writeFileSync(page,'<!doctype html><style>html,body{margin:0;height:100%;background:repeating-linear-gradient(90deg,magenta 0 2px,cyan 2px 4px)}</style><body></body>')
    this.run('/Applications/Google Chrome.app/Contents/MacOS/Google Chrome','--headless','--no-first-run',
      '--user-data-dir='+join(this.dir,'profile'),'--window-size=1024,768','--virtual-time-budget=1000','--hide-scrollbars','--no-default-browser-check','--force-device-scale-factor=1','--screenshot=chrome.png','file://'+page)
    for (const name of ['chrome','live','move0','hidden']) {
      copyFileSync(join(this.dir,name+'.png'),out.replace('.json','-'+name+'.png'))
    }
    const visual=JSON.parse(this.run('python3',join(import.meta.dir,'pixels.py'),...Array.from({length:5},(_,i)=>'move'+i+'.png')))
    console.log('Visual measurements',visual)
    const times=metrics(this.log,7,gap => console.log('Worst scroll gap',gap))
    const result={...times,...cpu,...visual}
    console.log('Native measurements', result)
    writeFileSync(out,JSON.stringify(result,null,2))
  }
}
