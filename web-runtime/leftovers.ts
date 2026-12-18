// Chromium's helpers quit when the process that started them exits, not when CEF shuts down: whether any outlived
// the probe is asked after it has exited (the scenarios and the bench, both from the probe's `helperPids`).

/** The helpers of `pids` still running five seconds after the probe exited. */
export function leftAfter(pids: number[]): number[] {
  const alive = (pid: number) => Bun.spawnSync(['kill', '-0', String(pid)], { stderr: 'ignore' }).exitCode === 0
  const until = Date.now() + 5000
  while (pids.some(alive) && Date.now() < until) Bun.sleepSync(100)
  return pids.filter(alive)
}
