// 冷启动引导页回归（TDD）：窗口先加载内嵌 bootstrap 页，经 Tauri invoke 拉起服务，
// 宿主就绪后由 enter_shell 导航到宿主同源外壳页；不得在宿主未起时就去连 21010。
//
// 背景（2026-12-29 Windows 实测）：顶层窗口直接 WebviewUrl::External("http://127.0.0.1:21010/__shell")
// 时，宿主本身要靠壳启动 → 页面先加载必定「拒绝连接」死锁。改为窗口先载内嵌引导页。
import { createServer } from 'node:http'
import { readFileSync } from 'node:fs'
import { fileURLToPath, pathToFileURL } from 'node:url'
import { dirname, join } from 'node:path'

async function loadChromium() {
  const candidates = [
    process.env.PLAYWRIGHT_PATH,
    '/home/ncpe/iot-git/hmi-studio-v2/node_modules/playwright/index.mjs',
    'playwright',
  ].filter(Boolean)
  for (const c of candidates) {
    try {
      const spec = c.startsWith('/') ? pathToFileURL(c).href : c
      const mod = await import(spec)
      if (mod && mod.chromium) return mod.chromium
    } catch { /* next */ }
  }
  return null
}
const chromium = await loadChromium()
if (!chromium) {
  console.log('SKIP bootstrap e2e: playwright 不可用（设 PLAYWRIGHT_PATH 或安装后重试）')
  process.exit(0)
}

const here = dirname(fileURLToPath(import.meta.url))
const shellDir = join(here, '..', '..', 'assets', 'shell')
const files = {
  '/bootstrap.html': ['text/html', readFileSync(join(shellDir, 'bootstrap.html'))],
  '/bootstrap.js': ['text/javascript', readFileSync(join(shellDir, 'bootstrap.js'))],
  '/bootstrap.css': ['text/css', readFileSync(join(shellDir, 'bootstrap.css'))],
  '/index.html': ['text/html', readFileSync(join(shellDir, 'index.html'))],
  '/app.js': ['text/javascript', readFileSync(join(shellDir, 'app.js'))],
  '/app.css': ['text/css', readFileSync(join(shellDir, 'app.css'))],
}
const server = createServer((req, res) => {
  const p = new URL(req.url, 'http://x').pathname
  const hit = files[p]
  if (!hit) { res.statusCode = 404; return res.end('nf') }
  res.setHeader('content-type', hit[0]); res.end(hit[1])
})
await new Promise(r => server.listen(0, '127.0.0.1', r))
const base = `http://127.0.0.1:${server.address().port}`

const fails = []
const ok = (cond, msg) => { if (!cond) fails.push(msg); console.log((cond ? 'PASS ' : 'FAIL ') + msg) }

const browser = await chromium.launch({ executablePath: process.env.CHROMIUM_PATH || '/home/ncpe/.local/bin/chromium', headless: true, args: ['--no-sandbox'] })
try {
  const page = await browser.newPage()
  await page.addInitScript(() => {
    const calls = []
    window.__calls = calls
    let hostUp = false
    let started = false
    window.__TAURI__ = {
      core: {
        invoke: async (cmd, args) => {
          calls.push([cmd, args])
          if (cmd === 'snapshot') return { title: 'rs-iot 桌面', auto_start: true, auto_open: true, web_entries: [] }
          if (cmd === 'start') { started = true; hostUp = true; return null }
          if (cmd === 'services_status') return [{ id: 'host', name: 'Web 宿主', alive: hostUp, healthy: hostUp }]
          if (cmd === 'task_state_cmd') return { running: false, outcome: started ? 'ok' : '', message: started ? '全部服务已就绪' : '' }
          if (cmd === 'enter_shell') { window.__entered = true; return null }
          return null
        },
      },
    }
  })
  await page.goto(base + '/bootstrap.html', { waitUntil: 'domcontentloaded' })
  await page.waitForTimeout(1200)
  const calls = await page.evaluate(() => window.__calls.map(c => c[0]))
  ok(calls.includes('snapshot'), 'bootstrap invokes snapshot')
  ok(calls.includes('start'), 'auto_start triggers start (not blocked on host)')
  ok(calls.includes('services_status'), 'bootstrap polls services_status')
  ok(await page.evaluate(() => window.__entered === true), 'enter_shell called once host healthy')

  // 宿主已健康 → 不再 start，直接 enter_shell
  const page2 = await browser.newPage()
  await page2.addInitScript(() => {
    const calls = []
    window.__calls = calls
    window.__TAURI__ = {
      core: {
        invoke: async (cmd) => {
          calls.push(cmd)
          if (cmd === 'snapshot') return { title: 'rs-iot 桌面', auto_start: true }
          if (cmd === 'services_status') return [{ id: 'host', alive: true, healthy: true }]
          if (cmd === 'enter_shell') { window.__entered = true; return null }
          return null
        },
      },
    }
  })
  await page2.goto(base + '/bootstrap.html', { waitUntil: 'domcontentloaded' })
  await page2.waitForTimeout(800)
  const calls2 = await page2.evaluate(() => window.__calls)
  ok(!calls2.includes('start'), 'already-healthy host skips start')
  ok(await page2.evaluate(() => window.__entered === true), 'already-healthy host goes straight to enter_shell')

  // 外壳页 ?booted=1 不重复触发 start（第一次 /__ctl/snapshot 后检查）
  const page3 = await browser.newPage()
  const ctlCalls = []
  await page3.route('**/__ctl/**', (route) => {
    const u = new URL(route.request().url())
    ctlCalls.push(u.pathname)
    if (u.pathname.endsWith('/snapshot')) return route.fulfill({ status: 200, contentType: 'application/json', body: JSON.stringify({ title: 't', config_path: 'x', close_behavior: 'keep', auto_start: true, auto_open: false, profiles: [], profile: 'local', profile_remote: false, rsiot_base: 'http://127.0.0.1:21000', web_entries: [] }) })
    if (u.pathname.endsWith('/status')) return route.fulfill({ status: 200, contentType: 'application/json', body: JSON.stringify({ services: [] }) })
    if (u.pathname.endsWith('/task')) return route.fulfill({ status: 200, contentType: 'application/json', body: JSON.stringify({ running: false }) })
    return route.fulfill({ status: 200, contentType: 'application/json', body: '{}' })
  })
  await page3.goto(base + '/index.html?booted=1', { waitUntil: 'domcontentloaded' })
  await page3.waitForTimeout(800)
  ok(!ctlCalls.includes('/__ctl/start'), '?booted=1 does not re-trigger start')
} finally {
  await browser.close()
  server.close()
}

if (fails.length) { console.error('\n' + fails.length + ' assertion(s) failed'); process.exit(1) }
console.log('\nall bootstrap assertions passed')
