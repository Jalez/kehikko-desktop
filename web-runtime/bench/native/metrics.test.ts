import { expect,test } from 'bun:test'
import { metrics } from './metrics'

test('only changed pixels count, including the leading and trailing wheel gap', () => {
  const lines = ['0 frame 1','1000 click','1200 frame 1','2000 frame 2','3000 key','5000 frame 3',
    '6000 wheel','9000 frame 4','10000 wheel','20000 frame 5','21000 frame 5','30000 frame 6','60000 wheel']
  const trace = lines.map(x => 'native-trace ' + x).join('\n')
  expect(metrics(trace,1)).toEqual({clickMs:1,keyMs:2,wheelMs:3,movedFps:40,worstGapMs:30})
  expect(() => metrics(trace.replace('5000 frame 3','5000 frame 2'),1)).toThrow('No texture change')
})
