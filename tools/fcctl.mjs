// Tiny client for FilmCraft's JSON-lines control channel.
//   node tools/fcctl.mjs <method> '<json params>'     e.g.  node tools/fcctl.mjs ui.inspect
// Needs FILMCRAFT_CONTROL_TOKEN (read from tools/.token) and the app started with --control 9876.
import net from 'node:net'
import fs from 'node:fs'
import path from 'node:path'
import { fileURLToPath } from 'node:url'

const here = path.dirname(fileURLToPath(import.meta.url))
const token = process.env.FILMCRAFT_CONTROL_TOKEN || fs.readFileSync(path.join(here, '.token'), 'utf8').trim()
const [method, paramsText] = process.argv.slice(2)
const params = paramsText ? JSON.parse(paramsText) : {}
const sock = net.connect(Number(process.env.FCPORT || 9876), '127.0.0.1')
let buf = ''
sock.on('connect', () => sock.write(JSON.stringify({ id: 1, token, method, params }) + '\n'))
sock.on('data', (d) => {
  buf += d
  const i = buf.indexOf('\n')
  if (i >= 0) {
    const r = JSON.parse(buf.slice(0, i))
    if (process.env.FCFILTER && Array.isArray(r.result)) {
      const re = new RegExp(process.env.FCFILTER, 'i')
      r.result = r.result.filter((x) => re.test(JSON.stringify(x)))
      console.log(r.result.map((x) => JSON.stringify(x)).join(String.fromCharCode(10)))
    } else console.log(JSON.stringify(r, null, 1).slice(0, 400000))
    sock.end()
    process.exit(r.ok ? 0 : 1)
  }
})
sock.on('error', (e) => {
  console.error('connect failed:', e.message)
  process.exit(2)
})
setTimeout(() => {
  console.error('timeout')
  process.exit(3)
}, 120000)
