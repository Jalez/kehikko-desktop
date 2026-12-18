import { expect,test } from 'bun:test'
import { metrics } from './metrics'

test('only changed pixels count, including the leading and trailing wheel gap', () => {
  const lines = ['0 frame 1','1000 click','1200 frame 1','2000 frame 2','3000 key','5000 frame 3',
    '6000 wheel','9000 frame 4','10000 wheel','20000 frame 5','21000 frame 5','30000 frame 6','60000 wheel']
  const trace = lines.map(x => 'native-trace ' + x).join('\n')
  expect(metrics(trace,1)).toEqual({clickMs:1,keyMs:2,wheelMs:3,movedFps:40,worstGapMs:30})
  expect(() => metrics(trace.replace('5000 frame 3','5000 frame 2'),1)).toThrow('No texture change')
})

test('batched pump and paint diagnostics leave the benchmark unchanged', () => {
  const trace = ['0 frame 1','1000 click','2000 frame 2','3000 key','5000 frame 3',
    '6000 wheel','9000 frame 4','10000 wheel','20000 frame 5','21000 frame 5','30000 wheel','60000 wheel']
    .map(x => 'native-trace ' + x).join('\n')
  const log = trace + '\nnative-events [[20500,"pump"],[20900,"paint"],[22000,"return"],[23000,"received"],[50000,"pump"]]'
  let gap: unknown
  expect(metrics(log,1,value => { gap=value })).toEqual(metrics(trace,1))
  expect(gap).toMatchObject({
    start:20,end:60,unchangedFrames:1,wheel:{count:1,maxGapMs:30},
    received:{count:1},pump:{count:2,maxGapMs:29.5},pumpReturn:{count:1},paint:{count:1},overflow:false,
  })
})
