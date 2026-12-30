// 生成九屏演示工程种子：seed/ninescreen/{manifest.json, screens/*.json}
//
// 用法：node packaging/gen-seed.mjs <out-dir> <plan.json> <hmi-studio-v2 仓路径>
//   plan.json = simulator-v2/scripts/provision-rsiot-ninescreen.py --emit 的建库计划（模型/设备/实例）
//   画面文档直接调用 hmi-studio-v2 的生成器（src/screen-assets/*.ts）——与仿真后端 seed.ts 同源，
//   用该仓的 esbuild 打包后在 node 执行（生成器链是纯 TS，不碰 DOM）。
//
// screens 族单文档上限 128 KiB（rs-iot routes_meta.rs::MAX_SCREEN_BYTES 契约）：
// 超限的文档剥离运行时会重建/不消费的冗余默认（common_animations 默认值、空 ports/events/binds），
// 使 solar-pv（226 图元，144.8 KiB）落到 120 KiB。剥离是幂等的、渲染语义不变（hmi-core 对缺失字段有守卫）。
import { createRequire } from 'node:module'
import { mkdirSync, readFileSync, writeFileSync } from 'node:fs'
import { dirname, join } from 'node:path'
import { tmpdir } from 'node:os'
import { pathToFileURL } from 'node:url'

const [outDir, planPath, hmiRepo] = process.argv.slice(2)
if (!outDir || !planPath || !hmiRepo) {
  console.error('用法：node packaging/gen-seed.mjs <out-dir> <plan.json> <hmi-studio-v2 仓路径>')
  process.exit(2)
}
const MAX_DOC_BYTES = 131_072
const SCREENS = {
  'solar-pv': 'solar-pv.ts',
  'genset': 'genset.ts',
  'energy-meters': 'energy-meters.ts',
  'pump-vsd': 'pump-vsd.ts',
  'packaging-line': 'packaging.ts',
  'wtp-overview': 'wtp-overview.ts',
  'wtp-filtration': 'wtp-filtration.ts',
  'wtp-highlift': 'wtp-highlift.ts',
  'plant-demo': 'plant-demo.ts',
}
const BUILDERS = {
  'solar-pv': 'buildSolarPvScreen', 'genset': 'buildGensetScreen', 'energy-meters': 'buildEnergyMetersScreen',
  'pump-vsd': 'buildPumpVsdScreen', 'packaging-line': 'buildPackagingScreen', 'wtp-overview': 'buildWtpOverviewScreen',
  'wtp-filtration': 'buildWtpFiltrationScreen', 'wtp-highlift': 'buildWtpHighLiftScreen', 'plant-demo': 'buildPlantDemoScreen',
}

// 入口放临时目录、生成器用绝对路径引用：裸包（@iotgit/hmi-core）由生成器自身位置解析（hmi 仓 node_modules）。
const entry = join(tmpdir(), `rsiot-desktop-gen-seed-${process.pid}.mjs`)
entrySource()
function entrySource() {
  const lines = []
  for (const [slug, file] of Object.entries(SCREENS)) {
    lines.push(`import { ${BUILDERS[slug]} as b_${slug.replace(/-/g, '_')} } from ${JSON.stringify(join(hmiRepo, 'src/screen-assets', file))}`)
  }
  lines.push('export default {')
  for (const slug of Object.keys(SCREENS)) lines.push(`  ${JSON.stringify(slug)}: b_${slug.replace(/-/g, '_')},`)
  lines.push('}')
  writeFileSync(entry, lines.join('\n') + '\n')
}

const require = createRequire(join(hmiRepo, 'package.json'))
const esbuild = require('esbuild')
const bundle = join(tmpdir(), `rsiot-desktop-gen-seed-${process.pid}.bundle.mjs`)
try {
  await esbuild.build({
    entryPoints: [entry], bundle: true, platform: 'node', format: 'esm', outfile: bundle,
    absWorkingDir: hmiRepo, logLevel: 'silent',
  })
} catch (error) {
  for (const item of error.errors ?? []) console.error(`esbuild: ${item.text} ${item.location?.file ?? ''}:${item.location?.line ?? ''}`)
  process.exit(1)
}
const builders = (await import(pathToFileURL(bundle).href)).default

const DEF_ANIM = { val: '', delay: 'delay-0s', speed: 'slow', repeat: 'infinite' }
const isDefaultAnim = (a) => a && Object.entries(DEF_ANIM).every(([k, v]) => a[k] === v)
function compact(doc) {
  const out = structuredClone(doc)
  out.json = out.json.map((item) => {
    const copy = { ...item }
    if (isDefaultAnim(copy.common_animations)) delete copy.common_animations
    if (Array.isArray(copy.ports) && copy.ports.length === 0) delete copy.ports
    if (Array.isArray(copy.events) && copy.events.length === 0) delete copy.events
    if (Array.isArray(copy.binds) && copy.binds.length === 0) delete copy.binds
    return copy
  })
  return out
}

mkdirSync(join(outDir, 'screens'), { recursive: true })
const screens = []
for (const [slug, build] of Object.entries(builders)) {
  let doc = build()
  let text = JSON.stringify(doc)
  let note = ''
  if (Buffer.byteLength(text) > MAX_DOC_BYTES) {
    doc = compact(doc)
    text = JSON.stringify(doc)
    note = '（已剥离冗余默认以符合 128 KiB）'
  }
  const bytes = Buffer.byteLength(text)
  if (bytes > MAX_DOC_BYTES) {
    console.error(`${slug}: ${bytes} 字节仍超 screens 族上限 ${MAX_DOC_BYTES}，拒绝生成`)
    process.exit(1)
  }
  const file = `screens/${slug}.json`
  writeFileSync(join(outDir, file), text + '\n')
  screens.push({ slug, file })
  console.log(`screen ${slug.padEnd(16)} ${(bytes / 1024).toFixed(1).padStart(6)} KiB  items=${doc.json.length}${note}`)
}

const plan = JSON.parse(readFileSync(planPath, 'utf8'))
// 点位语义（packaging/extract-point-meta.py 的产物）：desc ← label，unit 原样。
// rs-iot TagTemplate 支持 desc/unit（model/types.rs TagTemplate），灌库后 MCP rsiot_list_effective_tags /
// REST GET /api/v1/tags 可见——Agent 生成画面时直接拿到中文名与单位，不必从压缩 JS 考古。
// 缺语义的点位 desc/unit 留空（不猜）；来源与覆盖统计见 packaging/generated/point-meta.json。
let pointMeta = {}
try {
  pointMeta = JSON.parse(readFileSync(new URL('./generated/point-meta.json', import.meta.url), 'utf8'))
} catch {
  console.error('提示：缺 packaging/generated/point-meta.json（跑 packaging/extract-point-meta.py 生成）——点位 desc/unit 将为空')
}
let merged = 0
for (const model of plan.models) {
  const devid = model.model_id.replace(/^nine-/, '')
  const meta = pointMeta[devid] ?? {}
  for (const tag of model.tags) {
    const pm = meta[tag.name]
    if (pm?.label) { tag.desc = pm.label; merged++ }
    if (pm?.unit) tag.unit = pm.unit
    // 注：min/max/dec 不是 rs-iot TagTemplate 合法键（devmodel 校验 ^x_ 前缀拒收），不下发
  }
}
console.log(`point-meta: ${merged} 个点位带 desc（来自 hmi-studio-v2 目录与画面生成器提取）`)
const manifest = {
  name: 'ninescreen',
  title: 'HMI 九屏行业场景演示（7 因果设备覆盖 9 屏；Modbus TCP / OPC UA / IEC 60870-5-104 从站）',
  models: plan.models,
  devices: plan.devices,
  instances: plan.instances,
  screens,
}
writeFileSync(join(outDir, 'manifest.json'), JSON.stringify(manifest, null, 1) + '\n')
console.log(`manifest: ${plan.models.length} models / ${plan.devices.length} devices / ${plan.instances.length} instances / ${screens.length} screens → ${join(outDir, 'manifest.json')}`)
