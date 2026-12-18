// Isolated clicks, keys and wheels each flip the texture's top-left marker.
// The continuous wheel phase starts after the isolated samples.
import { median } from '../../bench'
export function metrics(log: string, samples: number, report?: (gap: ReturnType<typeof diagnose>) => void) {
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
  const gaps = points.slice(1).map((t,i) => t - points[i])
  const worstGapMs = Math.max(...gaps)
  if (report) {
    const i = gaps.indexOf(worstGapMs)
    report(diagnose(log, traces, points[i], points[i+1]))
  }
  return {
    clickMs: median(times.click), keyMs: median(times.key), wheelMs: median(times.wheel),
    movedFps: 1000 * (points.length - 2) / (end - start),
    worstGapMs,
  }
}

// Open interval excludes the changed pixels at its boundaries. Pump and
// paint stamps arrive in batches on the following wheel, in microseconds.
function diagnose(log: string, traces: {ms:number, kind:string}[], start:number, end:number) {
  const events = [...log.matchAll(/^native-events (.+)$/gm)]
    .flatMap(m => JSON.parse(m[1]) as [number,string][])
    .map(([us,kind]) => ({ms:us/1000,kind}))
  const inside = (ms:number) => start < ms && ms < end
  function cadence(rows: typeof traces, kind:string) {
    const times = rows.filter(t => t.kind === kind && inside(t.ms)).map(t => t.ms)
    const points = [start,...times,end]
    return {count:times.length, maxGapMs:Math.max(...points.slice(1).map((t,i) => t-points[i]))}
  }
  return {
    start, end, wheel:cadence(traces,'wheel'), unchangedFrames:cadence(traces,'frame').count,
    ...(events.length ? {
      received:cadence(events,'received'), pump:cadence(events,'pump'), pumpReturn:cadence(events,'return'), paint:cadence(events,'paint'),
      overflow:events.some(t => t.kind === 'overflow'),
    } : {}),
  }
}
