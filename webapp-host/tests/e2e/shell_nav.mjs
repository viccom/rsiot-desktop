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

const SHELL_VIEW = {
  show_title: true, show_nav: true, show_profile: true, show_services: true, show_exit: true,
  labels: {
    services: '服务', start: '启动服务', stop: '停止全部', exit: '完全退出', refresh: '刷新',
    close_note: '「停止全部」只停后台服务；Web 宿主是常驻控制台，不在此列表、也不参与停止。关闭本窗口会停止全部后台服务并退出。关闭窗口 = 最小化到托盘（后台继续运行）；右键「完全退出」或面板「完全退出」才停止全部并退出。',
  },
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
      profile_remote: false, upstreams: { core: 'http://127.0.0.1:21000' }, shell: SHELL_VIEW,
      web_entries: [
        { id: 'admin', title: '管理台', url: '/', service: 'host', default: true },
        { id: 'hmi', title: 'HMI 组态', url: '/hmi/', service: 'host' },
      ],
    })
  }
  if (p === '/__ctl/status') {
    return json(res, { services: [
      { id: 'host', name: 'Web 宿主', alive: true, healthy: true, resident: true },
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
  ok((await page.locator('#toggle-services').innerText()) === '服务', '顶栏文案来自 [shell.labels]')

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
  // ⑧ 方案 2「常驻控制台」（2026-12-29 用户裁决）：「停止全部」只停 rsiot / 仿真器，宿主不停。
  //   宿主活着 → 页面不得切成终态、必须恢复轮询 /__ctl/task 并刷新状态；服务列表不渲染宿主行。
  //   上一版（stophttp）是「先把 <body> 换成终态说明再 POST /stop 杀宿主」：页面失联、只能关窗
  //   重开。本场景在那种 app.js 上会 FAIL（终态文案 / 不再轮询 / 宿主行）。
  {
    const page = await browser.newPage()
    await page.addInitScript(() => {
      // 模拟真机：远程页面上 Tauri IPC 对自定义命令不可用（抛错）——停止必须不依赖它
      window.__TAURI__ = { core: { invoke: async () => { throw new Error('command not allowed on origin') } }, event: { listen: async () => () => {} } }
    })
    const httpCtl = []
    let stopRequested = false
    // 宿主在本场景里永远可用；rsiot / 仿真器随「停止全部」变为未运行
    const services = () => [
      { id: 'host', name: 'Web 宿主（管理台 + HMI + 仿真台）', alive: true, healthy: true, managed: true, pid: 22460, required: true, skipped: false, resident: true },
      { id: 'rsiot', name: 'rs-iot 核心', alive: !stopRequested, healthy: !stopRequested, managed: !stopRequested, pid: stopRequested ? null : 100, required: true, skipped: false, resident: false },
      { id: 'simulator', name: '协议仿真器', alive: !stopRequested, healthy: !stopRequested, managed: !stopRequested, pid: stopRequested ? null : 101, required: true, skipped: false, resident: false },
    ]
    await page.route('**/__ctl/**', (route) => {
      const u = new URL(route.request().url())
      httpCtl.push(u.pathname + ':' + route.request().method())
      if (u.pathname.endsWith('/snapshot')) return route.fulfill({ status: 200, contentType: 'application/json', body: JSON.stringify({ title: 't', config_path: 'x', close_behavior: 'stop', auto_start: false, auto_open: false, profiles: [], profile: 'local', profile_remote: false, upstreams: { core: 'http://127.0.0.1:21000' }, shell: SHELL_VIEW, web_entries: [{ id: 'admin', title: '管理台', url: '/', service: 'host', default: true }] }) })
      if (u.pathname.endsWith('/status')) return route.fulfill({ status: 200, contentType: 'application/json', body: JSON.stringify({ services: services() }) })
      if (u.pathname.endsWith('/stop')) { stopRequested = true; return route.fulfill({ status: 200, contentType: 'application/json', body: JSON.stringify({ status: 'accepted' }) }) }
      if (u.pathname.endsWith('/task')) return route.fulfill({ status: 200, contentType: 'application/json', body: JSON.stringify(stopRequested ? { running: false, kind: 'stop', step: 'stopped', message: '完成', outcome: 'ok', ready: false } : { running: false }) })
      return route.abort('connectionrefused')
    })
    await page.goto(base + '/__shell', { waitUntil: 'domcontentloaded' })
    await page.waitForTimeout(400)

    // 服务列表：宿主行不渲染（常驻控制台），其余两行照常
    const rowsBefore = await page.locator('#service-rows .row').count()
    const rowsTextBefore = (await page.locator('#service-rows').innerText()).replace(/\s+/g, ' ')
    ok(rowsBefore === 2, `服务列表只列后台进程，不含宿主行（行数=${rowsBefore}）`)
    ok(!rowsTextBefore.includes('Web 宿主'), `宿主行未渲染（实际：${rowsTextBefore}）`)
    ok(rowsTextBefore.includes('rs-iot 核心') && rowsTextBefore.includes('协议仿真器'), 'rsiot / 仿真器两行照常显示')
    const note = await page.locator('#close-note').innerText()
    ok(note.includes('常驻控制台') && note.includes('关闭本窗口会停止全部'), `fine print 写明控制台常驻 + 关窗全停（实际：${note}）`)

    httpCtl.length = 0 // 只看点「停止」之后发生的请求
    await page.click('#toggle-services')
    await page.click('#stop')
    await page.waitForTimeout(1800)
    const calls = httpCtl.slice()
    const body = await page.evaluate(() => document.body.innerText)
    ok(calls.includes('/__ctl/stop:POST'), `点「停止全部」→ POST /__ctl/stop（实际：${calls.join(',') || '无'}）`)
    ok(calls.some((c) => c.includes('/__ctl/task')), `宿主存活 → 页面继续轮询 /__ctl/task（实际：${calls.join(',') || '无'}）`)
    ok(calls.some((c) => c.includes('/__ctl/status')), `停止结束后刷新 /__ctl/status（实际：${calls.join(',') || '无'}）`)
    ok(!body.includes('正在停止全部后台服务'), '页面不再是终态说明（宿主没死，页面不该被替换）')
    ok((await page.locator('#stop').count()) === 1 && (await page.locator('#start').count()) === 1, '启停控件仍在（停完可再启动）')
    const pstep = await page.locator('#pstep').innerText()
    ok(pstep.includes('已停止'), `进度区显示停止完成（实际：${pstep}）`)
    const rowsAfter = await page.locator('#service-rows .row').count()
    ok(rowsAfter === 2, `停完后宿主行仍不渲染（行数=${rowsAfter}）`)
    const rowsTextAfter = (await page.locator('#service-rows').innerText()).replace(/\s+/g, ' ')
    ok(rowsTextAfter.includes('未运行') && !rowsTextAfter.includes('运行中'), `rsiot / 仿真器显示未运行（实际：${rowsTextAfter}）`)
    await page.close()
  }

  // ⑨ 托盘形态（close_behavior = tray）的面板：× / Esc 关闭面板；「完全退出」= POST /__ctl/exit
  //   （宿主落标记、壳消费后全停并退出——远程页不走 Tauri IPC，复盘 §九）；取消则不发请求；
  //   fine print 写明「× = 最小化到托盘、完全退出才全停」。
  {
    const page = await browser.newPage()
    await page.addInitScript(() => { window.confirm = () => true })
    const httpCtl = []
    await page.route('**/__ctl/**', (route) => {
      const u = new URL(route.request().url())
      httpCtl.push(u.pathname + ':' + route.request().method())
      if (u.pathname.endsWith('/snapshot')) return route.fulfill({ status: 200, contentType: 'application/json', body: JSON.stringify({ title: 't', config_path: 'x', close_behavior: 'tray', auto_start: false, auto_open: false, profiles: [], profile: 'local', profile_remote: false, upstreams: { core: 'http://127.0.0.1:21000' }, shell: SHELL_VIEW, web_entries: [{ id: 'admin', title: '管理台', url: '/', service: 'host', default: true }] }) })
      if (u.pathname.endsWith('/status')) return route.fulfill({ status: 200, contentType: 'application/json', body: JSON.stringify({ services: [
        { id: 'host', name: 'Web 宿主', alive: true, healthy: true, resident: true },
        { id: 'rsiot', name: 'rs-iot 核心', alive: true, healthy: true, resident: false },
      ] }) })
      if (u.pathname.endsWith('/exit')) return route.fulfill({ status: 200, contentType: 'application/json', body: JSON.stringify({ status: 'accepted' }) })
      return route.abort('connectionrefused')
    })
    await page.goto(base + '/__shell', { waitUntil: 'domcontentloaded' })
    await page.waitForTimeout(400)
    const note = await page.locator('#close-note').innerText()
    ok(note.includes('最小化到托盘') && note.includes('完全退出'), `tray 文案：× = 最小化到托盘、完全退出才全停（实际：${note}）`)

    await page.click('#toggle-services'); await page.waitForTimeout(100)
    ok(await page.locator('#services').isVisible(), '点「服务」打开面板')
    await page.click('#close-services'); await page.waitForTimeout(100)
    ok(!(await page.locator('#services').isVisible()), '点面板 × 关闭面板')
    await page.click('#toggle-services'); await page.waitForTimeout(100)
    await page.keyboard.press('Escape'); await page.waitForTimeout(100)
    ok(!(await page.locator('#services').isVisible()), '按 Esc 关闭面板')

    await page.click('#toggle-services'); await page.waitForTimeout(100)
    httpCtl.length = 0
    await page.click('#exit'); await page.waitForTimeout(500)
    const calls = httpCtl.slice()
    ok(calls.includes('/__ctl/exit:POST') && !calls.some((c) => c.includes('/__ctl/stop:POST')), `点「完全退出」→ POST /__ctl/exit（不是 /stop）（实际：${calls.join(',') || '无'}）`)
    const pstep = await page.locator('#pstep').innerText()
    ok(pstep.includes('正在退出'), `页面显示「正在退出…」（实际：${pstep}）`)
    ok(await page.locator('#exit').isDisabled(), '退出中「完全退出」按钮禁用（防连点）')
    await page.close()

    // 用户在确认框点「取消」：不得发任何退出/停止请求
    const page2 = await browser.newPage()
    await page2.addInitScript(() => { window.confirm = () => false })
    const calls2 = []
    await page2.route('**/__ctl/**', (route) => {
      const u = new URL(route.request().url())
      calls2.push(u.pathname + ':' + route.request().method())
      if (u.pathname.endsWith('/snapshot')) return route.fulfill({ status: 200, contentType: 'application/json', body: JSON.stringify({ title: 't', config_path: 'x', close_behavior: 'tray', auto_start: false, auto_open: false, profiles: [], profile: 'local', profile_remote: false, upstreams: { core: 'http://127.0.0.1:21000' }, shell: SHELL_VIEW, web_entries: [{ id: 'admin', title: '管理台', url: '/', service: 'host', default: true }] }) })
      if (u.pathname.endsWith('/status')) return route.fulfill({ status: 200, contentType: 'application/json', body: JSON.stringify({ services: [] }) })
      return route.abort('connectionrefused')
    })
    await page2.goto(base + '/__shell', { waitUntil: 'domcontentloaded' })
    await page2.waitForTimeout(400)
    await page2.click('#toggle-services'); await page2.waitForTimeout(100)
    calls2.length = 0
    await page2.click('#exit'); await page2.waitForTimeout(300)
    ok(!calls2.some((c) => c.includes('/__ctl/exit') || c.includes('/__ctl/stop')), `确认框点「取消」→ 不发请求（实际：${calls2.join(',') || '无'}）`)
    ok(!(await page2.locator('#exit').isDisabled()), '取消后「完全退出」按钮仍可用')
    await page2.close()
  }

  // ⑩ [shell] 开关与文案：隐藏标题/导航/服务按钮/退出按钮；labels 覆盖文案
  {
    const page = await browser.newPage()
    await page.route('**/__ctl/**', (route) => {
      const u = new URL(route.request().url())
      if (u.pathname.endsWith('/snapshot')) return route.fulfill({ status: 200, contentType: 'application/json', body: JSON.stringify({ title: 'My Console', config_path: 'x', close_behavior: 'keep', auto_start: false, auto_open: false, profiles: [], profile: 'local', profile_remote: false, upstreams: {}, web_entries: [], shell: { show_title: false, show_nav: false, show_profile: false, show_services: false, show_exit: false, labels: { start: 'Go!', stop: 'Halt', exit: 'Quit', services: 'Svc', refresh: 'Reload', close_note: 'custom note' } } }) })
      if (u.pathname.endsWith('/status')) return route.fulfill({ status: 200, contentType: 'application/json', body: JSON.stringify({ services: [] }) })
      return route.abort('connectionrefused')
    })
    await page.goto(base + '/__shell', { waitUntil: 'domcontentloaded' })
    await page.waitForTimeout(400)
    const display = async (sel) => page.locator(sel).evaluate((el) => getComputedStyle(el).display)
    ok((await display('#title')) === 'none', '[shell] show_title=false 隐藏标题')
    ok((await display('#entries')) === 'none', '[shell] show_nav=false 隐藏导航')
    ok((await display('#toggle-services')) === 'none', '[shell] show_services=false 隐藏服务按钮')
    ok(await page.locator('#exit').isHidden(), '[shell] show_exit=false 隐藏退出按钮')
    ok((await page.locator('#start').textContent()) === 'Go!' && (await page.locator('#stop').textContent()) === 'Halt', '[shell.labels] 文案生效')
    ok((await page.locator('#close-note').textContent()) === 'custom note', '[shell.labels].close_note 生效')
    await page.close()
  }
} finally {
  await browser.close()
  server.close()
}

if (fails.length) { console.error('\n' + fails.length + ' assertion(s) failed'); process.exit(1) }
console.log('\nall shell_nav assertions passed')
