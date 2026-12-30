// 生成 simv2-demo 适配包的应用图标（adapters/simv2-demo/icon.ico）。
//
// 为什么不用现成的 simulator-v2 桌面控制台图标：那份与基座 `src-tauri/icons/icon.ico` 是同一个文件
// （同一来源 vendored），两个便携包的文件图标会完全一样。这里用 simulator 控制台的品牌色
// （web/sim favicon 的 #16a394 渐变）+ 一道脉冲波形，生成只在 simv2-demo 包使用的图标。
//
// 依赖：Playwright 的 Chromium（本机在 hmi-studio-v2/node_modules/playwright，见 PLOYWRIGHT_PATH）。
// 产物：icon.ico（16/32/48/64/128/256 六档，PNG 编码条目——Vista 起支持；llvm-rc/tauri-winres 原样嵌入）。
// 用法：node adapters/simv2-demo/gen-icon.mjs [输出路径]
import { mkdirSync, writeFileSync } from 'node:fs'
import { dirname, resolve } from 'node:path'
import { fileURLToPath } from 'node:url'

const OUT = resolve(process.argv[2] ?? resolve(dirname(fileURLToPath(import.meta.url)), 'icon.ico'))
const PLAYWRIGHT = process.env.PLAYWRIGHT_PATH ?? '/home/ncpe/iot-git/hmi-studio-v2/node_modules/playwright/index.mjs'
const { chromium } = await import(PLAYWRIGHT)

const SIZES = [16, 32, 48, 64, 128, 256]

// 与 simulator-v2 控制台的品牌色一致：青绿渐变底 + 白色脉冲波形（仿真器 = 信号发生器）。
const DRAW = `
  const size = SIZE;
  canvas.width = size; canvas.height = size;
  const ctx = canvas.getContext('2d');
  const r = size * 0.22, m = size * 0.06, w = size - 2 * m, h = size - 2 * m;
  const grad = ctx.createLinearGradient(m, m, m + w, m + h);
  grad.addColorStop(0, '#1fc7b4');
  grad.addColorStop(1, '#0f8f86');
  ctx.fillStyle = grad;
  ctx.beginPath();
  ctx.roundRect(m, m, w, h, r);
  ctx.fill();
  // 脉冲波形：三个周期的方波/折线组合，16px 下也能看出「信号」。
  ctx.strokeStyle = 'rgba(255,255,255,0.96)';
  ctx.lineWidth = Math.max(1.2, size * 0.075);
  ctx.lineJoin = 'round';
  ctx.lineCap = 'round';
  const y = size * 0.5, a = size * 0.20;
  ctx.beginPath();
  ctx.moveTo(size * 0.20, y);
  ctx.lineTo(size * 0.34, y);
  ctx.lineTo(size * 0.42, y - a);
  ctx.lineTo(size * 0.50, y + a);
  ctx.lineTo(size * 0.58, y - a * 0.6);
  ctx.lineTo(size * 0.64, y);
  ctx.lineTo(size * 0.80, y);
  ctx.stroke();
`

const browser = await chromium.launch({ headless: true })
const page = await browser.newPage()
await page.setContent('<html><body style="margin:0"><canvas id="c"></canvas></body></html>')
const pngs = []
for (const size of SIZES) {
  const dataUrl = await page.evaluate(({ draw, size }) => {
    const canvas = document.getElementById('c')
    new Function('canvas', 'SIZE', draw)(canvas, size)
    return canvas.toDataURL('image/png')
  }, { draw: DRAW, size })
  pngs.push(Buffer.from(dataUrl.split(',')[1], 'base64'))
}
await browser.close()

// ICO：6 + 16×N 头部；每张直接放 PNG（宽高 256 记 0）。
const header = Buffer.alloc(6)
header.writeUInt16LE(0, 0); header.writeUInt16LE(1, 2); header.writeUInt16LE(SIZES.length, 4)
const entries = Buffer.alloc(16 * SIZES.length)
let offset = 6 + entries.length
SIZES.forEach((size, index) => {
  const at = index * 16
  entries.writeUInt8(size >= 256 ? 0 : size, at)
  entries.writeUInt8(size >= 256 ? 0 : size, at + 1)
  entries.writeUInt8(0, at + 2); entries.writeUInt8(0, at + 3)
  entries.writeUInt16LE(1, at + 4); entries.writeUInt16LE(32, at + 6)
  entries.writeUInt32LE(pngs[index].length, at + 8)
  entries.writeUInt32LE(offset, at + 12)
  offset += pngs[index].length
})
mkdirSync(dirname(OUT), { recursive: true })
writeFileSync(OUT, Buffer.concat([header, entries, ...pngs]))
console.log(`[gen-icon] ${OUT}：${SIZES.join('/')} 六档，${(header.length + entries.length + pngs.reduce((n, p) => n + p.length, 0))} 字节`)
