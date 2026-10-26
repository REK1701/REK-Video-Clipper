// Scrub benchmark against a running app (control port FCPORT, default 9877): opens an item in the
// Source monitor, then moves the Source playhead like a scrub drag and reports how long frames take.
//   FCPORT=9877 node tools/scrub-bench.mjs <itemId> [stepSeconds] [steps] [intervalMs]
import net from 'node:net'
import fs from 'node:fs'
import path from 'node:path'
import { fileURLToPath } from 'node:url'

const here = path.dirname(fileURLToPath(import.meta.url))
const token = fs.readFileSync(path.join(here, '.token'), 'utf8').trim()
const port = Number(process.env.FCPORT || 9877)
const [item, stepS = '0.5', steps = '60', interval = '33'] = process.argv.slice(2)

function call(method, params = {}) {
  return new Promise((resolve, reject) => {
    const s = net.connect(port, '127.0.0.1')
    let buf = ''
    s.on('connect', () => s.write(JSON.stringify({ id: 1, token, method, params }) + '\n'))
    s.on('data', (d) => {
      buf += d
      const i = buf.indexOf('\n')
      if (i >= 0) {
        s.end()
        const r = JSON.parse(buf.slice(0, i))
        r.ok ? resolve(r.result) : reject(new Error(JSON.stringify(r)))
      }
    })
    s.on('error', reject)
  })
}
const exec = (command, params) => call('engine.execute', { command, params })
const sleep = (ms) => new Promise((r) => setTimeout(r, ms))

await exec('source.open', { item: Number(item) })
await sleep(1500)
const before = (await call('perf.stats')).frames
let t = 5
const t0 = Date.now()
for (let i = 0; i < Number(steps); i++) {
  await exec('source.setPlayhead', { seconds: t })
  t += Number(stepS)
  await sleep(Number(interval))
}
// wait for the last frame, and time how long the final position takes to appear
const tEnd = Date.now()
let settled = 0
for (let i = 0; i < 100; i++) {
  const s = (await call('perf.stats')).frames
  if (s.queued === 0) { settled = Date.now() - tEnd; break }
  await sleep(20)
}
const after = await call('perf.stats')
console.log(JSON.stringify({
  stepSeconds: Number(stepS), steps: Number(steps), intervalMs: Number(interval), totalMs: tEnd - t0, settleAfterLastMoveMs: settled,
  jobs: after.frames.jobs - before.jobs, cancelled: after.frames.cancelled - before.cancelled,
  decodeMs: after.frames.decodeMs, renderMs: after.frames.renderMs, hw: after.decode.hardware, seeks: after.decode.seeks, framesDecoded: after.decode.framesDecoded,
}, null, 1))
