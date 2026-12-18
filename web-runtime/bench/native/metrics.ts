// Isolated clicks, keys and wheels each flip the texture's top-left marker.
// The continuous wheel phase starts after the isolated samples.
import { median } from '../../bench'
export function metrics(log: string, samples: number) {
  const traces = [...log.matchAll(/^native-trace (\d+) (\w+) *(\d*)/gm)]
    .map(([, us, kind, value]) => ({ ms: Number(us) / 1000, kind, value }))
  const moved: number[] = []
  const times: Record<string, number[]> = { click: [], key: [], wheel: [] }
  let pending: {ms:number, kind:string} | undefined
  let pixel = ''
  let start = 0, end = 0, wheels = 0
  for (const {ms, kind, value} of traces) {
    if (kind === 'frame') {
      if (value === pixel) continue
      pixel = value
      if (pending) times[pending.kind].push(ms - pending.ms)
      pending = undefined
      if (start) moved.push(ms)
    } else if (kind === 'wheel' && ++wheels > samples) {
      start ||= ms
      end = ms
    } else {
      if (pending) throw new Error('No texture change after ' + pending.kind)
      pending = {ms,kind}
    }
  }
  for (const [kind,list] of Object.entries(times)) {
    if (list.length !== samples) throw new Error('Missing input samples for ' + kind + ': ' + JSON.stringify(list))
  }
  if (!(end > start)) throw new Error('Missing wheel interval')
  const points = [start, ...moved.filter(t => t <= end), end]
  return {
    clickMs: median(times.click), keyMs: median(times.key), wheelMs: median(times.wheel),
    movedFps: 1000 * (points.length - 2) / (end - start),
    worstGapMs: Math.max(...points.slice(1).map((t,i) => t - points[i])),
  }
}
