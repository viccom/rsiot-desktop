// 冷启动引导页回归（TDD）。窗口先载内嵌 bootstrap 页（tauri.localhost，不依赖宿主），
// 经 Tauri invoke 拉起服务，**整条必需服务链就绪后**才由 enter_shell 导航到宿主同源外壳页。
//
// 两条实测教训（2026-12-29 Windows）：
// 1. 顶层直载 http://127.0.0.1:21010/__shell 会「拒绝连接」死锁——宿主正是壳要启动的服务，
//    所以引导面必须内嵌、且不能先去连宿主。
// 2. **只看 host 健康就放行进外壳**是错的：外壳「停止全部」刻意保留 webapp-host，重开 exe 时
//    常见「host 健康 / rs-iot、simulator 已死」的半存活态；放行进外壳后外壳页带 ?booted=1
//    又跳过 auto_start，于是永远没人补起缺失服务 —— 页面能开、/api/* 全 502
//   （用户所见「有时后台进程并未都启动」）。现在：必需服务全绿才放行，未全绿就调 start 补齐。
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

// 场景函数以**源码文本**注入页面后 eval 回函数（测试自撰内容，非外部输入）。
// 因此它只能引用页面作用域里定义的东西：ALL / clone / half 必须在 init script 内定义，
// 留在 Node 作用域会让 eval 出的函数一调用就 ReferenceError，场景全部假阴（踩过）。
//
// services_status 的返回值支持三种写法，由本桩统一展开成内核 ServiceStatus 的形状：
//   [true, false, true]  → 按 ALL 顺序（simulator / rsiot / host）设 alive+healthy
//   'half'               → 半存活态（仅宿主健康）
//   [ {..}, {..} ]       → 原样使用（自定义 required/skipped 时用）
async function run(logic, waitMs = 2600) {
  const page = await browser.newPage()
  await page.addInitScript((src) => {
    var ALL = [
      { id: 'simulator', name: '协议仿真器', alive: true, healthy: true, required: true, skipped: false },
      { id: 'rsiot', name: 'rs-iot 核心', alive: true, healthy: true, required: true, skipped: false },
      { id: 'host', name: 'Web 宿主', alive: true, healthy: true, required: true, skipped: false },
    ]
    var clone = (items) => items.map((x) => ({ ...x }))
    // 半存活态：宿主活着，核心与仿真器都死了（外壳「停止全部」留下的正是这个状态）。
    var half = () => clone(ALL).map((s) => (s.id === 'host' ? s : { ...s, alive: false, healthy: false }))
    var expand = (value) => {
      if (value === 'half') return half()
      if (Array.isArray(value) && value.every((v) => typeof v === 'boolean')) {
        return clone(ALL).map((s, i) => ({ ...s, alive: value[i], healthy: value[i] }))
      }
      return value
    }
    var missing = (items) => (items || [])
      .filter((s) => !s.skipped && s.required !== false && !(s.alive && s.healthy))
      .map((s) => s.name)
    var logic = eval('(' + src + ')')
    var state = { calls: [], tick: 0, enteredWithoutStart: false, enteredWithGap: [], gaps: [] }
    window.__probe = state
    window.__TAURI__ = {
      core: {
        invoke: async (cmd, args) => {
          state.calls.push(cmd)
          state.tick += 1
          var ctx = { state, startCount: () => state.calls.filter((c) => c === 'start').length }
          if (cmd === 'enter_shell') {
            if (!state.calls.includes('start')) state.enteredWithoutStart = true
            var gaps = missing(state.lastStatus)
            if (gaps.length) { state.enteredWithGap = gaps; state.gaps.push(gaps.join('、')) }
            window.__entered = true
            return null
          }
          var out = await logic(cmd, args, ctx)
          if (cmd === 'services_status') state.lastStatus = expand(out)
          return cmd === 'services_status' ? state.lastStatus : out
        },
      },
    }
  }, String(logic))
  await page.goto(base + '/bootstrap.html', { waitUntil: 'domcontentloaded' })
  await page.waitForTimeout(waitMs)
  const probe = await page.evaluate(() => window.__probe)
  const view = await page.evaluate(() => ({
    entered: window.__entered === true,
    error: (document.getElementById('error') || {}).textContent || '',
    retryHidden: !!(document.getElementById('retry') || {}).hidden,
    step: (document.getElementById('step') || {}).textContent || '',
  }))
  await page.close()
  return { calls: probe.calls, entered: view.entered, view, probe }
}

try {
  // ① 冷启动：全链未起 → 必须 start；宿主先绿、核心/仿真器随后补齐（真实时间线就是错开的），
  //    补齐后才放行。
  {
    const r = await run(async (cmd, args, ctx) => {
      if (cmd === 'snapshot') return { title: 'rs-iot 桌面', auto_start: true }
      if (cmd === 'start') return null
      if (cmd === 'services_status') {
        if (ctx.startCount() === 0) return [false, false, false]
        // start 落地后的第一拍只有宿主绿（半存活）；再一拍全绿
        return ctx.state.tick <= 3 ? 'half' : [true, true, true]
      }
      if (cmd === 'task_state_cmd') {
        if (ctx.startCount() === 0) return { running: false, outcome: '', message: '' }
        return (ctx.state.tick || 0) <= 1
          ? { running: true, outcome: '', message: '启动 协议仿真器…' }
          : { running: false, outcome: 'ok', message: '全部服务已就绪' }
      }
      return null
    })
    ok(r.calls.includes('snapshot'), '① bootstrap invokes snapshot')
    ok(r.calls.includes('start'), '① auto_start triggers start（宿主未起时不直连 21010）')
    ok(!r.probe.enteredWithoutStart, '① 进入外壳前必定先过 start')
    ok(r.probe.enteredWithGap.length === 0, `① 服务有缺口时不放行（实际缺口：${r.probe.gaps.join(' | ')}）`)
    ok(r.entered, '① 全链补齐后 enter_shell 放行')
  }

  // ② 半存活回归（本次 bug 的正身）：host 健康、核心链已死 → 不得放行进外壳；
  //    必须再调 start，由内核补齐后才放行。
  {
    const r = await run(async (cmd, args, ctx) => {
      if (cmd === 'snapshot') return { title: 'rs-iot 桌面', auto_start: true }
      if (cmd === 'start') return null
      if (cmd === 'services_status') {
        // start 落地并轮询一拍后，模拟内核把缺的服务补起
        ctx.state.tick = (ctx.state.tick || 0) + 1
        return ctx.startCount() > 0 && ctx.state.tick > 2 ? [true, true, true] : 'half'
      }
      if (cmd === 'task_state_cmd') {
        if (ctx.startCount() === 0) return { running: false, outcome: '', message: '' }
        return (ctx.state.tick || 0) > 1
          ? { running: false, outcome: 'ok', message: '全部服务已就绪' }
          : { running: true, outcome: '', message: '启动 rs-iot 核心…' }
      }
      return null
    })
    ok(r.calls.includes('start'), '② host 健康但核心链已死 → 仍须调 start 补齐')
    ok(r.probe.enteredWithGap.length === 0, `② 半存活态**不得**放行进外壳（实际缺口：${r.probe.gaps.join(' | ')}）`)
    ok(r.entered, '② 补齐后正常放行')
  }

  // ③ 编排失败：任务 outcome=failed → 停在引导页显示原因，绝不进外壳。
  {
    const r = await run(async (cmd) => {
      if (cmd === 'snapshot') return { title: 'rs-iot 桌面', auto_start: true }
      if (cmd === 'start') return null
      if (cmd === 'services_status') return [false, false, false]
      if (cmd === 'task_state_cmd') return { running: false, outcome: 'failed', message: 'rs-iot 核心 健康检查超时（tcp://127.0.0.1:21000，30000 ms）' }
      return null
    })
    ok(!r.entered, '③ 任务失败不进外壳')
    ok(r.view.error.includes('健康检查超时'), `③ 失败原因显示在引导页：${r.view.error}`)
    ok(!r.view.retryHidden, '③ 提供手动重试入口')
  }

  // ④ 可选程序（required=false）与被 skip 的服务不构成门槛。
  {
    const r = await run(async (cmd) => {
      if (cmd === 'snapshot') return { title: 'rs-iot 桌面', auto_start: true }
      if (cmd === 'start') return null
      if (cmd === 'services_status') return [
        { id: 'simulator', name: '协议仿真器', alive: false, healthy: false, required: false, skipped: false },
        { id: 'rsiot', name: 'rs-iot 核心', alive: true, healthy: true, required: true, skipped: false },
        { id: 'remote', name: '远端桥', alive: false, healthy: false, required: true, skipped: true },
        { id: 'host', name: 'Web 宿主', alive: true, healthy: true, required: true, skipped: false },
      ]
      if (cmd === 'task_state_cmd') return { running: false, outcome: 'ok', message: '全部服务已就绪' }
      return null
    })
    ok(r.entered, '④ 可选/跳过服务未就绪不拦放行（D14：它们不随 start 拉起）')
  }

  // ⑤ 幂等附着：后端本来就全绿 → 仍调一次 start（交由内核统一判定），随后放行。
  {
    const r = await run(async (cmd) => {
      if (cmd === 'snapshot') return { title: 'rs-iot 桌面', auto_start: true }
      if (cmd === 'start') return null
      if (cmd === 'services_status') return [true, true, true]
      if (cmd === 'task_state_cmd') return { running: false, outcome: 'ok', message: '全部服务已就绪' }
      return null
    })
    ok(r.entered, '⑤ 已就绪 → 放行')
    ok(r.calls.includes('start'), '⑤ 已就绪也照调 start（幂等）')
  }

  // ⑥ 不自启：全绿则直接放行；有缺口则停在引导页说清缺谁，不擅自编排。
  {
    const green = await run(async (cmd) => {
      if (cmd === 'snapshot') return { title: 'rs-iot 桌面', auto_start: false }
      if (cmd === 'services_status') return [true, true, true]
      if (cmd === 'task_state_cmd') return { running: false, outcome: '', message: '' }
      return null
    }, 1500)
    ok(green.entered && !green.calls.includes('start'), '⑥ 不自启 + 全绿 → 直接进外壳，不 start')

    const down = await run(async (cmd) => {
      if (cmd === 'snapshot') return { title: 'rs-iot 桌面', auto_start: false }
      if (cmd === 'services_status') return [false, false, false]
      if (cmd === 'task_state_cmd') return { running: false, outcome: '', message: '' }
      return null
    }, 1500)
    ok(!down.entered && !down.view.retryHidden, '⑥ 不自启 + 有缺口 → 停在引导页给按钮')
    ok(down.view.step.includes('协议仿真器'), `⑥ 缺口写清楚：${down.view.step}`)
  }

  // ⑦ 外壳页 ?booted=1 不重复触发 start（引导页已完成编排；app.js 契约不变）
  {
    const page3 = await browser.newPage()
    const ctlCalls = []
    await page3.route('**/__ctl/**', (route) => {
      const u = new URL(route.request().url())
      ctlCalls.push(u.pathname)
      if (u.pathname.endsWith('/snapshot')) return route.fulfill({ status: 200, contentType: 'application/json', body: JSON.stringify({ title: 't', config_path: 'x', close_behavior: 'keep', auto_start: true, auto_open: false, profiles: [], profile: 'local', profile_remote: false, upstreams: { core: 'http://127.0.0.1:21000' }, web_entries: [], shell: { show_title: true, show_nav: true, show_profile: true, show_services: true, show_exit: true, labels: { start: '启动服务' } } }) })
      if (u.pathname.endsWith('/status')) return route.fulfill({ status: 200, contentType: 'application/json', body: JSON.stringify({ services: [] }) })
      if (u.pathname.endsWith('/task')) return route.fulfill({ status: 200, contentType: 'application/json', body: JSON.stringify({ running: false }) })
      return route.fulfill({ status: 200, contentType: 'application/json', body: '{}' })
    })
    await page3.goto(base + '/index.html?booted=1', { waitUntil: 'domcontentloaded' })
    await page3.waitForTimeout(800)
    ok(!ctlCalls.includes('/__ctl/start'), '⑦ ?booted=1 does not re-trigger start')
    await page3.close()
  }
} finally {
  await browser.close()
  server.close()
}

if (fails.length) { console.error('\n' + fails.length + ' assertion(s) failed'); process.exit(1) }
console.log('\nall bootstrap assertions passed')
