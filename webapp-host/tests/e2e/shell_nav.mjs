// 外壳页导航回归（TDD）：状态轮询**不得**把 iframe 内部的深链打回入口根页。
//
// 背景（2026-12-29 Windows 实测）：HMI 画面列表点某画面的「运行/预览」→ window.open('/hmi/view/x')
// → Tauri on_new_window 拦截 → 外壳页 shell-open-url 监听把 iframe.src 改成 /hmi/view/x。
// 但外壳页 5s 一次的状态轮询 renderEntries()→showEntry(cur) 无条件把 iframe.src 重设回
// 入口根 URL（entry.url = /hmi/），几秒后画面被刷掉、弹回画面列表。
//
// 本测试用**真实**外壳资产（webapp-host/assets/shell/*.js）起一个最小静态宿主，
// 桩掉 /__ctl/* 控制面，驱动真实 app.js，断言：
//   1) 轮询若干周期后，iframe 的 src / location 仍是深链；
//   2) 用户点其它 tab 仍能正常切换（回归护栏，别把导航整个禁掉）。
import { createServer } from 'node:http'
import { readFileSync, existsSync } from 'node:fs'
import { fileURLToPath, pathToFileURL } from 'node:url'
import { dirname, join } from 'node:path'

// Playwright 非本仓依赖：按候选路径解析（env PLAYWRIGHT_PATH 优先）。缺失则跳过（exit 0），
// 让 `node webapp-host/tests/e2e/shell_nav.mjs` 在没有 Node 前端的机器上也不误报失败。
async function loadChromium() {
  const candidates = [
    process.env.PLAYWRIGHT_PATH,
    '/home/ncpe/iot-git/hmi-studio-v2/node_modules/playwright/index.mjs',
    'playwright', // 裸包名（node_modules 解析）
  ].filter(Boolean)
  for (const c of candidates) {
    try {
      const spec = c.startsWith('/') ? pathToFileURL(c).href : c
      const mod = await import(spec)
      if (mod && mod.chromium) return mod.chromium
    } catch { /* 尝试下一个 */ }
  }
  return null
}
const chromium = await loadChromium()
if (!chromium) {
  console.log('SKIP shell_nav e2e: playwright 不可用（设 PLAYWRIGHT_PATH 或安装后重试）')
  process.exit(0)
}

const here = dirname(fileURLToPath(import.meta.url))
const shellDir = join(here, '..', '..', 'assets', 'shell')
const indexHtml = readFileSync(join(shellDir, 'index.html'))
const appJs = readFileSync(join(shellDir, 'app.js'))
const appCss = readFileSync(join(shellDir, 'app.css'))

const CHROMIUM = process.env.CHROMIUM_PATH || '/home/ncpe/.local/bin/chromium'
const LIST_PAGE = '<!doctype html><title>hmi-list</title><h1 id=p>HMI 画面列表</h1>'
const VIEWER_PAGE = '<!doctype html><title>hmi-viewer</title><h1 id=p>HMI 运行页</h1>'

const server = createServer((req, res) => {
  const url = new URL(req.url, 'http://x')
  const p = url.pathname
  if (p === '/__ctl/snapshot') {
    return json(res, {
      title: 'test', config_path: '/tmp/console.toml', close_behavior: 'keep',
      auto_start: false, auto_open: true, profiles: [], profile: 'local',
      profile_remote: false, rsiot_base: 'http://127.0.0.1:21000',
      web_entries: [
        { id: 'admin', title: '管理台', url: '/', service: 'host', default: true },
        { id: 'hmi', title: 'HMI 组态', url: '/hmi/', service: 'host' },
      ],
    })
  }
  if (p === '/__ctl/status') {
    return json(res, { services: [
      { id: 'host', name: '宿主', alive: true, healthy: true },
    ] })
  }
  if (p === '/__ctl/task') return json(res, { running: false })
  if (p === '/__shell' || p === '/') return send(res, 'text/html', p === '/__shell' ? indexHtml : '<!doctype html><title>admin</title>')
  if (p === '/__shell/app.js') return send(res, 'text/javascript', appJs)
  if (p === '/__shell/app.css') return send(res, 'text/css', appCss)
  if (p === '/hmi/' || p === '/hmi') return send(res, 'text/html', LIST_PAGE)
  if (p.startsWith('/hmi/view/')) return send(res, 'text/html', VIEWER_PAGE)
  res.statusCode = 404; res.end('nf')
})
function send(res, type, body) { res.setHeader('content-type', type); res.end(body) }
function json(res, obj) { res.setHeader('content-type', 'application/json'); res.end(JSON.stringify(obj)) }

await new Promise(r => server.listen(0, '127.0.0.1', r))
const base = `http://127.0.0.1:${server.address().port}`

const fails = []
const ok = (cond, msg) => { if (!cond) fails.push(msg); console.log((cond ? 'PASS ' : 'FAIL ') + msg) }

const browser = await chromium.launch({ executablePath: CHROMIUM, headless: true, args: ['--no-sandbox'] })
try {
  const page = await browser.newPage()
  await page.goto(base + '/__shell', { waitUntil: 'domcontentloaded' })
  await page.waitForTimeout(800)

  // auto_open 默认入口 → admin
  ok((await page.locator('#frame').getAttribute('src')) === '/', 'auto_open loads default entry')

  // 用户点 HMI tab → iframe = /hmi/
  await page.locator('#entries button', { hasText: 'HMI' }).click()
  await page.waitForTimeout(400)
  ok((await page.locator('#frame').getAttribute('src')) === '/hmi/', 'clicking HMI tab loads /hmi/')

  // 模拟外壳页 shell-open-url 桥：iframe 内部深链到运行页
  await page.evaluate(() => { document.getElementById('frame').src = '/hmi/view/pump-vsd' })
  await page.waitForTimeout(400)
  ok((await page.locator('#frame').getAttribute('src')) === '/hmi/view/pump-vsd', 'deep link applied to iframe')

  // 等待 > 轮询周期（app.js 每 5s refreshStatus → renderEntries）
  await page.waitForTimeout(6500)
  ok((await page.locator('#frame').getAttribute('src')) === '/hmi/view/pump-vsd',
     'AFTER 6.5s poll: iframe still on deep link (not clobbered back to /hmi/)')
  const frameUrl = page.frames().map((f) => f.url()).find((u) => u.includes('/hmi/view/'))
  ok(!!frameUrl, 'AFTER 6.5s poll: viewer frame still mounted (' + (frameUrl || 'gone') + ')')

  // 回归护栏：点其它 tab 仍能切换
  await page.locator('#entries button', { hasText: '管理台' }).click()
  await page.waitForTimeout(400)
  ok((await page.locator('#frame').getAttribute('src')) === '/', 'switching tab still works after deep link')
  // ⑧ 「停止全部」含 Web 宿主，走宿主自己的 POST /__ctl/stop（纯 HTTP，本机可验）。
  //   宿主一停本页就断，所以页面必须**先**切到终态说明再发请求，且之后**不再**轮询任何接口
  //   （上一版用 Tauri IPC + 跳转，真机上 IPC 被拒 → 回落 HTTP → 宿主死 → 页面变僵尸，
  //   用户看到「既不能启动也不能停止」）。
  {
    const page = await browser.newPage()
    await page.addInitScript(() => {
      // 模拟真机：远程页面上 Tauri IPC 对自定义命令不可用（抛错）——停止必须不依赖它
      window.__TAURI__ = { core: { invoke: async () => { throw new Error('command not allowed on origin') } }, event: { listen: async () => () => {} } }
    })
    const httpCtl = []
    await page.route('**/__ctl/**', (route) => {
      const u = new URL(route.request().url())
      httpCtl.push(u.pathname + ':' + route.request().method())
      if (u.pathname.endsWith('/snapshot')) return route.fulfill({ status: 200, contentType: 'application/json', body: JSON.stringify({ title: 't', config_path: 'x', close_behavior: 'keep', auto_start: false, auto_open: false, profiles: [], profile: 'local', profile_remote: false, rsiot_base: 'http://127.0.0.1:21000', web_entries: [{ id: 'admin', title: '管理台', url: '/', service: 'host', default: true }] }) })
      if (u.pathname.endsWith('/status')) return route.fulfill({ status: 200, contentType: 'application/json', body: JSON.stringify({ services: [{ id: 'host', name: 'Web 宿主', alive: true, healthy: true, required: true, skipped: false }] }) })
      // 宿主收到 stop 后会先停别人再停自己：对页面来说后续任何请求都该是连接失败
      if (u.pathname.endsWith('/stop')) return route.fulfill({ status: 200, contentType: 'application/json', body: JSON.stringify({ status: 'accepted' }) })
      return route.abort('connectionrefused')
    })
    await page.goto(base + '/__shell', { waitUntil: 'domcontentloaded' })
    await page.waitForTimeout(400)
    httpCtl.length = 0 // 只看点「停止」之后发生的请求
    await page.click('#toggle-services')
    await page.click('#stop')
    await page.waitForTimeout(1500)
    const calls = httpCtl.slice()
    const body = await page.evaluate(() => document.body.innerText)
    ok(calls.includes('/__ctl/stop:POST'), `点「停止全部」→ POST /__ctl/stop（实际：${calls.join(',') || '无'}）`)
    ok(!calls.some((c) => c.includes('/__ctl/task') || c.includes('/__ctl/status')), `停完不再轮询宿主（宿主已死，轮询只会刷错）（实际：${calls.join(',') || '无'}）`)
    ok(body.includes('正在停止全部后台服务'), `页面切到终态说明（实际：${body.replace(/\s+/g, ' ').slice(0, 60)}…）`)
    ok(body.includes('重新打开 rsiot-desktop.exe'), '终态说明写清重启方式')
    ok(!body.includes('启动核心链'), '终态不再残留任何可点的启停控件')
    await page.close()
  }

} finally {
  await browser.close()
  server.close()
}

if (fails.length) { console.error('\n' + fails.length + ' assertion(s) failed'); process.exit(1) }
console.log('\nall shell_nav assertions passed')
