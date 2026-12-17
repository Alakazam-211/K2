// The parity harness's address: one loopback address throughout (where the port is probed, where vite listens and
// where the browser goes), and a port of this run's own.
//   1. In a compute job, a free port in the job's own range (K2_JOB_PORT_BASE, K2_JOB_PORT_COUNT), tried from a place
//      set by this process so two runs in one job don't start on the same one. The whole range taken is an error:
//      never a port that is known to be busy.
//   2. Otherwise a port the system says is free now; 5199 only if none can be asked for (vite's --strictPort then
//      fails loudly if it is taken).
// The server is never reused (playwright.config.ts): a port that is busy is somebody else's, maybe another
// checkout's, and its pages would be tested in place of this one's.
import { execFileSync } from 'child_process'

export const PARITY_HOST = '127.0.0.1'

const PROBE = `const net = require('net'); const [host, from, count, start] = [process.argv[1], ...process.argv.slice(2).map(Number)]
const order = count > 0 ? Array.from({ length: count }, (_, i) => from + ((start + i) % count)) : [0]
const next = (i) => { if (i >= order.length) return process.exit(3)
  const s = net.createServer(); s.once('error', () => next(i + 1))
  s.listen(order[i], host, () => { process.stdout.write(String(s.address().port)); s.close() }) }
next(0)`

/** A port free on PARITY_HOST now: among `count` from `from` (starting at `start`), or any (count 0). Null if none. */
export function freePort(from = 0, count = 0, start = 0): number | null {
  try {
    const out = execFileSync(process.execPath, ['-e', PROBE, PARITY_HOST, String(from), String(count), String(start)], { encoding: 'utf8', timeout: 5000 })
    const port = Number(out.trim())
    return Number.isInteger(port) && port > 0 ? port : null
  } catch {
    return null
  }
}

/** This run's port (see the top of this file). Throws when a job's whole range is taken. */
export function pickPort(env: NodeJS.ProcessEnv = process.env, pid = process.pid): number {
  const base = Number(env.K2_JOB_PORT_BASE)
  if (Number.isInteger(base) && base > 0) {
    const count = Math.max(1, Number(env.K2_JOB_PORT_COUNT) || 1)
    const port = freePort(base, count, pid % count)
    if (port === null) throw new Error(`parity: no free port on ${PARITY_HOST} in this job's range ${base}–${base + count - 1}`)
    return port
  }
  return freePort() ?? 5199
}
