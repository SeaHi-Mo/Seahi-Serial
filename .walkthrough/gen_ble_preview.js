/**
 * BLE 面板 —— headless 逻辑验证 + 浏览器预览页生成
 *
 * 直接从 src/index.html 抽取真实函数源码运行，确保验证的是线上同一份代码：
 *   设备列表：BLE_DEV_ICONS / BLE_DEV_TYPE_META / escapeHtml / renderBleDeviceList
 *   广播内容：shortUuid / advRow / hexToLe / bleDataVal / parseBleAdv / advTypeLabel / renderBleAdv
 *
 * 产物：.walkthrough/preview_ble_icons.html（浏览器可直接打开，含设备列表 + 广播内容两段）
 */
const fs = require('fs');
const path = require('path');
const os = require('os');
const vm = require('vm');

const root = path.resolve(__dirname, '..');

/**
 * 读"整个前端"，而不是只读 index.html。
 *
 * 2026-09 前端拆成了 src/css/*.css + src/js/*.js（index.html 只剩骨架 + <link> + <script src>），
 * 但下面几百条断言里有大量**跨 CSS/JS 的源码正则**（比如 `/\.qcmd-goto\{[^}]*\}/.test(html)`），
 * 它们要的是"这段内容在不在前端里"，而不是"它一定写在内联标签里"。
 * 所以这里按 index.html 的标签顺序把 css/js **原样内联回来**，拼成一个"逻辑单文件"——
 * 顺序不变 ⇒ 正则行为与拆分前完全一致 ⇒ 断言一条都不用改。
 *
 * vendor/xterm/* 保持原样（它本来就是外部文件，也从不在断言的正则范围里）。
 */
function readFrontendSource() {
  const skeleton = fs.readFileSync(path.join(root, 'src', 'index.html'), 'utf8');
  const read = (rel) => fs.readFileSync(path.join(root, 'src', rel), 'utf8');
  return skeleton
    .replace(/<link rel="stylesheet" href="(?!vendor\/)([^"]+)">/g,
      (_, rel) => '<style>\n' + read(rel) + '\n</style>')
    .replace(/<script src="(?!vendor\/)([^"]+)"><\/script>/g,
      (_, rel) => '<script>\n' + read(rel) + '\n</script>');
}

const html = readFrontendSource();

function sliceBlock(startMarker) {
  const i = html.indexOf(startMarker);
  if (i < 0) throw new Error('marker not found: ' + startMarker);
  return { start: i, body: html.slice(i) };
}

/** 抽取 `var NAME = { ... };` 整个字面量 */
function extractObject(name) {
  const marker = 'var ' + name + ' = {';
  const i = html.indexOf(marker);
  if (i < 0) throw new Error('object not found: ' + name);
  const end = html.indexOf('\n};', i);
  return html.slice(i, end + 3);
}

/** 抽取顶层 function 定义（兼容单行函数与列首 `}` 收尾两种写法） */
function extractFunction(name) {
  const src = sliceBlock('function ' + name + '(');
  // 源码里可能是 `async function NAME(` —— 这里从 'function ' 起切，会把 `async` 前缀丢掉，
  // 于是沙箱里那具函数体里的 await 直接变成语法错误（2026-09 循环发送状态机就踩到了）
  const prefix = /async\s+$/.test(html.slice(Math.max(0, src.start - 8), src.start)) ? 'async ' : '';
  const nl = src.body.indexOf('\n');
  const firstLine = src.body.slice(0, nl < 0 ? src.body.length : nl);
  const opens = (firstLine.match(/\{/g) || []).length;
  const closes = (firstLine.match(/\}/g) || []).length;
  if (opens > 0 && opens === closes) return prefix + firstLine.replace(/\r$/, '');  // 单行函数
  const m = /\r?\n\}\r?\n/.exec(src.body);      // 列首的收尾 `}`（兼容 CRLF）
  if (!m) throw new Error('function end not found: ' + name);
  return prefix + src.body.slice(0, m.index + m[0].length);
}

/** 抽取 main.rs 里一个顶层 fn 的完整定义体（按大括号配平；Rust 函数之间不保证有空行） */
function extractRustFn(sig) {
  const i = mainRs.indexOf(sig);
  if (i < 0) throw new Error('rust fn not found: ' + sig);
  let depth = 0, started = false;
  for (let j = i; j < mainRs.length; j++) {
    const c = mainRs[j];
    if (c === '{') { depth++; started = true; }
    else if (c === '}') { depth--; if (started && depth === 0) return mainRs.slice(i, j + 1); }
  }
  throw new Error('rust fn end not found: ' + sig);
}

const ICONS = extractObject('BLE_DEV_ICONS');
const META = extractObject('BLE_DEV_TYPE_META');
const ESCAPE = extractFunction('escapeHtml');
const RENDER = extractFunction('renderBleDeviceList');
const ADV_FNS = ['shortUuid', 'advRow', 'hexToLe', 'bleDataVal', 'parseBleAdv', 'advTypeLabel', 'renderBleAdv']
  .map(extractFunction).join('\n');

// ---------- 1) 设备列表逻辑验证 ----------
function fakeEl() {
  return {
    innerHTML: '', className: '', textContent: '', style: {}, dataset: {}, attrs: {},
    children: [], title: '',
    classList: { toggle() {}, add() {}, remove() {} },
    addEventListener() {},
    appendChild(c) { this.children.push(c); },
    setAttribute(k, v) { this.attrs[k] = v; },
    getAttribute(k) { return this.attrs[k]; },
    querySelector() { return null; },
  };
}

const byId = {};
const sandbox = {
  console,
  document: {
    getElementById(id) { return (byId[id] = byId[id] || fakeEl()); },
    createElement() { return fakeEl(); },
  },
};
vm.createContext(sandbox);
vm.runInContext([ICONS, META, ESCAPE, extractFunction('bleRssiColor'), RENDER, ADV_FNS].join('\n'), sandbox);

sandbox._bleDevices = [
  { address: 'A4:C1:38:A5:1A:B7', name: 'iPhone 15 Pro', rssi: -48, connected: true, deviceType: 'apple' },
  { address: 'B0:BE:76:11:22:33', name: 'iBeacon 入口信标', rssi: -55, connected: false, deviceType: 'ibeacon' },
  { address: '00:1A:7D:DA:71:13', name: 'DESKTOP-SS49V6F', rssi: -62, connected: false, deviceType: 'pc' },
  { address: 'C8:47:8C:00:11:22', name: 'Mesh Light <b>', rssi: -71, connected: false, deviceType: 'mesh' },
  { address: 'E7:2A:4C:9F:00:01', name: '标准 BLE 外设', rssi: -83, connected: false, deviceType: 'ble' },
  { address: 'FF:FF:FF:FF:FF:01', name: '未知类型设备', rssi: -90, connected: false },  // 无 deviceType → 应回退 ble
  { address: 'FF:FF:FF:FF:FF:02', name: '<img src=x onerror=alert(1)>', rssi: -40, connected: false, deviceType: 'apple' },
];
sandbox._bleSelected = 'A4:C1:38:A5:1A:B7';
sandbox._bleFilterText = '';

vm.runInContext('renderBleDeviceList()', sandbox);

let pass = 0, fail = 0;
// DSL（等回话/期望/重试/跳转）2026-11 停用：下面有些用例守的是一条**已经不再运行**的路。
// 它们不算失败也不算通过，单独计数跳过 —— 把 QCMD_DSL_UI_ENABLED 改回 true 就自动恢复执行。
let skippedDsl = 0;
const DSL_ON = /var QCMD_DSL_UI_ENABLED = true;/.test(html);
const checkDsl = (ok, label, extra) => { if (!DSL_ON) { skippedDsl++; return; } check(ok, label, extra); };
const check = (ok, label, extra) => {
  ok ? pass++ : fail++;
  console.log(`${ok ? 'PASS' : 'FAIL'}  ${label}${extra !== undefined && !ok ? '   -> ' + extra : ''}`);
};

// ---- 先过一遍前端的**整段**脚本语法 ----
// 下面绝大多数断言是"按名字抽一个函数丢进 vm"，抽不到的函数有语法错也不会有人发现 ——
// 而那正是最容易出的事（一次手工编辑漏个括号）。这里把每个 <script> 整段编译一次。
// 拆分后前端是 14 个 js 文件、由 readFrontendSource() 内联回来，所以这一条等价于
// "14 个文件**各自**都能编译" —— 比拆分前那个"一整个大 <script>"更严（切错边界会当场被抓）。
{
  const re = /<script(?![^>]*\bsrc=)[^>]*>([\s\S]*?)<\/script>/gi;
  let m, blocks = 0, bad = [];
  while ((m = re.exec(html)) !== null) {
    blocks++;
    const at = html.slice(0, m.index).split('\n').length;
    try {
      new vm.Script(m[1], { filename: `前端 <script> #${blocks} (第 ${at} 行起)` });
    } catch (e) {
      bad.push(`#${blocks}(第 ${at} 行): ${e.message}`);
    }
  }
  check(blocks > 0 && bad.length === 0,
    `前端的 ${blocks} 个 <script> 块逐个都能编译（拆分后 = 每个 js 文件各自编译；按名字抽函数的断言盖不到这一层）`,
    bad.join(' | '));
}

const cards = byId['ble-devList'].children;
const typeOf = (cardHtml) => {
  // 通过各类型图标的 path 首段特征定位（互不相同）
  if (cardHtml.includes('M792.576 348.672')) return 'ble';
  if (cardHtml.includes('M791.488 544.095')) return 'apple';
  if (cardHtml.includes('M687.870362 574.278394')) return 'ibeacon';
  if (cardHtml.includes('M454.656 863.232')) return 'pc';
  if (cardHtml.includes('M847.39 603.78')) return 'mesh';
  return 'none';
};
const titles = {
  apple: 'Apple 设备（iPhone / iPad / Mac）',
  ibeacon: 'iBeacon 信标（Apple 厂商数据 02 15 结构）',
  pc: '个人电脑',
  mesh: 'BLE Mesh 设备',
  ble: '标准 BLE 设备',
};
// 注意：renderBleDeviceList 会按 RSSI 降序排序，故按 MAC 地址而非输入顺序断言
const wantByAddr = {
  'A4:C1:38:A5:1A:B7': 'apple',
  'B0:BE:76:11:22:33': 'ibeacon',
  '00:1A:7D:DA:71:13': 'pc',
  'C8:47:8C:00:11:22': 'mesh',
  'E7:2A:4C:9F:00:01': 'ble',
  'FF:FF:FF:FF:FF:01': 'ble',   // 无 deviceType → 回退
  'FF:FF:FF:FF:FF:02': 'apple',
};
console.log(`【设备列表】共 ${cards.length} 张卡片（RSSI 降序）`);
cards.forEach((c) => {
  const addr = (c.innerHTML.match(/(?:[0-9A-F]{2}:){5}[0-9A-F]{2}/) || ['<无地址>'])[0];
  const want = wantByAddr[addr];
  const got = typeOf(c.innerHTML);
  check(got === want && c.innerHTML.includes(titles[want]),
    `${addr}  expect=${want} got=${got}`, c.innerHTML.slice(0, 60));
});
const xssCard = cards.find((c) => c.innerHTML.includes('FF:FF:FF:FF:FF:02'));
check(!!xssCard && !xssCard.innerHTML.includes('<img src=x')
  && xssCard.innerHTML.includes('&lt;img src=x onerror=alert(1)&gt;'), '设备名 HTML 转义');
const activeCard = cards.find((c) => c.innerHTML.includes('A4:C1:38:A5:1A:B7'));
check(!!activeCard && activeCard.className.includes('active'), '选中设备卡片带 active 类');
check(!cards.some((c) => c.innerHTML.includes('ble-dot')), '状态圆点已移除');
check(!!activeCard && activeCard.className.includes('connected'), '已连接设备卡片带 connected 类');

// 名称后缀提示：仅 iBeacon / Mesh 在设备名后带灰色 tag
const cardByAddr = (addr) => cards.find((c) => c.innerHTML.includes(addr));
const tagOf = (addr) => {
  const c = cardByAddr(addr);
  const m = c && /<span class="ble-dev-tag">\(([^)]+)\)<\/span>/.exec(c.innerHTML);
  return m ? m[1] : '';
};
check(tagOf('B0:BE:76:11:22:33') === 'iBeacon',
  'iBeacon 设备名后带 (iBeacon) 灰色后缀', tagOf('B0:BE:76:11:22:33'));
check(tagOf('C8:47:8C:00:11:22') === 'Mesh',
  'Mesh 设备名后带 (Mesh) 灰色后缀', tagOf('C8:47:8C:00:11:22'));
check(['A4:C1:38:A5:1A:B7', '00:1A:7D:DA:71:13', 'E7:2A:4C:9F:00:01', 'FF:FF:FF:FF:FF:01']
  .every((a) => tagOf(a) === ''), 'Apple / PC / 标准 BLE 不带后缀');

// 已连接提示：只有已连接设备带绿色「已连接」文字
const connOf = (addr) => {
  const c = cardByAddr(addr);
  return !!(c && c.innerHTML.includes('ble-dev-conn') && c.innerHTML.includes('已连接'));
};
check(connOf('A4:C1:38:A5:1A:B7'), '已连接设备带「已连接」提示');
check(['B0:BE:76:11:22:33', '00:1A:7D:DA:71:13', 'C8:47:8C:00:11:22', 'E7:2A:4C:9F:00:01']
  .every((a) => !connOf(a)), '未连接设备不带「已连接」提示');

// 跨层一致性：前端图标表 / 标题表 / 后端 ble_device_type 返回值的 key 必须完全一致
// （缺一个就会出现「后端返回了新类型但前端回退成默认图标」）
const mainRs = fs.readFileSync(path.join(root, 'src-tauri', 'src', 'main.rs'), 'utf8');
const fnBody = mainRs.slice(mainRs.indexOf('fn ble_device_type('), mainRs.indexOf('fn ble_props_json('));
const backendKeys = [...new Set([
  ...[...fnBody.matchAll(/return "([a-z]+)";/g)].map((m) => m[1]),
  ...[...fnBody.matchAll(/^\s*"([a-z]+)"\s*$/gm)].map((m) => m[1]),
])].sort();
const iconKeys = [...ICONS.matchAll(/^ {4}(\w+):/gm)].map((m) => m[1]).sort();
const metaKeys = [...META.matchAll(/^ {4}(\w+):/gm)].map((m) => m[1]).sort();
check(JSON.stringify(iconKeys) === JSON.stringify(backendKeys),
  `BLE_DEV_ICONS key 与后端一致 [${backendKeys.join(',')}]`, iconKeys.join(','));
check(JSON.stringify(metaKeys) === JSON.stringify(backendKeys),
  'BLE_DEV_TYPE_META key 与后端一致', metaKeys.join(','));

// ---------- 2) 广播内容逻辑验证 ----------
console.log('\n【广播内容】');
check(sandbox.shortUuid('0000fe3c-0000-1000-8000-00805f9b34fb') === 'FE3C',
  "shortUuid 16 位 → 'FE3C'", sandbox.shortUuid('0000fe3c-0000-1000-8000-00805f9b34fb'));
check(sandbox.shortUuid('6e400001-b5a3-f393-e0a9-e50e24dcca9e') === '6E400001-B5A3-F393-E0A9-E50E24DCCA9E',
  'shortUuid 自定义 128 位 → 原样（大写）', sandbox.shortUuid('6e400001-b5a3-f393-e0a9-e50e24dcca9e'));
check(sandbox.hexToLe('0F 10 08') === '0x08100F', "hexToLe('0F 10 08') = 0x08100F", sandbox.hexToLe('0F 10 08'));
// 回归：4 字节最高位为 1 时，旧实现用 << 会溢出成负数并输出 '0x-80000000'
check(sandbox.hexToLe('00 00 00 80') === '0x80000000', 'hexToLe 4 字节高位为 1 不出现负号', sandbox.hexToLe('00 00 00 80'));
check(sandbox.bleDataVal('01 02 03 04') === '0x04030201', 'bleDataVal ≤4 字节小端合并', sandbox.bleDataVal('01 02 03 04'));
check(sandbox.advRow('<b>x</b>', '<i>y</i>').includes('&lt;b&gt;'), 'advRow 标签/值均转义');

// 用户实际遇到的数据样本（服务数据 UUID 0xFDEE + 厂商数据 0x0100）
const RAW = [
  '02 01 16',
  '17 FF 00 01 85 00 03 16 ED B1 F1 00 00 00 EB 5A 51 A9 FE 01 10 00 00 00',
  '14 16 EE FD 00 10 00 01 21 A6 D5 87 A4 24 02 5A 41 41 4F 03 02',
  '03 03 3C FE',
].join(' ');
const SAMPLE_ADV = {
  adName: 'EDIFIER BLE',
  txPower: 0,
  appearance: null,
  manufacturerData: [{ id: 256, hex: '00 01 85 00 03 16 ED B1 F1 00 00 00 EB 5A 51 A9 FE 01 10 00 00 00' }],
  serviceData: [{ uuid: '0000fdee-0000-1000-8000-00805f9b34fb', hex: '00 10 00 01 21 A6 D5 87 A4 24 02 5A 41 41 4F 03 02' }],
  svcs: ['0000fe3c-0000-1000-8000-00805f9b34fb'],
  raw: RAW,
};
const segs = sandbox.parseBleAdv(RAW);
check(segs.length === 4, `parseBleAdv 解析出 ${segs.length} 段（应为 4）`, JSON.stringify(segs.map(s => s.label)));
const advHtml = sandbox.renderBleAdv({ adv: SAMPLE_ADV });
check(advHtml.includes('服务数据(0xFDEE)'), '服务数据标签使用短 UUID（0xFDEE）');
check(!advHtml.includes('0000fdee'), '摘要中不再出现完整 128 位 UUID');
check(advHtml.includes('0x0010000121A6D587A424025A41414F0302'), '服务数据值 = 0x00100001…4F0302');
check(advHtml.includes('广播服务') && advHtml.includes('0xFE3C'), '广播服务显示为 0xFE3C');
check(advHtml.includes('厂商数据(0x100)'), '厂商数据标签 = 厂商数据(0x100)');
// 布局回归防护：摘要必须保持「分栏」（每行两对标签+值），不要被改成单列
check(/\.ble-adv-brief\s*\{[^}]*grid-template-columns:\s*repeat\(2,/.test(html),
  '摘要保持分栏布局（每行两对）');
check(/\.ble-adv-k\s*\{[^}]*text-overflow:\s*ellipsis/.test(html),
  '标签列有省略号保护（长标签不会压住值）');

// ---------- 3) 生成预览页 ----------
const cssRoot = (html.match(/:root\s*\{[^}]*\}/) || [''])[0];
const cssBody = (html.match(/\nbody\s*\{[^}]*\}/) || [''])[0];
const cssBle = (html.match(/^\.ble-[^{]*\{[^}]*\}/gm) || []).join('\n');

const page = `<!doctype html>
<html lang="zh-CN">
<head>
<meta charset="utf-8">
<title>BLE 面板 — 渲染预览</title>
<style>
${cssRoot}
${cssBody}
${cssBle}
body { background: var(--bg, #1c1e22); padding: 28px; font-family: "Segoe UI", "Microsoft YaHei", sans-serif; }
.note { color: var(--text-d, #8b949e); font-size: 12px; margin: 0 0 14px; }
h3 { color: var(--text, #c9d1d9); font-size: 14px; margin: 22px 0 6px; }
.wrap { width: 430px; }
.detail { width: 620px; border: 1px solid var(--border, #30363d); border-radius: 10px; padding: 10px; }
#ble-devList { height: auto; display: flex; flex-direction: column; gap: 8px;
               border: 1px solid var(--border, #30363d); border-radius: 10px; padding: 10px; }
</style>
</head>
<body>
<h3>① BLE 设备列表 — 设备类型图标</h3>
<p class="note">使用 index.html 中真实的 BLE_DEV_ICONS / BLE_DEV_TYPE_META / renderBleDeviceList 渲染，非手工绘制。第 1 行为选中态。</p>
<div class="wrap"><div class="ble-devList" id="ble-devList"></div></div>

<h3>② 广播内容 — 分段原始字节 + 解析摘要</h3>
<p class="note">使用真实 renderBleAdv 渲染；样本取自实际抓到的报文（服务数据 UUID 0xFDEE、厂商数据 0x0100）。</p>
<div class="detail"><div class="ble-detail-sec ble-adv-sec">
  <div class="ble-sec-title ble-adv-toggle"><span class="ble-svc-caret">&#9654;</span>广播内容 <span class="ble-adv-count">${RAW.split(' ').length} B</span></div>
  <div class="ble-adv-body" id="ble-adv-body"></div>
</div></div>

<script>
${ICONS}
${META}
${ESCAPE}
${extractFunction('bleRssiColor')}
${RENDER}
${ADV_FNS}
_bleDevices = [
  { address: 'A4:C1:38:A5:1A:B7', name: 'iPhone 15 Pro',      rssi: -48, connected: true,  deviceType: 'apple' },
  { address: 'B0:BE:76:11:22:33', name: 'iBeacon 入口信标',    rssi: -55, connected: false, deviceType: 'ibeacon' },
  { address: '00:1A:7D:DA:71:13', name: 'DESKTOP-SS49V6F',    rssi: -62, connected: false, deviceType: 'pc' },
  { address: 'C8:47:8C:00:11:22', name: 'Mesh Light',          rssi: -71, connected: false, deviceType: 'mesh' },
  { address: 'E7:2A:4C:9F:00:01', name: '标准 BLE 外设',        rssi: -83, connected: false, deviceType: 'ble' },
  { address: 'FF:FF:FF:FF:FF:01', name: '未知类型设备',         rssi: -90, connected: false }
];
_bleSelected = 'A4:C1:38:A5:1A:B7';
renderBleDeviceList();
var SAMPLE_ADV = ${JSON.stringify(SAMPLE_ADV)};
document.getElementById('ble-adv-body').innerHTML = renderBleAdv({ adv: SAMPLE_ADV });
</script>
</body>
</html>
`;
const out = path.join(root, '.walkthrough', 'preview_ble_icons.html');
try {
  fs.writeFileSync(out, page, 'utf8');
  console.log('preview ->', out);
} catch (e) {
  // 这个文件是**给人看的预览产物**（断言集不读它）。它被编辑器/浏览器占用时（Windows 上是 EPERM）
  // 不该把整轮断言的结论一起带走 —— 但也不能闷着：说清它这次没更新，别让人以为看的是新的。
  console.warn('⚠️ 预览文件没更新（' + (e && e.code) + '）：' + out
    + ' —— 它可能正被编辑器/浏览器打开着；断言结果不受影响');
}

// ---------- 4) 切页恢复回归防护 ----------
// 回归点：refreshBleDevices 原先把 connected 硬编码为 false，
// 导致「BLE 实际连着，切到别的页面再回来却显示未连接」。现在连接态以后端为准。
(async function () {
  // ---- 5a) RSSI 定点刷新（颜色阈值 + 只更新不重建）----
  const sb2 = { console };
  sb2._txt = { textContent: '', style: {} };
  sb2._bar = { style: {} };
  sb2._meta = { textContent: '' };
  sb2._card = { querySelector: (s) => (s.indexOf('rssi-bar') >= 0 ? sb2._bar : sb2._txt) };
  sb2.document = {
    querySelector(sel) {
      if (sel.indexOf('ble-dev-card') >= 0) return sb2._card;
      if (sel.indexOf('ble-detail-meta') >= 0) return sb2._meta;
      return null;
    },
  };
  sb2._bleDevices = [{ address: 'AA:BB:CC:DD:EE:01', addressType: 'Public', rssi: -80 }];
  sb2._bleSelected = 'AA:BB:CC:DD:EE:01';
  vm.createContext(sb2);
  vm.runInContext([
    extractFunction('bleRssiColor'),
    extractFunction('bleDetailMetaText'),
    'var _bleMtu = 0;',
    extractFunction('applyLiveRssi'),
  ].join('\n'), sb2);

  check(sb2.bleRssiColor(-50, false) === 'var(--accent-green)', 'RSSI -50dBm → 绿');
  check(sb2.bleRssiColor(-60, false) === 'var(--accent-orange)', 'RSSI -60dBm → 橙');
  check(sb2.bleRssiColor(-80, false) === 'var(--accent-red)', 'RSSI -80dBm → 红');
  check(sb2.bleRssiColor(-80, true) === '#fff', 'RSSI 选中态 → 白');
  sb2.applyLiveRssi('AA:BB:CC:DD:EE:01', -52);
  check(sb2._bleDevices[0].rssi === -52, 'applyLiveRssi 更新设备对象 rssi', String(sb2._bleDevices[0].rssi));
  check(sb2._txt.textContent === '-52 dBm', 'applyLiveRssi 更新卡片 RSSI 文字', sb2._txt.textContent);
  check(sb2._meta.textContent.indexOf('-52 dBm') >= 0, 'applyLiveRssi 更新详情头部', sb2._meta.textContent);

  // 详情头元信息（纯函数）：地址 · 类型 · RSSI [· MTU]
  check(sb2.bleDetailMetaText({ address: 'AA:BB:CC:DD:EE:01', addressType: 'Public' }, -52, 0)
    === 'AA:BB:CC:DD:EE:01 · Public · -52 dBm',
    '未连接/无 MTU 时不显示 MTU 段', sb2.bleDetailMetaText({ address: 'AA:BB:CC:DD:EE:01', addressType: 'Public' }, -52, 0));
  check(sb2.bleDetailMetaText({ address: 'AA:BB:CC:DD:EE:01', addressType: 'Public', connected: true }, -52, 185)
    === 'AA:BB:CC:DD:EE:01 · Public · -52 dBm · MTU 185（载荷 182）',
    '已连接且有 MTU 时显示 MTU 与有效载荷', sb2.bleDetailMetaText({ address: 'AA:BB:CC:DD:EE:01', addressType: 'Public', connected: true }, -52, 185));
  check(sb2.bleDetailMetaText({ address: 'AA:BB:CC:DD:EE:01', connected: true }, null, 23)
    === 'AA:BB:CC:DD:EE:01 · — · — · MTU 23（载荷 20）',
    '默认 MTU 23 → 载荷 20（BLE 默认值）', sb2.bleDetailMetaText({ address: 'AA:BB:CC:DD:EE:01', connected: true }, null, 23));
  // 关键回归：RSSI 轮询重写这一行时不能把 MTU 刷掉
  sb2._bleMtu = 185;
  sb2._bleDevices[0].connected = true;
  sb2.applyLiveRssi('AA:BB:CC:DD:EE:01', -53);
  check(sb2._meta.textContent.indexOf('MTU 185') > 0,
    'RSSI 刷新后 MTU 仍在（两处共用同一个纯函数）', sb2._meta.textContent);

  // 没有读数（读 RSSI 失败给 null/undefined）时不能画 NaN：进度条会变成 width:NaN%，文字会成 "null dBm"
  // （另一处按设备算百分比的地方一直有守卫，这里是漏的。2026-09 审计发现）
  sb2._bar.style.width = '';
  sb2._txt.textContent = '';
  sb2.applyLiveRssi('AA:BB:CC:DD:EE:01', null);
  check(sb2._bar.style.width === '0%', '没有 RSSI 读数时进度条给 0%（不是 NaN%）', sb2._bar.style.width);
  check(sb2._txt.textContent === '—', '没有读数时文字是「—」（不是 "null dBm"）', sb2._txt.textContent);
  sb2.applyLiveRssi('AA:BB:CC:DD:EE:01', undefined);
  check(sb2._bar.style.width === '0%' && sb2._txt.textContent === '—',
    'undefined 与 null 一样处理（typeof 守卫而不是真值判断）');

  // ---- 5b) 订阅状态必须随连接复位（未连接清空；连接仍在则保留）----
  const mkSync = (connAddr) => {
    const s = {
      console, _bleServices: [], _bleSelected: null, _bleConnAddr: 'STALE',
      _bleSubs: { 'AAAA::notify': true }, _cleared: 0, _started: 0, _mtu: 0,
    };
    s.stopBleNotifyPoll = () => {}; s.stopBleRssiPoll = () => {};
    s.startBleNotifyPoll = () => { s._started++; }; s.startBleRssiPoll = () => {};
    s.clearBleLog = () => { s._cleared++; };
    s.logBle = () => {};
    // syncBleConnection 的**断开分支**现在还要停掉所有连发（用户 2026-09：
    // "断开连接会自动关闭连续发送"）—— 这条路径不关面板，所以必须自己停。
    s._repeatsStopped = 0;
    s.stopAllBleWriteRepeats = () => { s._repeatsStopped++; };
    // refreshBleMtu 是 syncBleConnection 成功分支里的真实依赖：
    // 不打桩的话整条 then 会被 catch 吞掉，下面"启动轮询"的断言就形同虚设
    s.refreshBleMtu = () => { s._mtu++; return Promise.resolve(); };
    s.invoke = (cmd) => Promise.resolve(cmd === 'ble_get_connection' ? connAddr : []);
    vm.createContext(s);
    vm.runInContext(extractFunction('syncBleConnection'), s);
    return s;
  };
  const s1 = mkSync(null);
  s1.syncBleConnection();
  await new Promise((r) => setTimeout(r, 20));
  check(Object.keys(s1._bleSubs).length === 0,
    '未连接时清空订阅状态（不再显示「启用」）', JSON.stringify(s1._bleSubs));
  check(s1._cleared === 1, '连接不在时清空日志', String(s1._cleared));
  check(s1._repeatsStopped === 1,
    '连接不在时**停掉所有连续发送**（断开自动关闭连发，用户 2026-09 要求）',
    String(s1._repeatsStopped));
  const s2 = mkSync('AA:BB:CC:DD:EE:01');
  s2.syncBleConnection();
  await new Promise((r) => setTimeout(r, 20));
  check(s2._bleConnAddr === 'AA:BB:CC:DD:EE:01' && s2._bleSelected === 'AA:BB:CC:DD:EE:01',
    '连接仍在时恢复选中项');
  check(Object.keys(s2._bleSubs).length === 1, '连接仍在时保留订阅状态（切页不丢）');
  check(s2._started === 1, '连接仍在时启动通知轮询（成功分支真的走到了）', String(s2._started));
  check(s2._mtu === 1, '连接仍在时回读一次 MTU', String(s2._mtu));
  check(s2._repeatsStopped === 0, '连接仍在时不动连发（别把用户跑着的连发停掉）',
    String(s2._repeatsStopped));
  check(s1._started === 0, '未连接时不启动通知轮询');

  // ---- 5c) 数据日志：追加 / 清空（切设备、断开时调用 clearBleLog）----
  const sb3 = { console, _bleLog: [], _bleLogMax: 400, _bleLogSeq: 0, _bleSelected: 'AA:BB:CC:DD:EE:01' };
  const logEl = { textContent: '', innerHTML: '', scrollTop: 0, scrollHeight: 10 };
  sb3.document = { getElementById: (id) => (id === 'ble-log' ? logEl : null) };
  vm.createContext(sb3);
  vm.runInContext(['bleLogEntry', 'bleLogRecord', 'logBle', 'logBleDim', 'bleLogToHtml', 'escapeHtml', 'renderBleLog', 'clearBleLog'].map(extractFunction).join('\n'), sb3);
  sb3.logBle('[连接中] X');
  sb3.logBle('[连接成功] X · 服务 5 · 特征 8');
  check(sb3._bleLog.length === 2, 'logBle 追加日志', String(sb3._bleLog.length));
  check(logEl.innerHTML.indexOf('[连接成功] X') >= 0, 'renderBleLog 把内容贴到 DOM（innerHTML，已转义）');
  sb3.clearBleLog();
  check(sb3._bleLog.length === 0 && logEl.textContent === '暂无日志',
    'clearBleLog 清空并显示占位', logEl.textContent);
  // 本次 bug 回归：notify 的调法是 logBleDim(前缀+文本+' · ', hex)，也就是 dim 只作为"后半段"传入。
  // 早期实现假定 dim 已经是 text 的后缀 → text.length-dim.length 变负 → 前缀被整段吞掉，只剩灰色 hex。
  sb3.logBleDim('[通知] 0x180A Device Information · 0x2A19: 你叫什么名字\\r\\n · ', 'E4 BD A0');
  check(logEl.innerHTML.indexOf('[通知] 0x180A Device Information') === 0,
    'logBleDim：前半段不会被吞掉（回归：只剩 hex 的那个 bug）', logEl.innerHTML);
  check(logEl.innerHTML.indexOf('<span class="ble-log-dim">E4 BD A0</span>') > 0,
    'logBleDim：后半段灰显', logEl.innerHTML);
  check(sb3._bleLog[0].text === '[通知] 0x180A Device Information · 0x2A19: 你叫什么名字\\r\\n · E4 BD A0',
    'logBleDim 保证 dim 一定是整条 text 的后缀（复制出来的文本是完整的）', sb3._bleLog[0].text);
  const srcHasClear = /clearBleLog\(\); closeBleWritePanel\(\); \}/.test(html)
    && /clearBleLog\(\);\s*\/\/ 断开即清空/.test(html);
  check(srcHasClear, '切设备与断开两处都接上了 clearBleLog');

  // ---- 5d) BLE 写入（发送）面板：设备详情窗口右侧的侧栏（2026-09 由居中弹窗改来）----
  check(/id="bleWritePanel"/.test(html) && /function openBleWritePanel/.test(html)
    && /function closeBleWritePanel/.test(html), '写入面板（HTML + 开关函数）存在');
  check(!/ble-sendInput/.test(html) && !/ble-sendTarget/.test(html),
    '底部发送栏已移除（不再有 ble-sendInput / ble-sendTarget）');
  check(!/inp\.value = ''; inp\.focus\(\); \}\s*\/\/ 发完一条即清空/.test(html)
     && !/var onOk = function\(\) \{[\s\S]{0,700}addBleWriteCardAndFocus/.test(html),
    '发送成功**不再**自动加卡片（用户 2026-09 纠正："不是发送成功才会新加，而是点击新的发送特征就会新增"）');
  check(/showToast\('发送失败: ' \+ e, 'error'\);[\s\S]{0,140}失败保留输入内容/.test(html),
    '发送失败保留输入内容（便于修正重发），只有成功才新增卡片');
  check(/showToast\('发送成功：0x' \+ hex, 'success'\)/.test(html)
    && /showToast\('发送失败: ' \+ e, 'error'\)/.test(html), '成功/失败都有 toast 提示');
  check(/logBle\('\[发送\] 0x'/.test(html) && /logBle\('\[发送成功\] 0x'/.test(html)
    && /logBle\('\[发送失败\] ' \+ e\)/.test(html), '日志记录 [发送]/[发送成功]/[发送失败]');
  check(/_bleDevices\.forEach\(function\(d\) \{ if \(d\.address !== address\) d\.connected = false; \}\)/.test(html),
    '连接成功后清除其它设备的「已连接」标记（按地址比较，兼容列表刷新后的孤儿对象）');
  check(/var _bleConnecting = false/.test(html) && /invokeTimeout\('ble_connect'/.test(html),
    'BLE 连接有门闩（防连点双连）与显式超时');

  // ---- 5d0) CTS（0x1805）的界面呈现：读到/收到时补一行人话，且**只在长度正好对得上时** ----
  // 背景：CTS 的值是二进制（10 字节 Current Time / 2 字节 Local Time Information），
  // 面板上原来只有一行 `EA 07 0C …`。现在读/通知都会调后端 `ble_cts_decode_value` 补一行
  // `  → 2026-12-17T15:45:58.500Z（周四） · 设备时钟比本机快 …`。
  // **解码不许在 JS 里重写一份**（AGENTS #3），所以这条同时钉住"走的是后端命令"。
  {
    const ctsCalls = [];
    const ctsLines = [];
    const sbCts = {
      console: { warn: () => {}, log: () => {} },   // ⑤ 那条失败路径会 warn，别污染断言输出
      logBle: (t) => ctsLines.push(t),
      invoke: (cmd, args) => {
        ctsCalls.push({ cmd: cmd, args: args });
        // 同步 thenable：真 Promise 的微任务会让断言跑在回调之前（与 11 节同一套替身）
        const v = { summary: '2026-12-17T15:45:58.500Z（周四） · 设备时钟比本机快 9490 天 22 小时' };
        return { then: (f) => { f(v); return { catch: () => {} }; } };
      },
    };
    vm.createContext(sbCts);
    vm.runInContext([
      extractObject('BLE_CTS_CHARS'), extractFunction('shortUuid'), extractFunction('bleCtsLogDecoded'),
    ].join('\n'), sbCts);

    // ① 10 字节的 2A2B → 调一次后端，日志多一行以 "  → " 开头的人话
    sbCts.bleCtsLogDecoded('00002a2b-0000-1000-8000-00805f9b34fb', [234, 7, 12, 17, 15, 45, 58, 4, 128, 0]);
    check(ctsCalls.length === 1 && ctsCalls[0].cmd === 'ble_cts_decode_value',
      'CTS 解读走**后端命令**（解码只有 Rust 一份，JS 不重写）', JSON.stringify(ctsCalls));
    check(ctsCalls[0].args.data.length === 10, '整条值都传下去（不截断）');
    check(ctsLines.length === 1 && ctsLines[0].indexOf('  → 2026-12-17') === 0,
      '日志补一行人话（以 "  → " 开头）', JSON.stringify(ctsLines));

    // ② 长度不符（比如被截断）→ 不猜、不调后端
    ctsCalls.length = 0; ctsLines.length = 0;
    sbCts.bleCtsLogDecoded('2a2b', [1, 2, 3, 4]);
    check(ctsCalls.length === 0 && ctsLines.length === 0, '长度不符就不解读（宁可不说，不给错的）');

    // ③ 不是 CTS 的特征 → 不解读
    sbCts.bleCtsLogDecoded('2a19', [1, 2]);
    check(ctsCalls.length === 0 && ctsLines.length === 0, '非 CTS 特征不解读');

    // ④ 2 字节的 2A0F（Local Time Information）也认
    ctsCalls.length = 0; ctsLines.length = 0;
    sbCts.bleCtsLogDecoded('2a0f', [32, 2]);
    check(ctsCalls.length === 1 && ctsCalls[0].args.data.length === 2, '2A0F（2 字节时区）也认');

    // ④b 4 字节的 2A14（Reference Time Information）也认 —— 长度表里三条都要在，
    // 少一条就等于那个特征永远不解读（"设备几点"能看到、"它对没对上时"看不到）
    ctsCalls.length = 0; ctsLines.length = 0;
    sbCts.bleCtsLogDecoded('2a14', [1, 8, 3, 12]);
    check(ctsCalls.length === 1 && ctsCalls[0].args.data.length === 4, '2A14（4 字节）也认');
    check(sbCts.BLE_CTS_CHARS['2A14'] === 4 && sbCts.BLE_CTS_CHARS['2A2B'] === 10
      && sbCts.BLE_CTS_CHARS['2A0F'] === 2,
      '长度表三条齐全（2A2B=10 / 2A0F=2 / 2A14=4）', JSON.stringify(sbCts.BLE_CTS_CHARS));
    // 长度不符（4 字节的值喂给 2A2B）照样不猜
    ctsCalls.length = 0; ctsLines.length = 0;
    sbCts.bleCtsLogDecoded('2a2b', [1, 8, 3, 12]);
    check(ctsCalls.length === 0, '长度与特征对不上就不解读');

    // ⑤ 后端报错 → 不抛异常、不写日志（原始 HEX 那一行已经记过了，解读失败不该影响主流程）
    ctsCalls.length = 0; ctsLines.length = 0;
    let ctsThrew = false;
    sbCts.invoke = () => ({ then: () => ({ catch: (f) => f(new Error('boom')) }) });
    try {
      sbCts.bleCtsLogDecoded('2a2b', [234, 7, 12, 17, 15, 45, 58, 4, 128, 0]);
    } catch (e) { ctsThrew = true; }
    check(!ctsThrew && ctsLines.length === 0, '解读失败不抛异常、不写日志');

    // ⑥ 两条路（读取 / 通知）都接了：源码级确认，漏一处就等于半个功能
    check(/bleCtsLogDecoded\(charUuid, arr\)/.test(html) && /bleCtsLogDecoded\(it\.uuid \|\| '', bytes\)/.test(html),
      '读取与通知两条路都接了 CTS 解读');
  }

  // ---- 5d1) 日志条目的 MCP 元数据：值属于哪个特征/描述符（后端"自动解读"就靠它）----
  // 后端 `attach_cts_decodes` 的判据只有两条：`charUuid` 归一后的短号 ∈ {2a2b, 2a0f}、
  // 且 `hex` 长度正好对得上。所以这三样必须从真实日志条目一路带到 `ble_get_output`。
  // ⚠️ 而**描述符行只给 descUuid**：CCCD（0x2902）的值也是 2 字节（`0100`），
  // 填了 charUuid 就会被按 Local Time Information 解出一个"看着确定、其实完全错的"时区。
  {
    const sbMeta = {
      console, _bleLog: [], _bleLogMax: 400, _bleLogSeq: 0,
      renderBleLog: () => {},   // 本段只关心缓冲里的条目，不渲染
    };
    vm.createContext(sbMeta);
    vm.runInContext(['bleLogEntry', 'bleLogRecord', 'logBle'].map(extractFunction).join('\n'), sbMeta);
    sbMeta.logBle('[通知] 0x2A2B: 时间', { kind: 'rx', hex: 'EA 07 01 02 03 04 05 06 00 00',
                                           charUuid: '00002A2B-0000-1000-8000-00805F9B34FB' });
    check(sbMeta._bleLog[0].kind === 'rx' && sbMeta._bleLog[0].hex === 'EA 07 01 02 03 04 05 06 00 00'
      && sbMeta._bleLog[0].charUuid === '00002a2b-0000-1000-8000-00805f9b34fb',
      '日志条目记下 kind/hex/charUuid（UUID 统一小写 —— 后端按短号认）',
      JSON.stringify(sbMeta._bleLog[0]));
    check(sbMeta._bleLog[0].descUuid === undefined,
      '没传 descUuid 就不添这个键（不造假数据）');
    sbMeta.logBle('[读取描述符] 0x2902 = 0x0100（通知已启用）',
      { kind: 'rx', hex: '01 00', descUuid: '00002902-0000-1000-8000-00805F9B34FB' });
    check(sbMeta._bleLog[1].descUuid === '00002902-0000-1000-8000-00805f9b34fb'
      && sbMeta._bleLog[1].charUuid === undefined,
      '描述符行只标 descUuid、**不填 charUuid**（CCCD 的 2 字节别被当成时区）',
      JSON.stringify(sbMeta._bleLog[1]));
  }

  // ---- 5e) 写入属性去重：write 与 write_without_response 只出一个「发送」图标 ----
  const sb5 = { console, _bleSubs: {}, _bleSelected: '', getSelectedBleDev: () => ({ connected: true }) };
  vm.createContext(sb5);
  vm.runInContext([
    extractObject('BLE_PROP_META'), extractObject('BLE_ICONS'), extractObject('BLE_CHAR_NAMES'),
    extractObject('BLE_DESC_META'),
    extractFunction('shortUuid'), extractFunction('renderCharRow'), extractFunction('renderCharDescriptors'),
  ].join('\n'), sb5);
  vm.createContext(sb5);
  vm.runInContext(extractFunction('renderCharRow'), sb5);
  const countActions = (props) => (sb5.renderCharRow({ uuid: 'AAAA', name: 'X', props }).match(/ble-ch-action/g) || []).length;
  check(countActions(['write', 'write_without_response']) === 1,
    '同时支持两种写入时只渲染 1 个发送图标', String(countActions(['write', 'write_without_response'])));
  check(countActions(['write_without_response']) === 1,
    '只支持无响应写时仍渲染 1 个发送图标', String(countActions(['write_without_response'])));
  check(countActions(['read', 'write', 'write_without_response', 'notify']) === 3,
    'read+write(2种)+notify 共 3 个图标', String(countActions(['read', 'write', 'write_without_response', 'notify'])));
  check(/data-modes="write,write_without_response"/.test(sb5.renderCharRow({ uuid: 'AAAA', name: 'X', props: ['write', 'write_without_response'] })),
    '发送图标带上 data-modes 供弹窗选择写入方式');

  // ---- 5e-1b) 特征行的排布：名字**左对齐**紧跟 UUID ----
  // 用户 2026-09 的反馈（截图里 `0x2A05  Service Changed`）：名字不需要居中。
  // 原因是 `.ble-char-uuid` 占了固定 `width:38ch`（为了"名字从同一个 x 开始"），
  // 短 UUID 的行于是空出三十多个字符的空白、名字看着像被放在中间。
  // 现在只留 `max-width`（128 位 UUID 仍截断），短 UUID 用自然宽度。
  check(/\.ble-char-uuid \{[^}]*max-width:38ch/.test(html)
    && !/\.ble-char-uuid \{[^}]*?(?<!-)width:38ch/.test(html),
    'UUID 列用 max-width 而不是固定 width（短 UUID 后名字立刻跟上）');
  check(/\.ble-char-name \{ font-size:11px; color:var\(--text-d\); flex-shrink:0; white-space:nowrap; \}/.test(html),
    '特征名不再带 margin-left 之类的偏移（间距只由 flex gap 给）');
  const charRowSrc = (html.match(/return '<div class="ble-char">'[\s\S]{0,400}/) || [''])[0];
  check(charRowSrc.indexOf('ble-char-uuid') >= 0
    && charRowSrc.indexOf('ble-char-name') > charRowSrc.indexOf('ble-char-uuid')
    && charRowSrc.indexOf('ble-char-actions') > charRowSrc.indexOf('ble-char-name'),
    '行的顺序是 UUID → 名字 → 操作图标（名字贴左，图标靠 margin-left:auto 推到右端）',
    charRowSrc.slice(0, 120));

  // ---- 5e-2) 特征描述符渲染（0x2902 CCCD / 0x2901 User Description）----
  // 真实设备回报的 128 位描述符 UUID（这里用 Bluetooth SIG 基础 UUID 形态，shortUuid 会缩成 2902）
  const chWithDesc = {
    uuid: '00010203-0405-0607-0809-0a0b0c0d2b12', name: '', props: ['read', 'write', 'notify'],
    descriptors: [
      { uuid: '00002902-0000-1000-8000-00805f9b34fb' },
      { uuid: '00002901-0000-1000-8000-00805f9b34fb' },
    ],
  };
  const descHtml = sb5.renderCharRow(chWithDesc);
  check(descHtml.indexOf('0x2902') > 0 && descHtml.indexOf('CCCD') > 0,
    '描述符 0x2902 渲染为 CCCD 胶囊', (descHtml.match(/ble-desc[^>]*>0x29[^<]*/g) || []).join(' | '));
  check(descHtml.indexOf('0x2901') > 0 && descHtml.indexOf('User Description') > 0,
    '描述符 0x2901 渲染为 User Description');
  check((descHtml.match(/class="ble-desc"/g) || []).length === 2, '两个描述符各渲染一个胶囊');
  const noDesc = sb5.renderCharRow({ uuid: 'AAAA', name: 'X', props: ['read'] });
  check(noDesc.indexOf('ble-char-descs') < 0, '无描述符时不渲染描述符行（不占位）');
  check(/if \(!descs\.length\) return ''/.test(html), '描述符为空时提前返回（避免空行）');

  // ---- 5e-2b) 描述符可点击读写：操作图标 + 取值人性化 ----
  check((descHtml.match(/class="ble-desc-act"/g) || []).length === 3,
    '描述符操作图标数：0x2902 读+写、0x2901 读 = 3', String((descHtml.match(/class="ble-desc-act"/g) || []).length));
  check(/bleDescAction\(event,'00010203-0405-0607-0809-0a0b0c0d2b12','00002902-0000-1000-8000-00805f9b34fb','read'\)/.test(descHtml),
    '0x2902 的读取图标带正确参数（特征 UUID + 描述符 UUID）');
  check(/bleDescAction\(event,'00010203-0405-0607-0809-0a0b0c0d2b12','00002902-0000-1000-8000-00805f9b34fb','write'\)/.test(descHtml),
    '0x2902 有写入图标（CCCD 可写）');
  check(descHtml.indexOf("'write'") > 0 && (descHtml.match(/'write'/g) || []).length === 1,
    '0x2901 只读：没有写入图标');
  const sbDesc = { console, TextDecoder };
  vm.createContext(sbDesc);
  vm.runInContext([extractFunction('shortUuid'), extractFunction('bleBytesToHex'), extractFunction('formatDescValue')].join('\n'), sbDesc);
  check(sbDesc.formatDescValue('00002901-0000-1000-8000-00805f9b34fb', [66, 97, 116]) === '0x426174（"Bat"）',
    '0x2901 取值按 UTF-8 文本展示', sbDesc.formatDescValue('00002901-0000-1000-8000-00805f9b34fb', [66, 97, 116]));
  check(sbDesc.formatDescValue('00002902-0000-1000-8000-00805f9b34fb', [1, 0]).indexOf('通知已启用') > 0,
    '0x2902 = 0x0100 → 通知已启用', sbDesc.formatDescValue('00002902-0000-1000-8000-00805f9b34fb', [1, 0]));
  check(sbDesc.formatDescValue('00002902-0000-1000-8000-00805f9b34fb', [0, 0]).indexOf('均已关闭') > 0,
    '0x2902 = 0x0000 → 通知与指示均已关闭');
  check(sbDesc.formatDescValue('00002902-0000-1000-8000-00805f9b34fb', [2, 0]).indexOf('指示已启用') > 0,
    '0x2902 = 0x0200 → 指示已启用');
  check(sbDesc.formatDescValue('0000abcd-0000-1000-8000-00805f9b34fb', [0xde, 0xad]) === '0xDEAD',
    '未知描述符只显示原始 hex', sbDesc.formatDescValue('0000abcd-0000-1000-8000-00805f9b34fb', [0xde, 0xad]));
  check(sbDesc.formatDescValue('00002901-0000-1000-8000-00805f9b34fb', []) === '0x',
    '空值不抛错（退化为 0x）');
  check(!/BLE_DESC_NAMES/.test(html), '旧的 BLE_DESC_NAMES 已完全被 BLE_DESC_META 取代');
  check(/invoke\('ble_write_descriptor', \{ charUuid: tgt\.charUuid,/.test(html),
    '描述符写入走 ble_write_descriptor（不误用 ble_write），且用**本卡片目标**的 charUuid');
  check(/\.ble-dev-conn \{ flex-shrink:0; margin-left:10px;/.test(html),
    '「已连接」与设备名的间距已加大到 10px');
  // 回归：图标 SVG 只带 viewBox、不自带宽高 —— 必须由 CSS 给出尺寸，否则不可见
  // （此前的 bug：.ble-desc-act 没有任何样式，描述符胶囊里看不到读写图标）
  check(/\.ble-desc-act svg \{ width:13px; height:13px;/.test(html),
    '描述符操作图标有明确的 CSS 尺寸（否则 SVG 不显示）');
  check(/\.ble-ch-action svg \{ width:18px; height:18px; \}/.test(html),
    '特征行操作图标仍有尺寸（对照，防误删）');
  // 服务类型名称统一右对齐（识别到用标准名、识别不到用 Custom Service，同一元素同一位置）
  check(/\.ble-svc-type \{ margin-left:auto;/.test(html),
    '服务类型名称右对齐（margin-left:auto 推到最右）');

  check(!/ble-svc-name|ble-svc-tag/.test(html),
    '旧的「左侧名称 / 右侧标签」已移除（名称只有一个位置）');
  check(/\.ble-char-uuid \{[^}]*flex:0 0 auto; max-width:38ch;/.test(html),
    '特征 UUID 只留 max-width（短 UUID 用自然宽度，名字紧跟其后左对齐 —— 见 5e-1b）');
  // ---- 5h) GATT 区只展示「正在查看的设备」的服务（用户反馈：未连接设备显示了已连接设备的 GATT）----
  const sb10 = { console };
  vm.createContext(sb10);
  vm.runInContext([extractFunction('isViewingConnectedDevice'), extractFunction('pickBleSvcList')].join('\n'), sb10);
  const connDev = { address: 'AA:BB:CC:DD:EE:01', services: ['0000180f-0000-1000-8000-00805f9b34fb'] };
  const otherDev = { address: '00:11:22:33:44:55', services: ['0000180d-0000-1000-8000-00805f9b34fb'] };
  const realSvcs = [{ uuid: 'REAL-SVC-1', primary: true, characteristics: [{ uuid: 'C1' }] }];
  const svcA = sb10.pickBleSvcList(connDev, realSvcs, 'AA:BB:CC:DD:EE:01');
  check(svcA.length === 1 && svcA[0].uuid === 'REAL-SVC-1' && svcA[0].chars.length === 1,
    '查看「已连接设备」→ 用真实 GATT 服务树');
  const svcB = sb10.pickBleSvcList(otherDev, realSvcs, 'AA:BB:CC:DD:EE:01');
  check(svcB.length === 1 && svcB[0].uuid === '0000180d-0000-1000-8000-00805f9b34fb' && svcB[0].chars.length === 0,
    '查看「未连接的其它设备」→ 用该设备广播里的服务', JSON.stringify(svcB.map((x) => x.uuid)));
  check(svcB.every((x) => x.uuid !== 'REAL-SVC-1'),
    '修复回归：未连接设备下不再出现已连接设备的服务（本次用户反馈的 bug）');
  check(sb10.pickBleSvcList(otherDev, realSvcs, null)[0].uuid.indexOf('180d') > 0,
    '完全没有连接 → 用广播里的服务');
  check(sb10.pickBleSvcList({ address: '00:11:22:33:44:55' }, realSvcs, 'AA:BB:CC:DD:EE:01').length === 0,
    '该设备广播里没有服务 → 空列表（而不是拿别人的）');
  check(sb10.isViewingConnectedDevice(connDev, 'AA:BB:CC:DD:EE:01') === true
     && sb10.isViewingConnectedDevice(otherDev, 'AA:BB:CC:DD:EE:01') === false
     && sb10.isViewingConnectedDevice(null, 'AA:BB:CC:DD:EE:01') === false,
    'isViewingConnectedDevice 判定正确（含空设备）');
  check(/var viewingConnected = isViewingConnectedDevice\(dev, _bleConnAddr\);[\s\S]{0,120}if \(viewingConnected\) \{/.test(html),
    '展开服务取特征时同样做了守卫（不会把别人的特征挂过来）');
  // 空状态文案必须区分「没连」「只是广播里有」「连着但该服务确实没特征」——
  // 原先三种情况共用「连接设备后查看特征」，已连接时提示去连接设备会误导排查（用户反馈）
  check(/var hint = !viewingConnected \? '连接设备后查看特征'/.test(html),
    '空状态：未连接 → 提示先连接');
  check(/: \(!svc \? '该服务只出现在广播里，设备上未发现它'/.test(html),
    '空状态：连着但服务不在设备实际服务里 → 说明只出现在广播');
  check(/: '该服务下没有特征（设备可能未启用）'\);/.test(html),
    '空状态：连着且服务存在但无特征 → 如实说明');
  check(!/'<div class="ble-char-empty">连接设备后查看特征<\/div>'\s*;/.test(html),
    '不再把三种情况写成同一句误导文案');

  // ---- 5i) 蓝牙页内嵌串口监视器（最多一个）----
  check(/id="ble-monitorArea"/.test(html), '蓝牙页里有内嵌监视器区 #ble-monitorArea');
  check(/\.ble-monArea \{ display:none;/.test(html) && /\.ble-monArea\.active \{ display:flex; \}/.test(html),
    '监视器区默认隐藏、active 时才显示（不挤压详情面板）');
  check(/if \(blePane && blePane\.style\.display !== 'none' && blePane\._initialized\) \{\s*toggleBleMonitor\(\);/.test(html),
    'addMonitor 在蓝牙页路由到 toggleBleMonitor（开关语义）');
  check(/function toggleBleMonitor\(fromRestore\)/.test(html),
    'toggleBleMonitor 已实现（fromRestore=true = 按配置恢复，不撑窗）');

  // ---- 5k) 「打开右侧监视器」向右撑开窗口 / 关闭同步收回（用户 2026-09 要求）----
  // 为什么值得单开一段：撑窗是**跨坐标系**的行为（CSS 像素 ↔ 物理像素），且撑不动时还得退回落位。
  // 写错的现象是"窗口确实变大了、但详情照样被挤"或者"高分屏下撑不够"—— 人眼很难判定。
  check(/function bleMonWindowGrowDelta\(curLogicalW, monLogicalW, availLogicalW, screenX\)/.test(html),
    '撑窗量抽成纯函数 bleMonWindowGrowDelta（便于无头断言）');
  {
    const sbG = { console };
    vm.createContext(sbG);
    vm.runInContext(extractFunction('bleMonWindowGrowDelta'), sbG);
    const d = sbG.bleMonWindowGrowDelta;
    // 常态：1047 窗口 + 380 监视器，屏幕 1920 → 整段撑开
    check(d(1047, 380, 1920, 0) === 380, '常态：按监视器宽度整段撑开', String(d(1047, 380, 1920, 0)));
    // 夹取：屏 1920、窗口左边距 600 → 可用 1320，只撑 273（不把窗口撑出屏幕右边）
    check(d(1047, 380, 1320, 0) === 273, '夹到屏幕可用宽（窗口不被撑出屏幕右边）', String(d(1047, 380, 1320, 0)));
    // 最大化：窗口宽 ≈ 可用宽 → 增量 0（于是不需要任何"是否最大化"的特判）
    check(d(1920, 380, 1920, 0) === 0,
      '窗口已占满可用宽（最大化）→ 增量为 0，交给 flex 收窄兜底', String(d(1920, 380, 1920, 0)));
    // ⚠️ 多屏：screenX 可能大于主屏可用宽（availWidth 只报主屏）—— 那时不能减免，
    // 否则上限算成负数、反而把用户的窗口压到最小
    check(d(1400, 380, 1920, 2400) === 380,
      '多屏（screenX 超出主屏宽）→ 不减免，绝不反过来缩窗口', String(d(1400, 380, 1920, 2400)));
    check(d(1047, 380, undefined, undefined) === 380,
      '拿不到屏幕信息 → 不夹取（宁可撑出去，也不要误缩）', String(d(1047, 380, undefined, undefined)));
    check(d(1047, 380, 900, 0) === 0,
      '可用宽比窗口最小宽还窄 → 不撑（不是把窗口缩了）', String(d(1047, 380, 900, 0)));
  }
  // ⚠️ `set_window_size` 收的是**物理像素**（后端 Size::Physical），而 .ble-monArea 的宽度是
  // CSS 像素：漏掉 × dpr 这步，150% 缩放下只撑出 2/3，监视器还是放不下。
  check(/invoke\('set_window_size', \{ width: Math\.round\(\(curLog \+ delta\) \* dpr\), height: physH \}\)/.test(html),
    '撑窗时把 CSS 像素换算成物理像素（× devicePixelRatio）');
  check(/invoke\('set_window_size', \{ width: Math\.round\(physW - delta \* dpr\), height: physH \}\)/.test(html),
    '收回时同样按 dpr 换算（两个方向必须对称）');
  check(/if \(!fromRestore\) growWindowForBleMon\(_bleMonWidth\);/.test(html),
    '只有用户主动打开才撑窗；配置恢复路径（fromRestore）不撑');
  check(/toggleBleMonitor\(true\);/.test(html),
    '启动恢复监视器走 toggleBleMonitor(true)（否则每启动一次就宽 380）');
  check(/if \(mid === _bleExtraMon\) \{[\s\S]{0,420}shrinkWindowForBleMon\(\);/.test(html),
    '关闭监视器时收回窗口宽度（所有关闭路径都经过 closeMonitor 这一处）');
  check(/var delta = _bleMonWinGrow;\s*_bleMonWinGrow = 0;\s*if \(delta <= 0\) return;/.test(html),
    '收回量用记录的 _bleMonWinGrow（**实际**撑开量），不是监视器宽度 —— 被夹取过时两者不等');
  check(/if \(_bleMonWinGrow > 0\) return;/.test(html), '重复撑窗有门闩（不会叠加越开越宽）');
  check(/if \(_bleExtraMon && monitors\[_bleExtraMon\]\) \{\s*closeMonitor\(_bleExtraMon\);\s*return;/.test(html),
    '已打开时再点即关闭（走与窗口 ✕ 相同的释放路径）');
  check(!/蓝牙页最多只能打开一个监视器/.test(html),
    '不再需要"最多一个"的提示：开关语义下不存在开第二个的路径');
  check(/function updateBleMonBtn\(\)/.test(html)
     && /btn\.classList\.toggle\('active', open\);/.test(html)
     && /btn\.title = open \? '关闭右侧串口监视器' : '打开右侧串口监视器';/.test(html),
    '顶栏按钮状态跟随开关（高亮 + 标题在"打开/关闭右侧串口监视器"间切换）');
  check(/if \(mid === _bleExtraMon\) \{[\s\S]{0,240}updateBleMonBtn\(\)/.test(html),
    '关闭后按钮状态复位');
  check(/顶栏「打开额外监视器」在蓝牙页是开关[\s\S]{0,80}updateBleMonBtn\(\);/.test(html),
    '进入蓝牙页时同步按钮状态');
  check(/addBtn\.classList\.remove\('active'\);/.test(html), '离开页面时清掉按钮高亮');  check(/createMonitorPane\(mid, '监视器 · 蓝牙日志', false\);/.test(html),
    '内嵌监视器以 closable=false 创建 → 不再生成多余的 ✕（由顶栏开关负责关闭）');
  check(/closable=false：不生成薄标题栏上的 ✕/.test(html), '该决定已在代码里写明理由');
  // 问题2：ADB/WSL 页禁用该按钮后，直接切到蓝牙页会残留禁用态（按钮点不动）
  check(/function updateBleMonBtn\(\) \{[\s\S]{0,200}btn\.style\.opacity = '';[\s\S]{0,80}btn\.style\.pointerEvents = '';/.test(html),
    '进入蓝牙页时把按钮重置为可用（清掉别页残留的禁用态）');
  check(/禁用态会残留 → 蓝牙页点不动（用户反馈的问题2）/.test(html), '修复理由已写在代码里');
  check(/addBtn\.style\.opacity = '0.4';[\s\S]{0,120}addBtn\.classList\.remove\('active'\);/.test(html),
    'ADB 页禁用时同时清掉蓝牙页可能留下的高亮');
  check(/addBtn\.style\.opacity = _wslRunning \? '' : '0\.4';[\s\S]{0,120}addBtn\.classList\.remove\('active'\);/.test(html),
    'WSL 页同样清掉高亮');
  check(/copyMonitorConfig\('main', mid, \{ skipPort: true \}\)/.test(html),
    '内嵌监视器继承主监视器设置但跳过端口（避免抢同一个串口）');
  check(/if \(opts && opts\.skipPort\) \{ delete cfg\.port; \}/.test(html), 'copyMonitorConfig 支持 skipPort');
  check(/monitors\[mid\]\.bleEmbedded = true/.test(html), '内嵌监视器打了 bleEmbedded 标记');
  check(/if \(mid === _bleExtraMon\) \{[\s\S]{0,240}bleArea\.classList\.remove\('active'\)/.test(html),
    'closeMonitor 收尾时清 _bleExtraMon 并收起监视器区（关闭后可再开）');
  check(/if \(m && m\.bleEmbedded\) return;/.test(html), 'collectConfig 不把内嵌监视器写进配置（不持久化）');
  check(!/蓝牙界面不可用/.test(html), '蓝牙页不再禁用「打开额外监视器」按钮');
  check(/var _bleExtraMon = null;/.test(html), '_bleExtraMon 已声明');

  // ---- 5k) 写入面板与发送卡片（2026-09：居中弹窗 → 详情右侧侧栏；单卡片 → 多卡片）----
  check(!/bleWriteChar/.test(html), '面板不再显示特征 UUID 副标题');
  check(!/bleWriteHint/.test(html) && !/ble-modal-hint/.test(html), '面板不再有独立提示行');
  check(!/ble-modal-label/.test(html), '面板不再有 Value 标签');
  check(!/ble-modal-sub/.test(html), '已清掉随之变成孤儿的 .ble-modal-sub 样式');
  check(/ble-writeModeSel/.test(html), '写响应/无响应选择器保留（现在是每张卡片各一份）');
  // 标题只区分特征/描述符 —— **目标印在每张卡片自己头上**（列表里各张卡片可以指向不同特征）
  check(/id="bleWriteTitle">写入特征值</.test(html), '标题默认「写入特征值」');
  check(/bleWriteTitle'\)[\s\S]{0,240}'写入描述符值'/.test(html), '描述符写入时标题变「写入描述符值」');
  check(!/id="bleWriteTarget"/.test(html) && !/ble-writePanel-uuid/.test(html),
    '面板标题后面**不再**挂目标特征（一张卡片一个特征，标题里只写一个就是说谎）');
  // 目标改印在每张卡片头上：短 UUID + 名称，完整值进 title（私有 128 位缩不掉）
  check(/function bleWriteTargetText\(uuid, name\)/.test(html)
     && /return name \? \(u \+ ' ' \+ name\) : u;/.test(html),
    '目标显示文本抽成纯函数 bleWriteTargetText（短 UUID + 名称）');
  check(/ble-writeCard-target" title="' \+ escapeHtml\(label\)/.test(html),
    '卡片头的目标带 title（完整值悬停可见）');
  // ⚠️ 私有 128 位 UUID 有 36 字符：不可收缩就会把卡片头撑破（用户 2026-09 截图实证）
  check(/\.ble-writeCard-target \{[^}]*min-width:0;[^}]*text-overflow:ellipsis;/.test(html),
    '卡片目标可收缩 + 省略号（否则 128 位 UUID 溢出卡片）');
  // **每张卡片单独关闭**（用户 2026-09 要求）
  check(/class="ble-writeCard-close" onclick="closeBleWriteCard\(this\)"/.test(html),
    '每张卡片头上有自己的关闭按钮（单独关这一张，别的照旧）');
  check(/\.ble-writePanel-body:empty::before/.test(html),
    '最后一张也关掉后给一句引导（不留一块空白）');
  check(/if \(inp && tgt && tgt\.kind === 'desc'[\s\S]{0,90}shortUuid\(tgt\.uuid\) === '2902'\)/.test(html),
    'placeholder 按目标动态设置（CCCD 给取值提示）');
  check(/支持 \\\\r \\\\n \\\\t 转义，HEX 形如 01 A0 FF/.test(html),
    '转义/HEX 提示在 placeholder 里');
  check(/CCCD：0100 开启通知，0200 开启指示，0000 关闭/.test(html), 'CCCD 的取值提示也在 placeholder 里');
  // ⚠️ 输入框由 id 改成 class：多张卡片同时存在时 id 必然重复
  check(/<textarea class="ble-modal-inp ble-writeValue" rows="3"/.test(html),
    '写入输入框是 textarea、3 行；且用 **class** 而不是 id');
  check(/\.ble-modal-inp \{[^}]*min-height:64px;/.test(html), '输入框有最小高度');
  check(/\.ble-modal-inp \{[^}]*resize:none;/.test(html), '输入框自身不可拖动调整');
  check(!/resize:vertical/.test(html), '已移除输入框的 resize:vertical');
  check(/if \(e\.key === 'Enter' && !e\.shiftKey\) \{[\s\S]{0,140}sendBleWriteCore\(/.test(html),
    'Enter 发送**本卡片**；Shift+Enter 交给 textarea 插入换行');

  // ---- 5k2) 多张发送卡片（用户 2026-09：**点一个新的发送特征就新增一张**，各自独立、不复制）----
  check(/id="bleWriteCards"/.test(html), '面板里是卡片**列表**容器 #bleWriteCards（不再是单张卡片）');
  check(!/id="bleWriteValue"/.test(html) && !/id="bleWriteAsDrop"/.test(html)
     && !/id="bleWriteLineEnd"/.test(html) && !/id="bleWriteSendBtn"/.test(html)
     && !/id="bleWriteModeRow"/.test(html),
    '卡片内控件全部去掉了 id（否则多卡片下就是"改 A 卡、发 B 卡"）');
  check(/function bleWriteCardInnerHtml\(targetLabel\)/.test(html), '卡片结构抽成模板函数');
  check(/function addBleWriteCard\(target\)/.test(html) && /card\._target = tgt \|\| null;/.test(html),
    '新建卡片时把目标**存在卡片自己身上**（card._target）—— 多张卡片可以指向不同特征');
  // ⚠️ 点「写入」= 新增一张卡片（用户 2026-09："点击新的发送特征就会新增"）；
  // 同一个目标重复点**不重复加**（否则连点两下图标就多出两张一模一样的空卡片）
  check(/var card = bleWriteCardForTarget\(uuid, kind, charUuid\) \|\| addBleWriteCardForTarget\(_bleWriteTarget\);/.test(html),
    '点「写入」图标：没有该目标的卡片就新增一张，已有就聚焦那张');
  check(/function bleWriteCardForTarget\(uuid, kind, charUuid\)/.test(html),
    '可按目标查已有卡片（避免重复加）');
  check(!/resetBleWriteCards/.test(html),
    '旧的"换目标就清空整个列表"已删除（各张卡片各自绑目标，不再需要清空）');
  // ⚠️ 用户 2026-09 明确"各自独立、**不复制**"：克隆函数必须**不存在**
  check(!/cloneBleWriteCard/.test(html), '卡片**不复制**上一张的内容与配置（克隆函数已删除）');
  // ⚠️ 用户 2026-09 要求**删掉**面板底部的「+ 新建卡片」按钮及其功能：
  // 卡片必须绑定目标特征才能发送，手动加出来的空卡片没有目标、发了也无处可去。
  // 现在新增卡片的入口**只有一个**：点特征行的「写入」图标。
  check(!/addBleWriteCardAndFocus/.test(html) && !/ble-writeAddBtn/.test(html)
     && !/ble-writePanel-foot/.test(html),
    '「+ 新建卡片」按钮、它的函数、以及那块 footer 已全部删除');
  check(/function addBleWriteCardForTarget\(target\)/.test(html)
     && /var card = addBleWriteCard\(target\);/.test(html),
    '新增卡片只走"按目标新建"这一条路（addBleWriteCardForTarget）');
  // ⚠️ 用户 2026-09 纠正："不是发送成功才会新加，而是点击新的发送特征就会新增"
  check(!/var onOk = function\(\) \{[\s\S]{0,700}addBleWriteCard/.test(html),
    '发送成功**不再**自动加卡片');
  check(/function focusBleWriteCard\(card\)/.test(html), '焦点/视野交给卡片抽成一个函数（三处共用）');
  check(/function closeBleWriteCard\(btnEl\)/.test(html)
     && /btnEl\.closest\('\.ble-writeCard'\)/.test(html),
    'closeBleWriteCard 按 closest 定位要关的那张卡片');
  // ⚠️ 关掉的正是"当前"那张时必须清掉指针，否则 bleWriteActiveCard() 会指向一个
  // 已经不在列表里的幽灵卡片 —— MCP 的 ble_write 会往它里面填值（看起来什么都没发生）
  check(/var wasFocus = \(card === _bleWriteCardFocus\);[\s\S]{0,140}if \(wasFocus\) _bleWriteCardFocus = null;/.test(html),
    '关掉"当前"卡片时清掉 _bleWriteCardFocus');
  check(/function bleWriteActiveCard\(\)/.test(html)
     && /if \(cards\[i\] === _bleWriteCardFocus\) return cards\[i\];/.test(html),
    '"当前卡片"优先用**最近点开的那张**（不能简单取最后一张 —— 已有卡片不会重复加）');
  check(/var tgt = card\._target;/.test(html) && /if \(!tgt \|\| !tgt\.uuid\)/.test(html),
    '发送时用**这张卡片自己**的目标（卡片没绑特征就如实说清，不拿别的卡片的目标顶上）');
  check(/function sendBleWriteCard\(btnEl\)/.test(html)
     && /btnEl\.closest\('\.ble-writeCard'\)/.test(html),
    '每张卡片自己的「发送」按钮按 closest 定位所属卡片');
  check(/function setBleWriteCardOpt\(card, kind, val\)/.test(html),
    '配置写入统一走 setBleWriteCardOpt（data-val + 文案 + 高亮三处一起改，不会只改一半）');
  check(/function bindBleWritePanelKeys\(\)/.test(html) && /panel\.addEventListener\('keydown'/.test(html),
    '键盘事件用一次**委托**绑在面板容器上（卡片动态增删，逐个绑必然漏）');
  check(/bindBleWritePanelKeys\(\);/.test(html), '蓝牙页初始化时就绑好委托');
  // ⚠️ 换了目标特征必须重建卡片：旧卡片里装的是写给**上一个**特征的数据
  // ⚠️ 这条契约 2026-09 被用户推翻了：原先"换目标就清空重建整个列表"，
  // 现在改成"**点一个新的发送特征就新增一张卡片**"（各张卡片自带目标，互不干扰）。
  // 断言跟着转向：不再是清空，而是"按目标查已有卡片 → 没有才新增"。
  check(!/sameTarget/.test(html) && !/resetBleWriteCards/.test(html),
    '旧的"换目标就清空重建"已彻底删除（改为按目标新增卡片）');
  {
    const sbC = { console };
    vm.createContext(sbC);
    vm.runInContext(extractObject('BLE_WRITE_OPT_KINDS'), sbC);
    const K = sbC.BLE_WRITE_OPT_KINDS;
    check(Object.keys(K).length === 3, '正好三种配置（方式 / 格式 / 行尾）', Object.keys(K).join(','));
    check(K.mode.labels.write === '写响应' && K.mode.labels.write_without_response === '无响应'
       && K.as.labels.text === '文本' && K.as.labels.hex === 'HEX'
       && K.lineEnd.labels.crlf === 'CRLF' && K.lineEnd.labels.lf === 'LF'
       && K.lineEnd.labels.cr === 'CR' && K.lineEnd.labels.none === '无',
      '每种取值的显示文案齐全（data-val ↔ 下拉里那行字一一对应）');
    check(K.mode.box === '.ble-writeModeSel' && K.as.box === '.ble-writeAsSel'
       && K.lineEnd.box === '.ble-writeLineEnd',
      '三个容器选择器与模板里的一致（写错一个就是配置静默失效）');
  }

  // ---- 5l) 发送面板的布局契约（2026-09 用户要求：挪到设备详情窗口右侧，且不与串口监视器冲突）----
  // 这一段是本次改动的**核心守护**：它把"谁该让位"钉死在 CSS 上 —— 光靠人眼看界面证不了，
  // 而且真出问题时（详情被挤成一条缝）界面看起来只是"有点窄"，不会报任何错。
  check(/<div class="ble-writePanel" id="bleWritePanel">/.test(html),
    '发送窗是侧栏面板 #bleWritePanel');
  check(!/id="bleWriteModal"/.test(html) && !/function bleWriteMaskPress/.test(html),
    '原居中弹窗那套（#bleWriteModal 遮罩 + 按下点判定）已整块删除，不留两套 UI');
  // 位置契约：详情 → 面板 → 串口监视器（顺序反了就不再是"详情右侧"）
  check(html.indexOf('id="ble-detail"') < html.indexOf('id="bleWritePanel"')
    && html.indexOf('id="bleWritePanel"') < html.indexOf('id="ble-monitorArea"'),
    'DOM 顺序 = 设备详情 → 发送面板 → 串口监视器（面板确实在详情右侧、监视器左侧）');
  check(/\.ble-writePanel \{ display:none; flex:0 1 340px; min-width:290px;/.test(html),
    '面板默认 340px、最小 290px（两行共用的 grid 要这个宽度才不折行）');
  check(/\.ble-writePanel\.show \{ display:flex; \}/.test(html), '面板靠 .show 类展开');
  check(/\.ble-detail \{ flex:1; min-width:260px;/.test(html),
    '设备详情有 260px 保底宽度（用户明确要求"详情保底"）');
  check(/\.ble-monArea \{ display:none; flex:0 1 380px; min-width:280px;/.test(html),
    '串口监视器改成**可收缩**（0 1）—— 这是"发送面板打开时它自动让位"的唯一机制');
  // ⚠️ 少了 .write-open 的 min-width，嵌套的 .ble-right 不会替内层喊话（外层 flex:1 的子容器
  // 不反映内层最小需求），于是"监视器让位"永远不触发，被挤成一条缝的反而是设备详情。
  check(/\.ble-right \{ flex:1; min-width:0; display:flex; flex-direction:row; \}/.test(html)
    && /\.ble-right\.write-open \{ min-width:550px; \}/.test(html),
    '.write-open 的 min-width = 详情 260 + 面板 290（这两个数必须与上面对齐）');
  check(/function showBleWritePanel\(on\) \{[\s\S]{0,320}classList\.toggle\('write-open', !!on\)/.test(html),
    '开关面板时同步挂/摘 .write-open（两个类必须一起变）');
  check(/function closeBleWritePanel\(\) \{[\s\S]{0,200}showBleWritePanel\(false\);/.test(html),
    '关闭面板走同一个开关函数（不会漏摘 .write-open）');
  // ⚠️ 用户 2026-09 选了"面板加宽、但**不撑窗**"：于是"最小窗口 + 监视器也开着"时**必然装不下**，
  // 兜底只能是 .ble-body 的横向滚动 —— 少了它，被压成一条缝的是设备详情（而且不报任何错）。
  check((288 + 5 + 260 + 290 + 280 + 5) > 1047,
    '确认这个取舍：面板 290 + 详情 260 + 监视器 280 在最小窗口 1047 下装不下');
  check(/\.ble-body \{[^}]*overflow-x:auto/.test(html),
    '装不下时由 .ble-body 横向滚动兜底（宁可滚动，也不挤设备详情）');
  // 面板让位靠 CSS 收窄，**绝不 closeMonitor** —— 那会释放串口、丢掉用户的监视器会话
  check(!/function showBleWritePanel\(on\) \{[\s\S]{0,300}closeMonitor/.test(html),
    '开关面板绝不关掉串口监视器（只让它收窄，串口与会话都留着）');
  // 用户拖过监视器宽度之后它仍须可收缩，否则一拖就又把详情挤爆
  check(/area\.style\.flex = '0 1 ' \+ finalW \+ 'px';/.test(html),
    '监视器拖拽写回的是 0 1（可收缩），不是 0 0');

  // ---- 5l2) 发送面板里的控件（原弹窗那套控件的 id/类沿用，别丢）----
  check(/\.ble-modal-grip \{ position:absolute; right:2px; bottom:2px;/.test(html) && /pointer-events:none/.test(html),
    '右下角手柄提示仍在（OTA / 配对弹窗还在用它）');
  check(!/ble-modal-close/.test(html), '多余的 ✕ 关闭按钮已删除（面板自带一个 .ble-writePanel-close）');
  check(/\.ble-writePanel-close \{/.test(html), '侧栏面板自带关闭按钮（没有遮罩可点了，必须留一个明确出口）');

  // ---- 5l3) `.ble-modal` 通用弹窗外观（发送窗自 2026-09 起不再用它，但 OTA / 配对 / MCP 三个仍在用）----
  check(/\.ble-modal \{[^}]*resize:both;/.test(html), '弹窗本体可拖动调整大小（原生 resize:both）');
  check(/\.ble-modal \{[^}]*overflow:hidden;/.test(html), 'resize 需 overflow 非 visible，弹窗已满足');
  check(/\.ble-modal \{[^}]*min-width:320px; min-height:180px;/.test(html), '弹窗有最小尺寸（拖不没）');
  check(/\.ble-modal \{[^}]*max-height:calc\(100vh - 40px\)/.test(html), '弹窗有最大高度（不超出屏幕）');
  check(/\.ble-modal-body \{ padding:14px; flex:1; min-height:0; display:flex; \}/.test(html),
    '内容随窗口伸缩：body 吃掉剩余高度');

  // ---- 5m) 三配置**横向并排**（用户 2026-09 要求）+ 行尾继续沿用串口那套 ----
  check(/class="sel ble-writeLineEnd"/.test(html), '卡片里有行尾下拉 .ble-writeLineEnd（class 而非 id）');
  check(/<span class="ble-write-label">行尾<\/span>/.test(html), '行尾控件带「行尾」标签');
  check(/<span class="ble-write-label">方式<\/span>/.test(html)
     && /<span class="ble-write-label">格式<\/span>/.test(html)
     && /<span class="ble-write-label">行尾<\/span>/.test(html),
    '方式/格式/行尾 三个标签都保留（用户 2026-09 明确要标签）');
  // 注意「方式」那一行是 `class="ble-write-row ble-writeModeRow"`，所以模式**不能带收尾引号**
  check((html.match(/class="ble-write-row/g) || []).length === 3, '三行结构一致（.ble-write-row）',
    String((html.match(/class="ble-write-row/g) || []).length));
  check(/\.ble-write-label \{[^}]*width:22px; text-align:right;/.test(html), '标签定宽右对齐');
  // ⚠️ 两行控件**共用同一个 grid**（3 列 × 2 行）—— 这是"底行与上一行对齐"的**唯一**做法：
  // 两行各自 flex 时，列边界靠各自内容算，怎么调（等分 / 自适应 / 整行居中）都对不上
  // （用户 2026-09 截图："都没有和上一行对齐"）。
  check(/\.ble-writeCard-rows \{ display:grid; align-items:center; gap:8px 10px;/.test(html)
     && /grid-template-columns:minmax\(0,auto\) minmax\(0,auto\) minmax\(0,auto\);/.test(html),
    '两行共用同一个 grid（3 列，列宽 minmax(0,auto) 可按内容收缩）');
  check(/\.ble-write-row \{ display:flex; align-items:center; gap:4px; min-width:0; \}/.test(html),
    '每格内部是「标签 + 下拉」（列宽交给 grid，不再各自 flex:1）');
  check(/\.ble-write-row \.send-as,\s*\.ble-write-row \.sel \{ flex:1; min-width:0;/.test(html),
    '下拉在格内自适应（原写死 width:68px，面板一收窄就整体溢出）');
  check(/\.ble-writeCard \{/.test(html) && /\.ble-writeCard-rows \{/.test(html)
     && /\.ble-writeCard-resize \{/.test(html),
    '卡片本体、两行 grid、底部边框（高度拖拽区）都有样式');

  // ---- 拖**卡片底部边框**调节高度（用户 2026-09：不是 icon 按钮，就是底部那条边）----
  check(/class="ble-writeCard-resize" onmousedown="startBleWriteCardResize\(event, this\)"/.test(html),
    '卡片底边就是拖拽区（模板里是最后一项，不带任何 icon 文字）');
  check(!/ble-writeCard-grip/.test(html), '旧的 ↕ icon 手柄已删除（用户明确不要 icon 按钮）');
  // ⚠️ 负 margin 把它顶到卡片真正的下边缘 —— 没有它，这条带子会浮在 padding 里，
  // 看着是"卡片里多了一条线"，而不是"卡片的下边框"。
  check(/\.ble-writeCard-resize \{[^}]*margin:2px -10px -10px;/.test(html),
    '底边拖拽带贴住卡片左右下边缘（负 margin 吃掉 padding）');
  check(/\.ble-writeCard-resize \{[^}]*cursor:ns-resize;/.test(html),
    '底边光标 ns-resize（明示上下拖）');
  // ⚠️ 先是 6px，用户 2026-09 反馈"太粗了"（一条亮色横带太抢眼）→ 3px。
  // 细了之后中不住，所以热区靠伪元素上下外扩（视觉仍是细边）。
  check(/\.ble-writeCard-resize \{[^}]*height:3px;/.test(html),
    '底边只有 3px 粗（用户反馈 6px 太粗）');
  check(/\.ble-writeCard-resize::before \{[^}]*top:-4px; bottom:-4px;/.test(html),
    '3px 的细边靠伪元素把**热区**上下外扩 4px（否则拖不中）');
  check(/\.ble-writeCard-resize:hover, \.ble-writeCard-resize\.dragging \{ background:var\(--split-line\); \}/.test(html)
     && /edgeEl\.classList\.add\('dragging'\)/.test(html),
    '悬停/拖动时底边高亮（与分栏手柄同一套观感）');
  check(/function startBleWriteCardResize\(e, edgeEl\)/.test(html)
     && /edgeEl\.closest\('\.ble-writeCard'\)/.test(html),
    '拖拽按 closest 找到所属卡片（改的是**这张卡片**的高度）');
  check(/card\.style\.height = clampBleWriteCardH\(startH \+ \(ev\.clientY - startY\)\) \+ 'px';/.test(html),
    '拖动时按鼠标位移改卡片高度，并夹取到上下限');
  check(/card\.classList\.add\('sized'\)/.test(html)
     && /\.ble-writeCard\.sized \.ble-modal-inp \{ flex:1 1 auto; \}/.test(html),
    '拖过高度后输入框吸收多余空间（否则卡片高了、输入框还是 3 行，下面一片空白）');

  // ---- 连续发送（用户 2026-09：放在「发送」左侧，间隔可调，单位 ms）----
  check(/class="ble-writeRepeatMs" type="number" min="20" max="60000" value="1000"/.test(html),
    '间隔输入框在（number，带上下限与默认 1000ms）');
  check(html.indexOf('class="ble-writeRepeatMs"') < html.indexOf('class="ble-modal-btn primary ble-writeCard-send"'),
    '连续发送的控件都在「发送」按钮**左侧**（DOM 顺序）');
  check(/class="ble-writeRepeatUnit">ms</.test(html), '间隔输入框旁边标了单位 ms');
  // ⚠️ 底行必须**左对齐 + 「发送」margin-left:auto**：
  // 用 justify-content:flex-end 会让整行控件浮在右边、左边缘与上面几行对不齐
  // （用户 2026-09 截图："控件都没有对齐"）。
  check(html.indexOf('class="ble-writeFootL"') < html.indexOf('class="ble-writeFootC"')
     && html.indexOf('class="ble-writeFootC"') < html.indexOf('class="ble-writeFootR"'),
    '底行是三段式：L(开关) → C(间隔) → R(发送)');
  // ⚠️ 第 2 行的三格与第 1 行**同处一个 grid**，所以逐列对齐是网格本身保证的。
  // 但格**内部**还要各自占满：第 3 列尤其明显 —— 只做右对齐时，`发送` 的左边缘
  // 与上一行「行尾」标签差着 40 多像素（用户 2026-09 截图："要与上一行的控件对齐"）。
  check(/\.ble-writeFootL \{ display:flex; align-items:center; min-width:0; \}/.test(html)
     && /\.ble-writeFootC \{ display:flex; align-items:center; min-width:0; \}/.test(html)
     && /\.ble-writeFootR \{ display:flex; align-items:center; min-width:0; \}/.test(html)
     && /\.ble-writeCard-send \{ flex:1; \}/.test(html),
    '「发送」撑满第 3 列（左缘对齐「行尾」标签、右缘对齐「CRLF」下拉）');
  check(!/\.ble-writeFootR \{[^}]*justify-content:flex-end/.test(html),
    '第 3 列不再只做右对齐（那样左边缘差 40 多像素）');
  check(!/\.ble-writeCard-send \{ margin-left:auto; \}/.test(html),
    '「发送」不用 margin-left:auto（第 3 格已用 justify-content:flex-end 贴右）');
  // 「间隔」标签 + 「循环发送」文案（用户 2026-09 要求）
  check(/<span class="ble-writeRepeatCaption">间隔<\/span>/.test(html),
    '中间那格有「间隔」标签');
  check(/<span class="ble-writeRepeatLabel">循环发送<\/span>/.test(html),
    '开关的文本是「循环发送」');
  check(!/>连续</.test(html), '旧的「连续」文案已改掉');
  check(!/>时间间隔</.test(html), '「时间间隔」已精简成「间隔」');
  check(/\.ble-writeRepeatCaption \{[^}]*font-size:11px; color:var\(--text-d\);/.test(html),
    '「间隔」标签与三配置的标签同款（11px 次要色，一眼是一类东西）');
  check(html.indexOf('class="ble-writeRepeatSwitch"') < html.indexOf('class="ble-writeRepeatInterval"'),
    '「连续」文本与开关在最左（在时间间隔之前）');
  // ⚠️ **组内紧、组间松**：底行 4 个元素、三配置 6 个元素，间距一样的话就是一片（用户 2026-09
  // 截图："这么凌乱"）。所以「间隔+ms」要包成一个组，三配置的标签↔下拉也要比组↔组更近。
  check(/\.ble-writeRepeatInterval \{ display:inline-flex; align-items:center; gap:4px; flex-shrink:0; \}/.test(html)
     && /<span class="ble-writeRepeatInterval">/.test(html),
    '「间隔 + ms」包成一个视觉组（组内 4px）');
  check(/\.ble-writeCard-rows \{[^}]*gap:8px 10px;/.test(html)
     && /\.ble-write-row \{[^}]*gap:4px;/.test(html),
    '两行 grid 的列距 10px、格内（标签↔下拉）4px（组内紧、组间松）');
  // ⚠️ `input[type=number]` 的宽度必须按"5 位数 + 内边距"给，并**关掉原生微调箭头**：
  // 46px + 箭头占位会把 `1000` 显示成 `10€`（用户 2026-09 截图："时间显示不全"）。
  check(/\.ble-writeRepeatMs \{ width:54px;/.test(html),
    '间隔输入框够宽（54px，能显示 5 位数 60000）');
  check(/\.ble-writeRepeatMs::-webkit-inner-spin-button \{ -webkit-appearance:none; appearance:none; margin:0; \}/.test(html)
     && /\.ble-writeRepeatMs \{[^}]*appearance:textfield;/.test(html),
    '关掉数字框的原生微调箭头（它白占 ~16px，正是把数字挤出去的那部分）');
  // ⚠️ 它是个**无限循环写设备**的开关：不加 data-mcp-skip，AI 一句 ui_click 就拨开了
  check(/class="ble-writeRepeatSwitch" role="switch" aria-checked="false" data-mcp-skip="1"/.test(html),
    '「连续发送」是滑动开关（role=switch + aria-checked），并带 data-mcp-skip（不能让 ui_click 点到）');
  check(/\.ble-writeRepeatSwitch\.on \.ble-writeRepeatTrack \{ background:var\(--accent-focus\); border-color:var\(--accent-focus\); \}/.test(html)
     && /\.ble-writeRepeatSwitch\.on \.ble-writeRepeatThumb \{ left:18px; \}/.test(html),
    '开关靠 .on 类切换 track 颜色与 thumb 位置');
  // ⚠️ track 不能抄顶栏主题开关的 `--border`：顶栏底色是 --toolbar-bg，卡片底色是 --input-bg，
  // 那点对比在卡片里等于没有 —— 用户 2026-09 截图里只剩一个白点、看不出是开关。
  check(/\.ble-writeRepeatTrack \{[^}]*background:var\(--editor-bg\);/.test(html)
     && /\.ble-writeRepeatTrack \{[^}]*border:1px solid var\(--border-h\);/.test(html),
    'track 在卡片底色上看得见（更深的 --editor-bg + 一道边框）');
  check(/function setBleWriteRepeatSwitch\(card, on\)/.test(html)
     && /setAttribute\('aria-checked', on \? 'true' : 'false'\)/.test(html),
    '开与关都走同一个 setter（含 aria-checked —— 只改一半会让读屏/自动化看到错的状态）');
  check(!/ble-writeRepeatBtn/.test(html), '旧的「连续发送/停止」按钮已删除（用户要的是滑动开关）');
  check(/ble_write_repeat: '/.test(html),
    '已在 MCP_SKIP_NO_TOOL 里登记并写明理由（数量对账断言会核）');
  check(/function clampBleRepeatMs\(v\)/.test(html), '间隔夹取抽成纯函数');
  check(Number((/var BLE_REPEAT_MS_MIN = (\d+);/.exec(html) || [0, 0])[1]) >= 20,
    '间隔下限 ≥ 20ms（再小就不是"连续发送"，而是把 BLE 写请求打成洪水）',
    (/var BLE_REPEAT_MS_MIN = (\d+);/.exec(html) || [0, '?'])[1]);
  // 连发期间锁输入（用户 2026-09 要求）
  check(/function setBleWriteCardLocked\(card, locked\)/.test(html)
     && /inp\.disabled = locked;/.test(html) && /ms\.disabled = locked;/.test(html),
    '连发期间锁住正文与间隔输入框（disabled = 真锁，不只是变灰）');
  check(/\.ble-writeCard\.repeating \.send-as,\s*\.ble-writeCard\.repeating \.sel \{ pointer-events:none; opacity:\.6; \}/.test(html),
    '连发期间三个配置下拉也拦掉（div 不能用 disabled，只能 pointer-events）');
  check(/setBleWriteCardLocked\(card, true\);/.test(html)
     && /function stopBleWriteRepeat\(card\) \{[\s\S]{0,400}setBleWriteCardLocked\(card, false\);/.test(html),
    '开始锁、停止解锁（锁/解锁成对）');
  // ⚠️ 停止路径**四处都要接上**：漏一处留下的就是"对着设备无限写"的定时器
  check(/function stopBleWriteRepeat\(card\)/.test(html)
     && /setBleWriteCardLocked\(card, false\);/.test(html),
    '「停止」与"解锁"在同一个函数里（任何停止路径都不会留"停了但还锁着"）');
  check(/stopBleWriteRepeat\(card\);[\s\S]{0,140}var wasFocus/.test(html),
    '① 单独关掉卡片时先停连发（在摘 DOM 之前）');
  check(/function closeBleWritePanel\(\) \{[\s\S]{0,200}stopAllBleWriteRepeats\(\);/.test(html),
    '② 关闭面板时全停');
  check(/stopAllBleWriteRepeats\(\);[\s\S]{0,200}if \(prevAddr\)/.test(html),
    '③ 设备断开（切页回来才发现那条路）也停 —— 它不关面板，只靠 ② 会漏');
  check(/if \(r && r\.ok\) return;[\s\S]{0,200}stopBleWriteRepeat\(card\);/.test(html),
    '④ 发送失败即自愈停止（并把原因写进日志）');
  check(/if \(typeof card\.isConnected === 'boolean' && !card\.isConnected\)/.test(html),
    '每一轮都重新判断卡片是否还在 DOM 里（被关掉的卡片不能继续跑）');
  // 输入框自身**仍然不可拖**：两个拖拽入口会互相打架（断言见 5k 段的 resize:none）
  check(/\.ble-modal-inp \{[^}]*resize:none;/.test(html), '输入框自身仍不可拖（只留卡片手柄一个入口）');
  {
    const sbH2 = { console };
    vm.createContext(sbH2);
    vm.runInContext([
      /var BLE_WRITE_CARD_MIN_H = \d+;/.exec(html)[0],
      /var BLE_WRITE_CARD_MAX_H = \d+;/.exec(html)[0],
      extractFunction('clampBleWriteCardH'),
    ].join('\n'), sbH2);
    const c = sbH2.clampBleWriteCardH;
    check(c(200) === 200, '高度正常值原样通过', String(c(200)));
    check(c(10) === sbH2.BLE_WRITE_CARD_MIN_H, '拖太矮 → 夹到下限（三配置那行还塞得下）', String(c(10)));
    check(c(99999) === sbH2.BLE_WRITE_CARD_MAX_H, '拖太高 → 夹到上限（不比面板还高）', String(c(99999)));
    check(c(NaN) === sbH2.BLE_WRITE_CARD_MIN_H && c(undefined) === sbH2.BLE_WRITE_CARD_MIN_H,
      '读到无效高度 → 回落下限（NaN 高度会让整张卡片消失）');
    check(sbH2.BLE_WRITE_CARD_MIN_H >= 150, '下限至少 150px（再矮三配置与按钮就挤成一团）',
      String(sbH2.BLE_WRITE_CARD_MIN_H));
  }
  // ⚠️ 输入框必须与卡片**不同底色**才看得出外框：同色时哪怕写了 border，深色主题下也只是
  // 一块没有边界的区域（用户 2026-09 截图："卡片的输入框没有外框显示"）。
  check(/\.ble-writeCard \.ble-modal-inp \{ flex:0 0 auto; background:var\(--editor-bg\); \}/.test(html),
    '卡片输入框与卡片底色不同（有可见外框）');
  check(!/ble-write-le-label/.test(html), '旧的 .ble-write-le 结构已清理');
  check(/if \(modeRow\) modeRow\.style\.visibility = \(modes\.length > 1\) \? '' : 'hidden';/.test(html),
    '单写入方式时隐藏「方式」那一格（必须用 visibility —— display:none 会让 grid 列错位）');
  const mLe = html.slice(html.indexOf('class="sel ble-writeLineEnd"'),
                         html.indexOf('class="sel ble-writeLineEnd"') + 1000);
  check(['crlf', 'lf', 'cr', 'none'].every((v) => mLe.indexOf('data-val="' + v + '"') > 0),
    '行尾取值与串口监视器一致：CRLF / LF / CR / 无');
  const sb12 = { console };
  vm.createContext(sb12);
  vm.runInContext(extractFunction('leEscOf'), sb12);
  check(sb12.leEscOf('crlf') === '\\r\\n' && sb12.leEscOf('lf') === '\\n'
     && sb12.leEscOf('cr') === '\\r' && sb12.leEscOf('none') === '',
    'leEscOf 映射与串口 leStr 语义一致', JSON.stringify([sb12.leEscOf('crlf'), sb12.leEscOf('lf'), sb12.leEscOf('cr'), sb12.leEscOf('none')]));
  check(sb12.leEscOf(undefined) === '' && sb12.leEscOf('bogus') === '',
    '未取到值时不追加（不会写入垃圾字节）');
  check(/var payload = hexMode \? text : \(text \+ leEscOf\(leVal\)\);/.test(html),
    '发送时按行尾拼接：仅文本模式追加（HEX 不追加，与串口一致）');
  check(/var leVal = leBox \? \(leBox\.getAttribute\('data-val'\) \|\| 'crlf'\) : 'crlf';/.test(html),
    '读不到控件时回退 crlf（与串口默认一致）');
  check(/leLog: \(hexMode \|\| leVal === 'none'\) \? '' : ' · 行尾 ' \+ leVal\.toUpperCase\(\)/.test(html),
    '日志里标明追加的行尾');
  check((html.match(/\+ leLog \+/g) || []).length === 2, '特征与描述符两条发送日志都带上行尾信息');
  // 两种用途（特征 / 描述符）共用同一份**卡片**内容解析
  check(/function bleWriteCardInput\(card\)/.test(html), '卡片内容解析抽成共用函数 bleWriteCardInput(card)');
  check(/var r = bleWriteCardInput\(card\);/.test(html), '发送走共用解析，且解析的是**这张**卡片');
  check(/var hexMode = !!asBox && asBox\.getAttribute\('data-val'\) === 'hex';/.test(html),
    '格式从容器 data-val 读（不再看下拉里的那行字 —— 多卡片各有一份）');
  check(/var modeVal = modeBox \? \(modeBox\.getAttribute\('data-val'\) \|\| 'write'\) : 'write';/.test(html),
    '写入方式从**这张卡片**读（原来读全局 _bleWriteTarget.mode）');
  check(!/_bleWriteTarget\.mode\b/.test(html), '全局 mode 已废弃（多卡片下它必然张冠李戴）');

  // ---- 5j) 内嵌监视器的宽度拖拽（用户反馈「向左拖动失效」：原来根本没做拖拽）----
  check(/id="ble-monResize"/.test(html) && /title="拖动调节宽度"/.test(html), '监视器区有宽度拖拽手柄');
  check(/\.ble-mon-resize \{ width:5px; cursor:col-resize;/.test(html),
    '手柄是 5px 宽的 col-resize 手柄（与 WSL 页 .wsl-mon-resize 同风格）');
  check(/\.ble-mon-resize:hover, \.ble-mon-resize\.dragging \{ background:var\(--split-line\); \}/.test(html),
    '悬停/拖拽时手柄高亮为主题分割线色');
  check(/function initBleMonResize\(\)/.test(html) && /initBleMonResize\(\);/.test(html),
    'initBleMonResize 已实现并在蓝牙页初始化时绑定');
  check(/document\.removeEventListener\('mousemove', onMouseMove\)/.test(html),
    '松手时移除 document 级监听（不泄漏）');
  // ⚠️ 必须是 `0 1`：`0 0` 会把宽度钉死，"发送面板打开时监视器让位"就永远不触发，
  // 被挤成一条缝的会是设备详情（见上面 5l 那一段）
  check(/area\.style\.flex = '0 1 ' \+ finalW \+ 'px';/.test(html),
    '松手后写回的是**可收缩**的 flex-basis（0 1 —— 窗口缩小时仍能自动收窄）');
  const sb11 = { console };
  vm.createContext(sb11);
  vm.runInContext(extractFunction('clampBleMonWidth'), sb11);
  check(sb11.clampBleMonWidth(380, 1000, 900, 1367) === 480, '向左拖 100px → 变宽 100px',
    String(sb11.clampBleMonWidth(380, 1000, 900, 1367)));
  check(sb11.clampBleMonWidth(380, 1000, 1300, 1367) === 280, '向右拖过头 → 收窄到下限 280',
    String(sb11.clampBleMonWidth(380, 1000, 1300, 1367)));
  check(sb11.clampBleMonWidth(380, 1000, 0, 1367) === Math.round(1367 * 0.46),
    '向左拖过头 → 卡在上限 46% 视口', String(sb11.clampBleMonWidth(380, 1000, 0, 1367)));
  check(sb11.clampBleMonWidth(380, 1000, 900, 0) === 280, '视口宽度为 0 时不炸：夹到下限 280',
    String(sb11.clampBleMonWidth(380, 1000, 900, 0)));
  check(sb11.clampBleMonWidth(280, 1000, 1000, 1367) === 280, '已经在下限时向右拖不再变窄');
  check(sb11.clampBleMonWidth(380, 1000, 1000, 1367) === 380, '原地不拖保持原宽');

  // ---- 5e-3) 服务行右侧标签：识别到类型不标，识别不到统一 Custom Service ----
  const sb9 = { console };
  vm.createContext(sb9);
  vm.runInContext([
    extractObject('BLE_SVC_NAMES'), extractFunction('shortUuid'), extractFunction('renderBleServiceRow'),
  ].join('\n'), sb9);
  const rowStd = sb9.renderBleServiceRow({ uuid: '00001800-0000-1000-8000-00805f9b34fb', primary: true });
  // ⚠️ 名称本身不再写死在断言里：表是**生成的**（SIG 官方数据），照抄名字的断言迟早会过期。
  check(rowStd.indexOf(sb9.BLE_SVC_NAMES['1800']) > 0,
    '标准服务 0x1800 显示名称表里的名字', sb9.BLE_SVC_NAMES['1800']);
  check(rowStd.indexOf('Custom Service') < 0, '标准服务不打 Custom Service 标签');
  check(rowStd.indexOf('>Service</span>') < 0, '不再出现无信息量的固定 "Service" 标签');
  const rowCustom = sb9.renderBleServiceRow({ uuid: '00010203-0405-0607-0809-0a0b0c0d1912', primary: true });
  check(rowCustom.indexOf('Custom Service') > 0, '自定义 128 位服务标 Custom Service', 'HEPPYd 服务');
  check(rowCustom.indexOf('ble-svc-name') < 0, '自定义服务左侧不显示名称');
  check(!!sb9.BLE_SVC_NAMES['1809'] && !!sb9.BLE_SVC_NAMES['1812'],
    '名称表覆盖常见标准服务（0x1809 体温计 / 0x1812 HID）');
  check(!sb9.BLE_SVC_NAMES['FF00'], '已移除泛化的 FF00=Vendor（按厂商私有处理，标 Custom Service）');
  check(rowStd.indexOf('class="ble-svc-type" title="' + sb9.BLE_SVC_NAMES['1800'] + '">'
        + sb9.BLE_SVC_NAMES['1800'] + '</span>') > 0,
    '标准服务的名称落在最右的类型位上（同一元素）');
  check(/class="ble-svc-type" title="Custom Service">Custom Service</.test(rowCustom),
    '未识别服务在最右显示 Custom Service（同一元素、同一位置）');  const rowVendor = sb9.renderBleServiceRow({ uuid: '0000ff00-0000-1000-8000-00805f9b34fb', primary: true });
  check(rowVendor.indexOf('Custom Service') > 0, '0xFF00 归为 Custom Service（不是标准 SIG 服务）');
  check(sb9.renderBleServiceRow({ uuid: '00001800-0000-1000-8000-00805f9b34fb', primary: false })
        .indexOf('>S</span>') > 0, '从服务标记为 S');

  // ---- 5e-4) 名称表本身：**生成文件**（SIG 官方数据），不再是手写的 9 条 ----
  // 背景：用户问"这个表足够完整吗"——手写表只有 9 条特征，而 SIG 公报的有 512 条，
  // 且没法跟进更新。所以搬进 src/js/81-ble-uuids.js，由 .walkthrough/gen_ble_uuids.js 生成。
  {
    const svcBlock = extractObject('BLE_SVC_NAMES');
    const chrBlock = extractObject('BLE_CHAR_NAMES');
    const countKeys = (b) => (b.match(/^    '[0-9A-F]{4}'/gm) || []).length
      + (b.match(/^    '[0-9A-F-]{36}'/gm) || []).length;
    const gen = { svc: countKeys(svcBlock), chr: countKeys(chrBlock) };
    check(/本文件由 `\.walkthrough\/gen_ble_uuids\.js` \*\*生成\*\*/.test(html),
      '表是生成文件（文件头写明"别手改"）—— 不是手写死在 81-ble.js 里');
    // "别再手写回去"要针对 **81-ble.js 这个文件本身**看：内联后的 html 里当然有这两张表
    // （它们来自生成文件）。加载顺序也一样要守：表必须在 81-ble.js 之前（渲染时要查）。
    {
      const bleSrc = fs.readFileSync(path.join(root, 'src', 'js', '81-ble.js'), 'utf8');
      check(!/var BLE_CHAR_NAMES/.test(bleSrc) && !/var BLE_SVC_NAMES/.test(bleSrc),
        '81-ble.js 里不再手写这两张表（防有人又抄回去）');
      check(html.indexOf('var BLE_SVC_NAMES = {') < html.indexOf('function renderBleServiceRow('),
        '生成文件在 81-ble.js 之前加载（index.html 的标签顺序）');
    }
    check(gen.svc >= 76 && gen.chr >= 500, '表是完整的（SIG 官方：服务 ≥76 条、特征 ≥500 条）', JSON.stringify(gen));
    check(/'1800': 'GAP'/.test(svcBlock) && /'180A': 'Device Information'/.test(svcBlock)
      && /'FE59': 'Nordic DFU'/.test(svcBlock) && /'6E400001-B5A3-F393-E0A9-E50E24DCCA9E': 'Nordic UART'/.test(svcBlock),
      '服务表锚点：1800=GAP / 180A=Device Information（SIG 官方名）；两条非 SIG 补遗原样保留');
    check(/'2A00': 'Device Name'/.test(chrBlock) && /'2A24': 'Model Number String'/.test(chrBlock)
      && /'2A26': 'Firmware Revision String'/.test(chrBlock),
      '特征表锚点：2A00 Device Name / 2A24 Model Number String / 2A26 Firmware Revision String');
    check(/'2A2B': 'Current Time'/.test(chrBlock) && /'2A0F': 'Local Time Information'/.test(chrBlock)
      && /'2A14': 'Reference Time Information'/.test(chrBlock),
      'CTS 三件套必须在表里（界面/MCP 的 CTS 那条链路靠它们认特征）');
    check(/'2B8C': 'CO2 Concentration'/.test(chrBlock),
      '规范文档里的排版标记已拍平（CO\\textsubscript{2} → CO2）');
    check(/var typeName = BLE_SVC_NAMES\[su\] \|\| 'Custom Service';/.test(html),
      '兜底那行**原样保留**（用户 2026-09 明确要求：Custom Service 不要改动）');
  }

  // ---- 5f) 已连接设备不在扫描列表里时，仍要补进列表 ----
  // （复现路径：经「保留外设对象」重连的设备不在适配器表内 → ble_get_devices 不含它
  //   → 切页回来 refreshBleDevices 后列表里没有它 → 右侧详情空掉）
  const mkRefresh = (devs, connAddr, connInfo) => {
    const s = { console, _bleDevices: [], _bleConnInfo: connInfo || null, _bleConnAddr: null, _bleSelected: null };
    s.renderBleDeviceList = () => {}; s.renderBleDetail = () => {};
    s.invoke = (cmd) => Promise.resolve(cmd === 'ble_get_devices' ? devs : connAddr);
    vm.createContext(s);
    vm.runInContext(extractFunction('refreshBleDevices'), s);
    return s;
  };
  const sr = mkRefresh([{ address: 'AA:BB:CC:DD:EE:01', local_name: '其它设备', rssi: -70 }],
    'CC:DD:EE:FF:00:11', { address: 'CC:DD:EE:FF:00:11', name: '我的设备', rssi: -55, deviceType: 'apple' });
  sr.refreshBleDevices();
  await new Promise((r) => setTimeout(r, 20));
  const stub = sr._bleDevices.filter((d) => d.address === 'CC:DD:EE:FF:00:11')[0];
  check(!!stub, '已连接但不在扫描结果里的设备被补进列表');
  check(!!stub && stub.connected === true && stub.name === '我的设备',
    '补进的条目带 connected 与已知名称', stub && (stub.name + '/' + stub.connected));
  check(sr._bleSelected === 'CC:DD:EE:FF:00:11', '补进后选中项落在已连接设备');
  const sr2 = mkRefresh([{ address: 'AA:BB:CC:DD:EE:01', local_name: '设备A', rssi: -70 }], null, null);
  sr2.refreshBleDevices();
  await new Promise((r) => setTimeout(r, 20));
  check(sr2._bleDevices.length === 1 && sr2._bleDevices[0].address === 'AA:BB:CC:DD:EE:01',
    '未连接时不额外补条目（不污染列表）', String(sr2._bleDevices.length));

  // ---- 5g) 设备主动断开：界面要立刻切成未连接（靠 RSSI 轮询回报 connected=false）----
  check(/if \(info\.connected === false\) \{ onBleLinkLost\(\); return; \}/.test(html),
    'RSSI 轮询检测到链路断开时调用 onBleLinkLost');
  const sb6 = {
    console, _bleConnAddr: 'CC:DD:EE:FF:00:11', _bleConnInfo: { address: 'CC:DD:EE:FF:00:11' },
    _bleServices: [{ uuid: 'AAAA' }], _bleSubs: { 'AAAA::notify': true }, _bleSelected: 'CC:DD:EE:FF:00:11',
    _bleDevices: [{ address: 'CC:DD:EE:FF:00:11', connected: true }],
    _bleLog: [], _bleLogMax: 400, _bleLogSeq: 0, _toasts: [], _stopped: 0,
    document: { getElementById: () => null },
  };
  sb6.stopBleNotifyPoll = () => {};
  sb6.stopBleRssiPoll = () => { sb6._stopped++; };
  sb6.closeBleWritePanel = () => {};
  sb6.bleOtaSyncTarget = () => {};   // 跨文件（84-ble-ota.js）：断开时要刷新 OTA 弹窗的目标设备
  sb6.showToast = (m, t) => sb6._toasts.push(t);
  sb6.renderBleDeviceList = () => {};
  sb6.renderBleDetail = () => {};
  vm.createContext(sb6);
  vm.runInContext(['bleLogEntry', 'bleLogRecord', 'logBle', 'renderBleLog', 'clearBleLog', 'onBleLinkLost'].map(extractFunction).join('\n'), sb6);
  sb6.onBleLinkLost();
  check(sb6._bleConnAddr === null && sb6._bleServices.length === 0 && Object.keys(sb6._bleSubs).length === 0,
    '链路断开：清空连接态/服务/订阅');
  check(sb6._bleDevices.every((d) => !d.connected), '链路断开：清掉列表里的「已连接」标记');
  check(sb6._stopped === 1, '链路断开：停止轮询', String(sb6._stopped));
  check(sb6._bleLog.length === 1 && (sb6._bleLog[0].text || '').indexOf('[已断开]') === 0,
    '链路断开：日志留一行原因（已清空后只此一行）', JSON.stringify(sb6._bleLog));
  check(sb6._toasts[0] === 'error', '链路断开：弹出提示');
  const sb4 = { console, TextEncoder };
  vm.createContext(sb4);
  vm.runInContext([extractFunction('hexToBytes'), extractFunction('parseEscapes'), extractFunction('bleSendBytes')].join('\n'), sb4);
  check(JSON.stringify(sb4.bleSendBytes('01 02 FF', true)) === '[1,2,255]',
    'HEX 模式：\'01 02 FF\' → [1,2,255]', JSON.stringify(sb4.bleSendBytes('01 02 FF', true)));
  check(JSON.stringify(sb4.bleSendBytes('AT', false)) === '[65,84]',
    '文本模式：\'AT\' → [65,84]', JSON.stringify(sb4.bleSendBytes('AT', false)));
  check(JSON.stringify(sb4.bleSendBytes('A\\r\\n', false)) === '[65,13,10]',
    '文本模式支持 \\r\\n 转义 → [65,13,10]', JSON.stringify(sb4.bleSendBytes('A\\r\\n', false)));
  let threw = false;
  try { sb4.bleSendBytes('zz', true); } catch (e) { threw = true; }
  check(threw, 'HEX 模式非法输入会抛错（由调用处提示格式错误）');

  const sb = { console, setTimeout };
  sb._bleSelected = null;
  sb._bleConnAddr = null;
  sb._bleDevices = [];
  sb.renderBleDeviceList = () => {};
  sb.renderBleDetail = () => {};
  sb.invoke = (cmd) => {
    if (cmd === 'ble_get_devices') {
      return Promise.resolve([
        { address: 'AA:BB:CC:DD:EE:01', local_name: '已连接设备', rssi: -50, adv_raw: null, services: [] },
        { address: 'AA:BB:CC:DD:EE:02', local_name: '其它设备', rssi: -60, adv_raw: null, services: [] },
      ]);
    }
    if (cmd === 'ble_get_connection') return Promise.resolve('AA:BB:CC:DD:EE:01');
    return Promise.resolve(null);
  };
  vm.createContext(sb);
  vm.runInContext(extractFunction('refreshBleDevices'), sb);
  sb.refreshBleDevices();
  await new Promise((r) => setTimeout(r, 30));

  const c1 = sb._bleDevices.find((d) => d.address === 'AA:BB:CC:DD:EE:01');
  const c2 = sb._bleDevices.find((d) => d.address === 'AA:BB:CC:DD:EE:02');
  check(!!c1 && c1.connected === true,
    '切页刷新后：已连接设备保持 connected=true',
    JSON.stringify(sb._bleDevices.map((d) => [d.address, d.connected])));
  check(!!c2 && c2.connected === false, '切页刷新后：未连接设备 connected=false');
  check(sb._bleSelected === 'AA:BB:CC:DD:EE:01', '切页刷新后：选中项落在已连接设备');

  // ---- 6) parseAnsi 不再吞掉分块剩余文本 ----
  const sb8 = { console };
  vm.createContext(sb8);
  vm.runInContext([extractFunction('escapeHtml'), extractFunction('consumeAnsi'), extractFunction('parseAnsi')].join('\n'), sb8);
  const truncated = sb8.parseAnsi('before\u001b[3');
  check(truncated.indexOf('before') === 0, 'parseAnsi 保留被截断序列之前的文本', JSON.stringify(truncated));
  check(truncated.length > 'before'.length,
    'parseAnsi 不再丢弃截断序列之后的剩余文本（改为按字面输出）', JSON.stringify(truncated));
  const colored = sb8.parseAnsi('a\u001b[31mred\u001b[0m');
  check(colored.indexOf('red') > 0 && colored.indexOf('\u001b') < 0,
    'parseAnsi 对完整序列仍正常解析为 span（不含裸 ESC）', JSON.stringify(colored.slice(0, 40)));
  // 普通模式口径（用户 2026-10 确认）：不主动上色，只有日志自带 16 色转义才显示颜色；
  // 256 色 / 真彩色不解析（颜色能力只留给终端模式）
  const c256 = sb8.parseAnsi('\u001b[38;5;196mred256\u001b[0m');
  check(c256.indexOf('style=') < 0 && c256.indexOf('class="ansi-') < 0 && c256.indexOf('red256') >= 0,
    '普通模式不解析 256 色（38;5;n 不产生颜色，文本照常显示）', c256.slice(0, 80));
  const crgb = sb8.parseAnsi('\u001b[38;2;255;0;0mrgb\u001b[0m');
  check(crgb.indexOf('style=') < 0 && crgb.indexOf('rgb') >= 0,
    '普通模式不解析真彩色（38;2;r;g;b 不产生颜色）', crgb.slice(0, 80));
  const cbg = sb8.parseAnsi('\u001b[42mx\u001b[0m');
  check(cbg.indexOf('class=') < 0, '普通模式不处理背景色（42 被忽略）', cbg.slice(0, 80));

  // ---- 7) BLE 配对（WinRT）：后端命令 + 前端弹窗与连接编排 ----
  // 后端：两个命令必须注册、状态必须 manage、事件名必须与前端一致
  check(/async fn ble_pair\(app: tauri::AppHandle, address: String\)/.test(mainRs), '后端有 ble_pair 命令');
  check(/fn ble_pair_respond\(state: tauri::State<'_, BlePairState>, accept: bool, pin: Option<String>\)/.test(mainRs),
    '后端有 ble_pair_respond 命令（接收前端答复）');
  check(/^\s*ble_pair,\s*$/m.test(mainRs) && /^\s*ble_pair_respond,\s*$/m.test(mainRs),
    '两个命令已注册进 generate_handler!（漏注册会静默不可用）');
  check(/\.manage\(BlePairState \{ responder: Mutex::new\(None\) \}\)/.test(mainRs), 'BlePairState 已 manage');
  check(/app\.emit\("ble-pair-request"/.test(mainRs), '后端通过 ble-pair-request 事件询问前端');
  check(/rx\.recv_timeout\(std::time::Duration::from_secs\(60\)\)/.test(mainRs),
    '后端等用户确认有 60 秒超时（超时按取消处理，不会永久挂住）');
  check(/args\.GetDeferral\(\)\?/.test(mainRs) && /deferral\.Complete\(\)\?/.test(mainRs),
    'WinRT 配对请求里有 deferral（等用户答复期间不让系统提前收走请求）');
  check(/args\.AcceptWithPin\(&HSTRING::from\(user_pin\.as_str\(\)\)\)/.test(mainRs)
     && /args\.Accept\(\)/.test(mainRs),
    '按配对类型分别用 AcceptWithPin / Accept');
  check(/DevicePairingKinds::ConfirmOnly[\s\S]{0,120}DevicePairingKinds::DisplayPin[\s\S]{0,120}DevicePairingKinds::ProvidePin[\s\S]{0,120}DevicePairingKinds::ConfirmPinMatch/.test(mainRs),
    '四种配对类型都申请（确认/显示配对码/输入配对码/比对配对码）');
  check(/fn bt_addr_to_u64\(/.test(mainRs) && /bt_addr_to_u64_parses_mac/.test(mainRs),
    '地址解析有实现且有单测（cargo test 覆盖）');

  // 前端：弹窗结构
  check(/id="blePairModal"/.test(html), '前端有配对弹窗 #blePairModal');
  check(/id="blePairPin"/.test(html) && /id="blePairInput"/.test(html) && /id="blePairDev"/.test(html),
    '弹窗含配对码大字区 / PIN 输入框 / 设备信息区');
  check(/onclick="submitBlePair\(false\)"/.test(html) && /onclick="submitBlePair\(true\)"/.test(html),
    '弹窗有取消与确认两个按钮');
  check(/60 秒内未确认将自动取消/.test(html), '弹窗提示超时（与后端 60 秒对齐）');
  check(/\.ble-pair-modal \{ width:380px; min-width:320px; resize:none; \}/.test(html),
    '配对弹窗固定尺寸（不继承写入弹窗的 resize:both）');

  // 前端：纯函数文案映射（四种配对类型）
  const sbPair = { console };
  vm.createContext(sbPair);
  vm.runInContext(extractFunction('blePairPrompt'), sbPair);
  check(sbPair.blePairPrompt('display').indexOf('在蓝牙设备上输入') > 0, 'display：提示到设备上输入配对码');
  check(sbPair.blePairPrompt('match').indexOf('核对') > 0, 'match：提示核对两端配对码');
  check(sbPair.blePairPrompt('provide').indexOf('输入设备上显示的配对码') > 0, 'provide：提示输入设备显示的配对码');
  check(sbPair.blePairPrompt('confirm').indexOf('确认') > 0, 'confirm：提示在设备上确认');
  check(sbPair.blePairPrompt(undefined) === sbPair.blePairPrompt('confirm'), '未知类型按 confirm 处理（不抛错）');

  // 前端：事件监听与答复回传
  check(/listen\('ble-pair-request', function\(ev\) \{\s*showBlePairDialog\(ev && ev\.payload\);/.test(html),
    '前端监听 ble-pair-request 并弹出配对窗');
  check(/invoke\('ble_pair_respond', \{ accept: !!accept, pin: pin \}\)/.test(html),
    '确认/取消把 accept + pin 回传后端');
  check(/var showPin = \(p\.kind === 'display' \|\| p\.kind === 'match'\) && !!p\.pin;/.test(html),
    'display/match 显示配对码大字');
  check(/inp\.style\.display = \(p\.kind === 'provide'\) \? '' : 'none';/.test(html),
    'provide 才显示 PIN 输入框');

  // 前端：连接编排（失败 → 配对 → 重试一次，成功路径复用）
  check(/function tryBlePairThenReconnect\(address, label, origErr\)/.test(html), '有"配对后重连"流程');
  check(/invokeTimeout\('ble_pair', \{ address: address \}, BLE_PAIR_TIMEOUT_MS\)/.test(html),
    '按 75 秒超时发起配对（后端 60 秒 + 余量）');
  check(/var BLE_PAIR_TIMEOUT_MS = 75000;/.test(html), '配对超时常量已定义');
  check(/if \(!paired\) throw \('配对未完成（被取消或失败）· 原连接错误: ' \+ origErr\);/.test(html),
    '用户取消配对时保留原始连接错误（不会只剩一句"配对失败"）');
  check(/\.catch\(function\(pe\) \{\s*throw \('配对失败: ' \+ pe \+ ' · 原连接错误: ' \+ origErr\);/.test(html),
    '配对本身失败时同样带上原始连接错误');
  check(/tryBlePairThenReconnect\(address, label, e\)\.then\([\s\S]{0,240}?\.catch\(fail\);/.test(html),
    '确认需要配对时接入配对重试，最终仍失败才报错');
  check(/function bleConnectTo\(address, label\)/.test(html)
    && /function bleDisconnect\(\)/.test(html)
    && /bleConnectTo\(dev\.address, dev\.name \|\| '未知设备'\)/.test(html),
    '连接/断开的编排抽成了 bleConnectTo / bleDisconnect（面板按钮与 MCP 的 ble_connect/ble_disconnect 共用一条路）');
  const onConnCount = (html.match(/bleOnConnected\(address, label\)/g) || []).length;
  check(onConnCount >= 3, '成功路径复用同一个 bleOnConnected（含配对后重连）', String(onConnCount));

  // ---- 8) 通知/接收数据默认按文本显示（用户反馈：文本 payload 被显示成十六进制）----
  // 文本 case：文本在前、十六进制灰显跟在后面（用户选 A）：走 logBleDim + .ble-log-dim
  check(/logBleDim\(label \+ bleFmtBytes\(arr\) \+ ' · ', rawHex, meta\);/.test(html),
    '文本可读时：文本 + 灰色十六进制（用 logBleDim 追加灰显段；读取路径同样附 hex/charUuid 给 MCP）');
  check(/\.ble-log-dim \{ color:var\(--text-d\); \}/.test(html), '灰色段有对应样式 .ble-log-dim');
  check(/logBle\(label \+ '  ' \+ hex, nMeta\);/.test(html), '二进制/解析失败时仍直接显示十六进制');
  check(/function logBleDim\(text, dim, meta\)/.test(html) && /bleLogEntry\(\{ text: \(text \|\| ''\) \+ \(dim \|\| ''\), dim: dim \|\| '' \}, meta\)/.test(html),
    'logBleDim 仍把 dim 追加成 text 的后缀（seq/ts 在 bleLogEntry 里发号，meta 带结构化字段）');
  // 日志渲染改成 innerHTML → 必须全部转义（设备数据是注入面）
  check(/log\.innerHTML = bleLogToHtml\(_bleLog, escapeHtml\) \+ '\\n';/.test(html),
    '日志渲染经 bleLogToHtml + escapeHtml（内容全部转义后才插入）');
  const sbLog = { console };
  vm.createContext(sbLog);
  vm.runInContext([extractFunction('bleLogToHtml'), extractFunction('escapeHtml')].join('\n'), sbLog);
  const esc = function(s) { return sbLog.escapeHtml(s); };
  check(sbLog.bleLogToHtml([{ text: '[通知] X: 你是谁\\r\\n · E4 BD A0' }], esc) === '[通知] X: 你是谁\\r\\n · E4 BD A0',
    '纯文本条目原样输出');
  const dimHtml = sbLog.bleLogToHtml([{ text: 'a · E4 BD', dim: 'E4 BD' }], esc);
  check(dimHtml === 'a · <span class="ble-log-dim">E4 BD</span>',
    'dim 段被包进 .ble-log-dim（前半段仍正常显示）', dimHtml);
  const inj = sbLog.bleLogToHtml([{ text: '<img src=x onerror=alert(1)>', dim: 'x>' }], esc);
  check(inj.indexOf('<img') < 0 && inj.indexOf('&lt;img') === 0,
    '日志内容里的 HTML 被转义（设备数据不能当 HTML 插入）', inj);
  check(sbLog.bleLogToHtml([], esc) === '' && sbLog.bleLogToHtml(null, esc) === '', '空缓冲安全返回');
  check(sbLog.bleLogToHtml(['旧格式字符串'], esc) === '旧格式字符串', '兼容历史字符串条目');

  // ---- 9) 配对只在"确实需要配对"时才发起（用户反馈：普通失败也去配对，干扰了连接）----
  const sbPairErr = { console };
  vm.createContext(sbPairErr);
  vm.runInContext(extractFunction('bleErrNeedsPairing'), sbPairErr);
  const needs = function(s) { return sbPairErr.bleErrNeedsPairing(s); };
  // 截图里的真实失败信息：普通连接失败，绝不能触发配对
  check(needs('connect: Not connected') === false, '「connect: Not connected」不触发配对（本次回归）');
  check(needs('connect: 连到系统上的设备没有发挥作用') === false, '设备异常类错误不触发配对');
  check(needs('连接超时') === false && needs('未找到该蓝牙设备') === false, '超时/未找到都不触发配对');
  check(needs('') === false && needs(undefined) === false && needs(null) === false,
    '空错误不触发配对（不抛错）');
  check(needs('E_BLUETOOTH_ATT_INSUFFICIENT_AUTHENTICATION') === true, '认证不足 → 触发配对');
  check(needs('insufficient_encryption') === true, '加密不足 → 触发配对');
  check(needs('0x80650005') === true && needs('0x8065000C') === true, 'HRESULT 形式也能识别');
  check(needs('device not paired') === true, 'not paired 文案能识别');
  check(needs('设备未配对') === true, '中文未配对能识别');
  // 接线：catch 里必须先判定，普通失败直接走失败处理
  check(/if \(!bleErrNeedsPairing\(e\)\) return fail\(e\);/.test(html),
    '连接失败先判定是否需要配对，不需要则直接失败（不发起配对、不打乱链路）');
  check(/配对仪式会占用设备\/打断链路/.test(html), '该约束的理由已写在代码注释里');

  // ---- 10) 通知/读取日志标明来源服务（用户反馈：看不到是哪个服务收到的）----
  check(/var from = bleSvcLabel\(it\.service_uuid\) \+ ' · 0x' \+ shortUuid\(it\.uuid \|\| ''\);/.test(html),
    '通知日志带来源服务（用后端给的 service_uuid）');
  check(/'\[读取\] ' \+ \(svc \? bleSvcLabel\(svc\) \+ ' · ' : ''\)/.test(html),
    '读取日志也标明来源服务（反查服务树）');
  const sbSvc = { console };
  vm.createContext(sbSvc);
  vm.runInContext([extractObject('BLE_SVC_NAMES'), extractFunction('shortUuid'),
                   extractFunction('bleSvcLabel'), extractFunction('bleFindSvcOfChar')].join('\n'), sbSvc);
  check(sbSvc.bleSvcLabel('0000180a-0000-1000-8000-00805f9b34fb') === '0x180A Device Information',
    '已知服务 → 短 UUID + 名称', sbSvc.bleSvcLabel('0000180a-0000-1000-8000-00805f9b34fb'));
  check(sbSvc.bleSvcLabel('00010203-0405-0607-0809-0a0b0c0d1912') === '0x00010203-0405-0607-0809-0A0B0C0D1912',
    '自定义服务 → 只给短 UUID', sbSvc.bleSvcLabel('00010203-0405-0607-0809-0a0b0c0d1912'));
  check(sbSvc.bleSvcLabel('') === '?' && sbSvc.bleSvcLabel(undefined) === '?', '拿不到服务 → 显示 ?');
  const svcTree = [
    { uuid: 'A-SVC', characteristics: [{ uuid: 'A1' }, { uuid: 'A2' }] },
    { uuid: 'B-SVC', characteristics: [{ uuid: 'B1' }] },
  ];
  check(sbSvc.bleFindSvcOfChar(svcTree, 'B1') === 'B-SVC', '反查到特征所属服务');
  check(sbSvc.bleFindSvcOfChar(svcTree, 'NOPE') === '', '找不到时返回空串');
  check(sbSvc.bleFindSvcOfChar(null, 'A1') === '' && sbSvc.bleFindSvcOfChar([{ uuid: 'S' }], 'A1') === '',
    '服务树为空/缺 characteristics 时不抛错');

  // ---- 11) 扫描中提示 + 通知换行 + 蓝牙页状态按用户配置文件保留 ----
  // 扫描态占位：扫描中与未扫描要分开
  check(/_bleScanning\s*\n?\s*\? '<div class="ble-empty scanning"><b>正在扫描…<\/b>/.test(html),
    '空列表在扫描时提示「正在扫描…」');
  check(/list\.innerHTML = _bleScanning[\s\S]{0,200}未发现蓝牙设备/.test(html),
    '未扫描时仍提示「未发现蓝牙设备 / 点击开始扫描」');
  check(/if \(!_bleDevices\.length\) renderBleDeviceList\(\);   \/\/ 空列表时立刻显示「正在扫描…」/.test(html),
    '开始扫描时立即刷新占位（不等第一次轮询回调）');
  check(/if \(!_bleDevices\.length\) renderBleDeviceList\(\);   \/\/ 空列表时把「正在扫描…」换回未发现提示/.test(html),
    '停止扫描（含 5 秒自动停止）时刷新占位');
  check(/\.ble-empty\.scanning b \{ color:var\(--accent-focus\); \}/.test(html), '扫描中提示有高亮样式');

  // ---- 11b) 扫描过程中连上设备 → **同步停扫描**（用户 2026-09 提的修复）----
  // 三条要一起成立才算修好：
  //   ① 连上的那一刻就把扫描停掉并摘掉轮询/自动停止定时器（不能等下一次轮询才发现）；
  //   ② 没在扫时不要去惊动后端（连接经常发生在没扫描的时候，白发一条还会打没意义的警告）；
  //   ③ 迟到的 `ble_start_scan` 回执**不能**把扫描又挑起来（连得快时真会撞上：
  //      点击开始 → 后端还没回执就联上了 → 回执回来又把轮询装上，按钮却写着「开始扫描」）。
  {
    const calls = [];
    const logs = [];
    let intervals = 0, timeouts = 0;
    const btnText = { textContent: '停止扫描' };
    // 同步 thenable 的假 invoke：除了 `ble_start_scan`（要"慢回执"）以外全部当场回，
    // 这样 bleOnConnected 的整条链在测试里是同步跑完的（真 Promise 的微任务会跑到断言后面）。
    // `mkP` 支持任意长的 `.then().then()` 链（bleOnConnected 就是两段链）。
    const mkP = (v) => ({ then: (f) => mkP(f(v)), catch: () => mkP(v) });
    const mkScanEnv = (scanning) => {
      const pend = {};
      const sb = {
        console: { warn: () => {}, log: () => {} },
        _bleScanning: scanning, _bleConnecting: false, _bleDevices: [],
        _bleDevTimer: scanning ? 111 : null, _bleScanStopTimer: scanning ? 222 : null,
        _bleScanSecs: 15, _bleConnAddr: null, _bleConnInfo: null, _bleSubs: {}, _bleServices: [],
        document: { getElementById: (id) => (id === 'bleScanBtn' ? btnText : null) },
        setInterval: () => { intervals++; return 333; },
        clearInterval: () => {},
        setTimeout: () => { timeouts++; return 444; },
        clearTimeout: () => {},
        invoke: (cmd, args) => {
          calls.push({ cmd, args });
          if (cmd === 'ble_start_scan') return { then(f) { pend[cmd] = f; return { catch: () => {} }; }, catch: () => {} };
          return mkP(cmd === 'ble_get_services' ? [] : 0);
        },
        logBle: (t) => logs.push(t),
        renderBleDeviceList: () => {}, renderBleDetail: () => {}, refreshBleDevices: () => {},
        refreshBleMtu: () => mkP(0),
        startBleNotifyPoll: () => {}, startBleRssiPoll: () => {}, showToast: () => {},
        // 跨文件（84-ble-ota.js）：连上后要刷新 OTA 弹窗的目标设备。这个沙箱只测扫描互斥，
        // 用空实现顶掉即可 —— 少了它就是 ReferenceError 把整段断言打崩（当初 closeBleWriteModal 同理）。
        bleOtaSyncTarget: () => {},
      };
      vm.createContext(sb);
      vm.runInContext(['stopBleScan', 'stopBleScanOnConnect', 'bleOnConnected'].map(extractFunction).join('\n'), sb);
      return { sb, pend };
    };

    // ① 扫描中连上 → 停掉 + 摘定时器 + 告诉后端 + 按钮复位 + 日志留一行
    btnText.textContent = '停止扫描';
    const a = mkScanEnv(true);
    a.sb.bleOnConnected('AA:BB:CC:DD:EE:01', 'demo');
    check(a.sb._bleScanning === false, '连上设备后 _bleScanning 立刻变 false（同步，不等下一次轮询）');
    check(a.sb._bleDevTimer === null && a.sb._bleScanStopTimer === null,
      '连上设备后扫描轮询与自动停止定时器都被摘掉');
    check(calls.filter((c) => c.cmd === 'ble_stop_scan').length === 1,
      '连上设备后通知后端真的停扫描', JSON.stringify(calls.map((c) => c.cmd)));
    check(btnText.textContent === '开始扫描', '按钮文案回到「开始扫描」（与实际状态一致）');
    check(logs.some((t) => t.indexOf('[扫描] 已停止') === 0), '数据日志留一行说明扫描为什么停了', JSON.stringify(logs));

    // ② 没在扫时连接：不惊动后端
    calls.length = 0;
    mkScanEnv(false).sb.bleOnConnected('AA:BB:CC:DD:EE:02', 'demo2');
    check(calls.filter((c) => c.cmd === 'ble_stop_scan').length === 0,
      '没在扫描时连接不去调 ble_stop_scan（连接经常发生在没扫的时候）');

    // ③ 迟到的启动回执：不能再把扫描挑起来，而且要补一条停止给后端
    calls.length = 0; intervals = 0; timeouts = 0;
    const c = mkScanEnv(false);
    vm.runInContext(extractFunction('toggleBleScan'), c.sb);
    c.sb.toggleBleScan();                                   // 按下「开始扫描」→ invoke 挂着不回
    check(c.sb._bleScanning === true && typeof c.pend['ble_start_scan'] === 'function',
      '（前置）扫描已开始、后端回执被挂起（模拟慢回执）');
    c.sb.stopBleScanOnConnect();                            // 这时设备连上了
    calls.length = 0;                                       // 只看"迟到回执"这一跳干了什么
    c.pend['ble_start_scan'](2);                            // 回执姗姗来迟
    check(intervals === 0 && c.sb._bleDevTimer === null,
      '迟到的启动回执不会再装扫描轮询（否则按钮写着「开始扫描」、后台却每 2 秒刷）', String(intervals));
    check(timeouts === 0, '迟到的启动回执也不会再排自动停止定时器', String(timeouts));
    check(calls.length === 1 && calls[0].cmd === 'ble_stop_scan',
      '迟到的启动回执补一条 ble_stop_scan 给后端（不然适配器还在扫）',
      JSON.stringify(calls.map((x) => x.cmd)));
  }

  // 通知换行：来源单独一行，payload 另起一行
  check(/var label = '\[通知\] ' \+ from \+ ':\\n';/.test(html),
    '通知日志在冒号后换行（来源单独一行）');
  check(/logBleDim\(label \+ '  ' \+ bleFmtBytes\(bytes\) \+ ' · ', hex, nMeta\);/.test(html),
    '换行后 payload 缩进两格，十六进制仍灰显跟在文本后（并附 charUuid/hex 给 MCP）');
  check(/logBle\(label \+ rawHex, meta\);/.test(html), '读取到的二进制同样附 hex/charUuid（供 MCP 自动解读）');

  // 状态保留：纯数据采集函数 + 恢复 + 消费
  const sbBle = { console };
  vm.createContext(sbBle);
  // collectBleState 现在会读左栏宽度默认值 → 沙箱里也得有这个常量
  vm.runInContext([/var BLE_LEFT_DEFAULT = \d+, BLE_LEFT_MIN = \d+;/.exec(html)[0],
    extractFunction('collectBleState')].join('\n'), sbBle);
  const norm = sbBle.collectBleState({ monitor: 1, monitorWidth: 0, openSvcs: ['A'], filterText: 'x' });
  check(norm.monitor === true && norm.monitorWidth === 380 && norm.advOpen === false
     && norm.filterOpen === false && norm.selected === '' && norm.monitorCfg === null,
    'collectBleState 归一化并补默认值（宽度 0 → 380，缺省字段给安全值）', JSON.stringify(norm));
  check(norm.leftWidth === 288 && sbBle.collectBleState({ leftWidth: 320 }).leftWidth === 320,
    '左栏宽度进配置：缺省 288，给了就照用', JSON.stringify([norm.leftWidth, sbBle.collectBleState({ leftWidth: 320 }).leftWidth]));
  check(Array.isArray(norm.openSvcs) && norm.openSvcs[0] === 'A' && norm.filterText === 'x',
    'collectBleState 保留展开服务与过滤词');
  check(JSON.stringify(sbBle.collectBleState()) === JSON.stringify(sbBle.collectBleState({})),
    'collectBleState 空参不抛错');
  check(/cfg\.ble = collectBleState\(\{/.test(html) && /monitor: !!\(_bleExtraMon && monitors\[_bleExtraMon\]\)/.test(html),
    '保存时写入 cfg.ble（含监视器是否打开）');
  check(/monitorCfg: \(_bleExtraMon && monitors\[_bleExtraMon\]\) \? collectConfigForMonitor\(_bleExtraMon\) : null/.test(html),
    '内嵌监视器的端口/波特率等单独存进 monitorCfg');
  check(/if \(m && m\.bleEmbedded\) return;/.test(html),
    'monitors 里仍排除 bleEmbedded（避免被当成普通 extra-N 恢复）');
  check(/if \(cfg\.ble\) restoreBleState\(cfg\.ble\);/.test(html), '启动时恢复蓝牙页状态');
  check(/function restoreBleState\(b\) \{[\s\S]{0,400}_bleRestoreMon = b\.monitor \? \{ width: _bleMonWidth, cfg: b\.monitorCfg \|\| null \} : null;/.test(html),
    'restoreBleState 记录监视器意图（DOM 懒加载，不能在此直接开）');
  check(/if \(_bleRestoreMon\) \{[\s\S]{0,420}toggleBleMonitor\(true\);[\s\S]{0,200}applyMonitorConfig\('ble-mon', want\.cfg\);/.test(html),
    '蓝牙页 DOM 就绪后消费：打开监视器并套用它的设置（恢复路径不撑窗）');
  // ⚠️ 恢复宽度时也必须是 `0 1`（可收缩）：用 `0 0` 恢复就等于把"让位"能力弄丢了 ——
  // 发送面板一打开，空间只能从设备详情里扣（见 5l 那一段）
  check(/if \(area && want\.width\) area\.style\.flex = '0 1 ' \+ want\.width \+ 'px';/.test(html),
    '恢复内嵌监视器宽度（且保持可收缩 0 1）');
  check(/_bleMonWidth = finalW;[\s\S]{0,400}scheduleConfigSave\(\);/.test(html),
    '拖动结束后记录宽度并保存');
  check(/if \(filterInp\) filterInp\.value = _bleFilterText \|\| '';/.test(html)
     && /if \(filterBody\) filterBody\.style\.display = _bleFilterOpen \? '' : 'none';/.test(html),
    '恢复过滤框内容与展开态（DOM 就绪后）');
  // 各处状态变更都要触发保存，否则只在退出时写盘
  const saveSites = [
    [/toggleBleFilter\(el\) \{[\s\S]{0,260}scheduleConfigSave\(\)/, '过滤区展开态'],
    [/function applyBleFilter\(\)[\s\S]{0,220}scheduleConfigSave\(\)/, '过滤关键字'],
    [/function toggleBleAdv\(el\)[\s\S]{0,300}scheduleConfigSave\(\)/, '广播内容展开态'],
    [/_bleSelected = dev\.address;\s*\n\s*scheduleConfigSave\(\)/, '选中设备'],
  ];
  saveSites.forEach(function(pair) {
    check(pair[0].test(html), '状态变更即保存：' + pair[1]);
  });
  const svcSave = (html.match(/scheduleConfigSave\(\);   \/\/ 展开状态随用户配置保留/g) || []).length;
  check(svcSave >= 2, '服务展开/收起两条路径都会保存', String(svcSave));

  // ---- 12) 读取轮询：可见时实时、隐藏时降频（A）+ 缓冲超限丢弃要提示（B）----
  const sbPoll = { console };
  vm.createContext(sbPoll);
  const msVis = parseInt((html.match(/var MON_READ_MS_VISIBLE = (\d+);/) || [])[1], 10);
  const msHid = parseInt((html.match(/var MON_READ_MS_HIDDEN = (\d+);/) || [])[1], 10);
  vm.runInContext([
    'var MON_READ_MS_VISIBLE = ' + msVis + ';',
    'var MON_READ_MS_HIDDEN = ' + msHid + ';',
    extractFunction('monitorHostId'), extractFunction('monitorVisible'), extractFunction('monitorPollMs'),
  ].join('\n'), sbPoll);
  check(sbPoll.monitorHostId('ble-mon') === 'ble-pane', '蓝牙页内嵌监视器 → ble-pane');
  check(sbPoll.monitorHostId('wsl') === 'wsl-pane' && sbPoll.monitorHostId('wsl-x2') === 'wsl-pane',
    'WSL 监视器（含额外）→ wsl-pane');
  check(sbPoll.monitorHostId('main') === 'paneContainer' && sbPoll.monitorHostId('extra-3') === 'paneContainer',
    '串口监视器（含额外）→ paneContainer');
  const mkDoc = function(hidden, disp) {
    return { hidden: hidden, getElementById: function() { return disp === null ? null : { style: { display: disp } }; } };
  };
  check(sbPoll.monitorVisible('main', mkDoc(false, 'flex')) === true, '页面可见 → true');
  check(sbPoll.monitorVisible('main', mkDoc(false, 'none')) === false, '所在页面 display:none → false');
  check(sbPoll.monitorVisible('main', mkDoc(true, 'flex')) === false, '窗口最小化/切走（document.hidden）→ false');
  check(sbPoll.monitorVisible('main', mkDoc(false, null)) === false, '容器不存在时不抛错、按不可见处理');
  check(sbPoll.monitorPollMs('main', mkDoc(false, 'flex')) === msVis
     && sbPoll.monitorPollMs('main', mkDoc(false, 'none')) === msHid,
    '可见用实时频率 / 隐藏用降频频率', msVis + ' / ' + msHid);
  check(msVis === 25 && msHid === 500, '两个频率常量已定义且符合预期（25 / 500）', msVis + ' / ' + msHid);
  const pollUse = (html.match(/\}, monitors\[mid\]\._pollMs \|\| MON_READ_MS_VISIBLE\);/g) || []).length;
  check(pollUse === 2, '串口与 WSL 两个读循环都按 _pollMs 起定时器', String(pollUse));
  const pollSet = (html.match(/monitors\[mid\]\._pollMs = monitorPollMs\(mid\);/g) || []).length;
  check(pollSet === 2, '两个启动函数都记录本次频率', String(pollSet));
  check(/if \(m\.isWsl\) startWslReading\(mid\); else startReading\(mid\);/.test(html),
    '重设频率时按 WSL/串口分别调对应启动函数');
  const pollHook = (html.match(/refreshMonitorPollRates\(\);   \/\/ 页面切换/g) || []).length;
  check(pollHook === 6, '6 个页面切换点都重设频率（进入/离开 WSL、蓝牙、ADB）', String(pollHook));
  check(/document\.addEventListener\('visibilitychange', function\(\) \{ refreshMonitorPollRates\(\); \}\);/.test(html),
    '窗口最小化/恢复时也重设');
  // WSL 读轮询**连续失败必须判掉线**（2026-10 用户报的 bug：断开设备后循环发送刷屏不停）
  // 起因：设备被 usbipd detach / 拔线后 WSL 里 /dev/tty* 消失，读一直报 I/O error，而 catch 里
  // 当时**只写了 console.error** —— `isConnected` 一直是 true，于是 ① 界面上写着"已连接"；
  // ② 循环发送的掉线自愈（updateMonitorUI(false) → stopQcmdLoop）永远不触发；
  // ③ 手动发送一直失败但状态看着正常。这条守着"连续失败到阈值就要把状态改掉"。
  check(/var WSL_READ_FAIL_MAX = [2-9]\d*;/.test(html),
    '★ WSL 读失败阈值是个 >1 的常量（一次读超时可能只是 bridge 忙，不该当场停掉整个监控）',
    (html.match(/var WSL_READ_FAIL_MAX = \d+;/) || [])[0]);
  check(/monitors\[mid\]\._wslReadFails = fails;[\s\S]{0,1500}?monitors\[mid\]\.isConnected = false;/.test(html),
    '★ 连续读失败达阈值 → 真的把 isConnected 置为断开（只 console.error 就是自欺欺人）');
  check(/showToast\('WSL 串口连续 ' \+ fails \+ ' 次读取失败/.test(html),
    '★ 判掉线时弹一次 toast 并写清"连续几次失败"（不静默断）');
  // ⚠️ 用户 2026-10：这条掉线收尾说明**不要出现在日志窗口**（掉线说明混进输出区会被当成设备数据，
  // 而且经 `bufferPush` 还会灌进 MCP 日志中心）—— 只弹窗，技术详情留在 `console.error` 里
  const wslDropLog = html.match(/appendOutput\([^)]*WSL 串口连续[^)]*\)/g) || [];
  check(wslDropLog.length === 0,
    '★ 掉线说明不许写日志（改用弹窗）', wslDropLog.join(' | ') || '(没有)');
  check((html.match(/monitors\[mid\]\._wslReadFails = 0;/g) || []).length >= 1,
    '读成功时清零失败计数（一次抖动不该攒满阈值）');
  // ---- 自动重连**全程不写日志**（用户 2026-10 的要求："这些信息不应该出现在日志窗口"）----
  // 起因：断开设备后自动重连会逐次写「连接断开，3 秒后自动重连」/「正在重连 (N/10)」/
  // 「重连失败: …」，10 次下来把输出区刷满；而且这些行经 `bufferPush` 会**同时**进 MCP
  // 日志中心（`ui:sys`/`ui:err` 通道），AI 读日志时也被这批内部流水淹没。
  // 两个面板（Windows COM 与 WSL）口径一致：重连过程只靠界面状态（「等待接入」+ 状态点）体现。
  {
    const fnPort = extractFunction('reconnectPort');
    const fnWsl = extractFunction('reconnectWslPort');
    check(fnPort && fnPort.indexOf('appendOutput') < 0,
      '★ 普通串口自动重连不写日志（逐次尝试与失败原因都不进输出区/日志中心）',
      fnPort ? String(fnPort.length) : '(没抽到 reconnectPort)');
    check(fnWsl && fnWsl.indexOf('appendOutput') < 0,
      '★ WSL 自动重连同样不写日志（含"正在重连 (N/10)"与"重连失败: …"）',
      fnWsl ? String(fnWsl.length) : '(没抽到 reconnectWslPort)');
    // 触发点那两行（断线处）也不许写回来 —— 它们是"文字在 reconnect 函数之外"的那一半
    // （只扫 `appendOutput(...)` 的实参，不扫注释：注释里保留这些文案是刻意的说明）
    const reconnectLogs = html.match(
      /appendOutput\([^)]*'[^']*(?:连接断开，正在自动重连|连接断开，3秒后自动重连|正在重连 \(|重连成功|已达到最大重试次数|重连失败)/g) || [];
    check(reconnectLogs.length === 0,
      '★ 这些重连文案一条都不许再传给 appendOutput', reconnectLogs.join(' | ') || '(一条都没有)');
  }
  // B：缓冲超限丢弃要记账并提示
  check(/dropped: std::sync::Arc<std::sync::atomic::AtomicU64>/.test(mainRs), '后端有丢弃计数');
  check(/let prev = dropped_clone\.fetch_add\(drain as u64/.test(mainRs), '缓冲裁剪时累计丢弃字节');
  check(/fn take_dropped\(&self\) -> u64 \{[\s\S]{0,120}swap\(0,/.test(mainRs), 'take_dropped 取走并清零');
  check(/struct ReadDataResult \{[\s\S]{0,80}bytes: Vec<u8>,[\s\S]{0,40}dropped: u64,/.test(mainRs),
    'read_data 返回字节 + 丢弃数');
  check(/Ok\(ReadDataResult \{ bytes: reader\.read_all\(\), dropped: reader\.take_dropped\(\) \}\)/.test(mainRs),
    'read_data 组装两者返回');
  check(/if \(res && res\.dropped > 0\) \{[\s\S]{0,200}已丢弃 /.test(html),
    '前端在丢弃时输出一行提示（不再让用户误以为日志就这些）');
  check(/var data = \(res && res\.bytes\) \? res\.bytes : res;/.test(html),
    '前端兼容新的对象返回与旧的纯数组返回');
  // ADB PTY：积压丢弃原来只在 stderr 上打一行（release 构建没有控制台 → 谁也看不见），
  // 于是"设备就输出了这么多"是假象。现在按与串口/BLE 相同的 { bytes, dropped } 口径回传。
  check(/dropped: std::sync::Arc<std::sync::atomic::AtomicU64>/.test(mainRs)
    && /let dropped = session\.dropped\.swap\(0, std::sync::atomic::Ordering::Relaxed\);/.test(mainRs)
    && /json!\(\{ "bytes": buf, "dropped": dropped \}\)/.test(mainRs),
    'ADB 读会话按 { bytes, dropped } 回传（丢弃按块计数、取增量）');
  check(!/eprintln!\("\[ADB-PTY\]/.test(mainRs),
    'ADB 丢块不再只打 stderr（release 下等于没提示）');
  check(/var bytes = res\.bytes \|\| \[\];/.test(html) && /前端消费不及时，已丢弃 /.test(html),
    'ADB 前端按新形状取值，并在丢弃时提示一行');
  const sbFmt = { console, TextDecoder };
  vm.createContext(sbFmt);
  vm.runInContext([
    extractFunction('bleBytesToHex'), extractFunction('hexToBytes'),
    extractFunction('bleCanShowAsText'), extractFunction('bleFmtBytes'), extractFunction('bleFmtHex'),
  ].join('\n'), sbFmt);
  // 用户截图里的真实 payload：E4 BD A0 E6 98 AF E8 B0 81 0D 0A = "你是谁\r\n"
  check(sbFmt.bleFmtBytes([0xE4, 0xBD, 0xA0, 0xE6, 0x98, 0xAF, 0xE8, 0xB0, 0x81, 0x0D, 0x0A]) === '你是谁\\r\\n',
    'UTF-8 文本按文本显示，CRLF 转义为可见形式',
    JSON.stringify(sbFmt.bleFmtBytes([0xE4, 0xBD, 0xA0, 0xE6, 0x98, 0xAF, 0xE8, 0xB0, 0x81, 0x0D, 0x0A])));
  check(sbFmt.bleFmtHex('E4 BD A0 E6 98 AF E8 B0 81 0D 0A') === '你是谁\\r\\n',
    'bleFmtHex 对同样的十六进制串给出同样的文本');
  check(sbFmt.bleFmtBytes([0x01, 0xA0, 0xFF]) === '01 A0 FF', '非法 UTF-8 → 仍显示十六进制',
    sbFmt.bleFmtBytes([0x01, 0xA0, 0xFF]));
  check(sbFmt.bleFmtBytes([0x41, 0x00, 0x42]) === '41 00 42', '含 NUL 等控制字符 → 退回十六进制',
    sbFmt.bleFmtBytes([0x41, 0x00, 0x42]));
  check(sbFmt.bleFmtBytes([0x41, 0x09, 0x42]) === 'A\\tB', '制表符转义为 \\t（不破坏单行日志）');
  check(sbFmt.bleFmtBytes([]) === '' && sbFmt.bleFmtHex('') === '', '空数据返回空串（不抛错）');
  check(sbFmt.bleFmtHex('ZZ') !== undefined, '非法十六进制串不抛错（原样返回）', JSON.stringify(sbFmt.bleFmtHex('ZZ')));
  check(sbFmt.bleFmtBytes([0x5C, 0x6E]) === '\\\\n', '反斜杠本身被转义（不会与 \\n 混淆）',
    JSON.stringify(sbFmt.bleFmtBytes([0x5C, 0x6E])));

  // 抽取 `var NAME = <标量|数组|对象>;`
  // 注意单行字面量（`var X = { a: 1 };`）：必须按本行收尾，否则会一路吞到文件后面某个 `};`
  function extractVar(name) {
    const i = html.indexOf('var ' + name + ' = ');
    if (i < 0) throw new Error('var not found: ' + name);
    const rest = html.slice(i);
    const nl = rest.indexOf('\n');
    const firstLine = nl < 0 ? rest : rest.slice(0, nl);
    const body = rest.slice(rest.indexOf('= ') + 2).replace(/^[ \t]+/, '');
    if (body.charAt(0) === '[') {
      if (firstLine.indexOf('];') > 0) return firstLine;
      const m = /\r?\n\];/.exec(rest);
      if (!m) throw new Error('array end not found: ' + name);
      return rest.slice(0, m.index + m[0].length);
    }
    if (body.charAt(0) === '{') {
      if (firstLine.indexOf('};') > 0) return firstLine;
      const m = /\r?\n\};/.exec(rest);
      if (!m) throw new Error('object end not found: ' + name);
      return rest.slice(0, m.index + m[0].length);
    }
    return firstLine;
  }

  // --- 图标表自洽（主机侧服务树渲染用）---
  // 图标引用必须存在：BLE_ICONS 少一个键 → 界面上会直接渲染出字面 "undefined"
  const BLE_ICON_SET = extractObject('BLE_ICONS');
  const iconKeysAll = [...BLE_ICON_SET.matchAll(/^ {4}(\w+)\s*:/gm)].map((m) => m[1]);
  const iconRefs = [...new Set([...html.matchAll(/BLE_ICONS\.(\w+)/g)].map((m) => m[1]))];
  const badRefs = iconRefs.filter((k) => iconKeysAll.indexOf(k) < 0);
  check(iconKeysAll.length >= 6, 'BLE_ICONS 抽到 ' + iconKeysAll.length + ' 个图标键', iconKeysAll.join(','));
  check(badRefs.length === 0, 'BLE_ICONS.<key> 引用都存在 [' + iconRefs.join(',') + ']', badRefs.join(','));
  const metaBlocks = extractObject('BLE_DESC_META') + '\n' + extractObject('BLE_PROP_META');
  const metaIcons = [...new Set([...metaBlocks.matchAll(/icon(?:On|Off)?:'(\w+)'/g)].map((m) => m[1]))];
  check(metaIcons.length > 0 && metaIcons.every((k) => iconKeysAll.indexOf(k) >= 0),
    'BLE_PROP_META / BLE_DESC_META 的图标名都存在', metaIcons.filter((k) => iconKeysAll.indexOf(k) < 0).join(','));

  // 写入面板只有一个（描述符与特征共用，不重复造第二个）
  check(/function openBleWritePanel\(uuid, name, modes, target\)/.test(html)
    && (html.match(/id="bleWritePanel"/g) || []).length === 1,
    '描述符与特征共用一个写入面板（不重复造一个）');

  // ---------- 10) 主机方向缺口修复（G1/G2/G3/G5/G6/G8） ----------
  console.log('\n【主机方向修复】');

  const sbH = { console, _bleScanSecs: 15, document: { getElementById: () => null } };
  vm.createContext(sbH);
  vm.runInContext([
    extractVar('BLE_SCAN_SECS_CHOICES'),
    extractFunction('bleMacLooksValid'),
    extractFunction('bleScanSecs'),
    extractFunction('bleScanSecsLabel'),
  ].join('\n'), sbH);

  // G2：扫描时长
  check(sbH.BLE_SCAN_SECS_CHOICES.join(',') === '5,15,30,60,0',
    'G2 扫描时长选项含 5/15/30/60/持续', sbH.BLE_SCAN_SECS_CHOICES.join(','));
  check(sbH.bleScanSecs() === 15, 'G2 DOM 不存在时回落到状态里的时长（不是写死 15）');
  sbH._bleScanSecs = 60;
  check(sbH.bleScanSecs() === 60, 'G2 回落到配置恢复出来的值');
  check(sbH.bleScanSecsLabel() === '60 秒', 'G2 时长标签', sbH.bleScanSecsLabel());
  sbH._bleScanSecs = 0;
  check(sbH.bleScanSecsLabel() === '持续', 'G2 0 秒显示为「持续」', sbH.bleScanSecsLabel());

  // G1：MAC 粗校验
  check(sbH.bleMacLooksValid('a4:c1:38:11:14:2b'), 'G1 MAC 大小写都认');
  check(sbH.bleMacLooksValid('AA:BB:CC:DD:EE:FF'), 'G1 标准大写 MAC 认');
  check(!sbH.bleMacLooksValid('a4:c1:38:11:14'), 'G1 少一段不认');
  check(!sbH.bleMacLooksValid('a4-c1-38-11-14-2b'), 'G1 连字符分隔不认（后端只吃冒号）');
  check(!sbH.bleMacLooksValid('zz:bb:cc:dd:ee:ff'), 'G1 非法字符不认');
  check(!sbH.bleMacLooksValid(''), 'G1 空串不认');
  check(!sbH.bleMacLooksValid(null), 'G1 null 不抛错');

  check(/async fn ble_connect_direct\(/.test(mainRs), 'G1 后端有 ble_connect_direct');
  check(/\.add_peripheral\(&pid\)/.test(mainRs),
    'G1 用了 btleplug add_peripheral —— 不依赖广播，这正是"设备不广播就永远连不上"的正解');
  check(/ble_connect_direct,/.test(mainRs), 'G1 命令已注册');
  check(/id="bleDirectAddr"/.test(html) && /function connectBleDirect\(addrIn\)/.test(html),
    'G1 界面有按 MAC 直连入口');
  check(/invokeTimeout\('ble_connect_direct'/.test(html), 'G1 直连也带超时调用');
  check(/解析失败|蓝牙地址格式不正确/.test(mainRs), 'G1 后端对坏地址给明确报错');

  check(/id="bleScanSecs"/.test(html), 'G2 界面有扫描时长选择');
  check(/if \(secs <= 0\) return;   \/\/ 选「持续」就不自动停/.test(html), 'G2 选「持续」时不自动停止');
  check(/logBle\('\[扫描\] 已按设定时长/.test(html) && /扫描已自动停止/.test(html),
    'G2 自动停止时明确告知（不再静默停止）');
  check(/scanSecs: _bleScanSecs,/.test(html)
    && /_bleScanSecs = \(typeof b\.scanSecs === 'number'\) \? b\.scanSecs : 15;/.test(html),
    'G2 扫描时长随配置持久化与恢复');

  check(/adapters: Mutex<Vec<BtAdapter>>/.test(mainRs), 'G3 state 保存适配器列表而不是单个');
  check(/let adapters = ble_load_adapters\(&state\)\.await\?;/.test(mainRs), 'G3 开始扫描时加载全部适配器');
  check(/for a in &adapters \{[\s\S]{0,120}start_scan/.test(mainRs), 'G3 每个适配器都开扫描');
  check(/async fn ble_find_peripheral\(adapters: &\[BtAdapter\]/.test(mainRs),
    'G3 按地址查找覆盖全部适配器');
  check(/let adapters = ble_cached_adapters\(&state\);/.test(mainRs), 'G3 设备列表/RSSI 也用全部适配器');
  check(/seen\.insert\(/.test(mainRs), 'G3 多适配器结果按 MAC 去重（同一台设备可能被两个适配器听到）');

  check(/async fn ble_get_mtu\(/.test(mainRs) && /p\.mtu\(\)/.test(mainRs),
    'G5 后端暴露协商后的 MTU');
  check(/ble_get_mtu,/.test(mainRs), 'G5 命令已注册');
  check(/function refreshBleMtu\(\)/.test(html) && /'MTU ' \+ mtu/.test(html),
    'G5 界面显示 MTU 与有效载荷');

  check(/const BLE_CONNECT_TIMEOUT_MS: u64 = 10_000;/.test(mainRs), 'G6 后端有显式连接超时');
  check(/tokio::time::timeout\(/.test(mainRs), 'G6 用 tokio timeout 包住 connect');
  check(/超时后主动断开/.test(mainRs) && /连接超时（\{BLE_CONNECT_TIMEOUT_MS\}ms）/.test(mainRs),
    'G6 超时后主动断开并把状态收敛掉');

  check(/notify_dropped: std::sync::Arc<std::sync::atomic::AtomicU64>/.test(mainRs), 'G8 后端有丢弃计数');
  check(/dropped\.fetch_add\(1,/.test(mainRs), 'G8 缓冲裁剪时累计丢弃');
  check(/"dropped": dropped/.test(mainRs), 'G8 轮询返回丢弃数');
  check(/res\.dropped > 0/.test(html) && /缓冲溢出丢弃了/.test(html), 'G8 前端在丢弃时明确提示');
  check(/\}, 250\);/.test(html), 'G8 通知轮询加密到 250ms');
  check(/var items = \(res && res\.items\) \? res\.items : res;/.test(html),
    'G8 前端兼容新的 {items,dropped} 与旧的纯数组');

  console.log('\n【内存与磁盘上限（L3a / M28 / M29）】');

  // ---------- 源码级防回退 ----------
  check(!/_textCount > 1000000/.test(html), '旧的"100 万行才裁剪"逻辑已移除');
  check(!/var softLimit/.test(html), 'DOM 裁剪不再各写一份软上限变量');
  check(/_textDataMaxBytes: 8 \* 1024 \* 1024/.test(html), '紧凑缓冲有字节预算');
  const trimCalls = (html.match(/trimOutputDom\(mid, el/g) || []).length;
  check(trimCalls >= 4, '三处 DOM 裁剪入口都收敛到 trimOutputDom', trimCalls);
  check(/function bufferTrimToBytes/.test(html) && /function bufferCompactCapacity/.test(html),
    '有按字节裁剪 + 容量收缩两个函数');

  check(/DEBUG_LOG_MAX_BYTES/.test(mainRs) && /fn debug_log_rotate/.test(mainRs) && /SEAHI_DEBUG_LOG/.test(mainRs),
    'L3a：调试日志有上限 / 轮转 / 开关');
  check(/const LOG_CACHE_MAX_BYTES: u64 = 8 \* 1024 \* 1024;/.test(mainRs)
     && /const LOG_CACHE_MAX_TOTAL_BYTES: u64 = 64 \* 1024 \* 1024;/.test(mainRs),
    'M28：会话缓存有单文件与目录总预算');
  check(/app\.emit\(\s*"log-cache-capped"/.test(mainRs), 'M28：后端触顶时通知前端（不静默）');
  check(/listen\('log-cache-capped'/.test(html), 'M28：前端接了这个事件');
  check(/fn enforce_log_cache_limit_in\(/.test(mainRs) && /active\.contains\(p\)/.test(mainRs),
    'M28：清理时跳过正在写入的文件');

  // ---- issue #22：「清除内容」必须把磁盘会话缓存也清掉 ----
  // 只清界面的话，关掉应用后 %APPDATA%\seahi-serial\log-cache\session-*.log 里仍是完整输出，
  // 而用户以为自己已经清掉了（隐私预期不符）。三处一起守着：
  // ① 前端 clearLog 真的调了后端命令；② 后端命令在 invoke_handler 里注册了；③ 按钮的说明写明会清磁盘缓存。
  check(/invoke\('clear_log_cache'/.test(html), '★ 「清除内容」会把磁盘会话缓存一起清掉（不再只清界面）');
  check(/clear_log_cache,/.test(mainRs) && /fn clear_log_cache\(/.test(mainRs),
    '后端 clear_log_cache 存在且已注册（否则前端那句 invoke 会静默失败）');
  check(/fn truncate_log_cache_session\(/.test(mainRs) && /set_len\(0\)/.test(mainRs),
    '截断用独立写句柄（append 句柄在 Windows 上 set_len 会 ACCESS_DENIED）');
  check(/title="清除内容（同时清空磁盘会话缓存）"/.test(html) && /aria-label="清除内容"/.test(html),
    '「清除内容」的悬停说明写明会清磁盘缓存；控件名仍是短的 aria-label');

  // ---- 主题：下拉面板容器的底色只许用不透明的 var(--surface-1) ----
  // v0.5.6 踩过：5 套深色主题把「发送历史选中项」的 rgba 底色误并进下拉容器选择器组，
  // 整个面板变成半透明 —— 底下的工具栏/日志区直接透出来（波特率列表里能看见「选择日志目录」）。
  {
    const styleText = (html.match(/<style>([\s\S]*?)<\/style>/) || ['', ''])[1].replace(/\/\*[\s\S]*?\*\//g, '');
    const bad = [];
    for (const m of styleText.matchAll(/([^{}]+)\{([^{}]*)\}/g)) {
      if (!/\.(?:sel-drop|baud-dropdown|send-as-drop|send-hist)(?![\w-])/.test(m[1])) continue;
      for (const d of m[2].matchAll(/(?:^|;)\s*background(?:-color)?\s*:\s*([^;]+)/g)) {
        if (!/^var\(--surface-1\)$/.test(d[1].trim())) {
          bad.push(m[1].trim().split('\n').pop().trim() + ' => ' + d[1].trim());
        }
      }
    }
    check(bad.length === 0,
      '下拉面板容器只许用不透明的 var(--surface-1)（写过 rgba 就是整块面板半透明）', bad.join(' | '));
  }
  // ---------- 行为级：紧凑缓冲按字节裁剪 ----------
  const sbM = {
    console,
    TextEncoder,
    monitors: {},
    _typeMap: { recv: 0, send: 1, sys: 2, err: 3 },
    logCacheScheduleFlush() {},
    // bufferPush 现在还会回灌日志（S7）；这一段只测紧凑缓冲，给个桩即可
    mcpLogPush() {},
    // 通道名规则（bufferPush 会用它，实际值无所谓 —— mcpLogPush 是桩）
    mcpSerialLogChannels() { return { rx: 'serial:x:rx', tx: 'serial:x:tx' }; },
    document: { getElementById() { return null; }, addEventListener() {} },
  };
  vm.createContext(sbM);
  const bufConsts = ['TEXT_BUF_INIT', 'TEXT_IDX_INIT']
    .map((n) => (new RegExp('var ' + n + ' = ([^;]+);').exec(html) || [])[0])
    .filter(Boolean).join('\n');
  vm.runInContext([
    bufConsts,
    extractFunction('bufferPush'),
    extractFunction('bufferTrimOld'),
    extractFunction('bufferTrimToBytes'),
    extractFunction('bufferCompactCapacity'),
    extractFunction('bufferEnforceBudget'),
  ].join('\n'), sbM);

  const makeMon = (initCap, budget) => ({
    isConnected: false, _bufferStart: 0,
    _textData: new Uint8Array(initCap), _textDataLen: 0,
    _textDataMaxBytes: budget,
    _textOffsets: new Uint32Array(64), _textTypes: new Uint8Array(64),
    _textTsLens: new Uint16Array(64), _textCount: 0,
  });
  const pushLines = (mid, n) => {
    for (let i = 0; i < n; i++) sbM.bufferPush(mid, 'recv', '', 'LINE-' + String(i).padStart(3, '0') + '\n');
  };

  sbM.monitors.small = makeMon(1024, 4096);
  pushLines('small', 2000);   // 每行 9~10 字节 ⇒ 约 19KB，远超 4096 预算
  const small = sbM.monitors.small;
  check(small._textDataLen <= 4096, '超出字节预算后被裁剪', small._textDataLen);
  check(small._textCount > 0 && small._textCount < 2000, '裁剪后仍保留尾部数据（不是清空）', small._textCount);

  const tail = new TextDecoder().decode(small._textData.subarray(0, small._textDataLen));
  check(tail.includes('LINE-1999'), '保留的是最新数据：最后一行还在', tail.slice(-24));
  check(!tail.includes('LINE-000'), '最旧的行已被裁掉');

  // 容量收缩：初始给 4 MiB，裁剪后应回落到 1 MiB 下限（不再单调增长）
  sbM.monitors.big = makeMon(4 * 1024 * 1024, 4096);
  pushLines('big', 2000);
  const big = sbM.monitors.big;
  check(big._textData.length === sbM.TEXT_BUF_INIT,
    '裁剪后容量收缩到起步值（64 KB）而不单调增长', big._textData.length);

  // 预算极小时也不能把缓冲清空
  sbM.monitors.tiny = makeMon(1024, 8);
  pushLines('tiny', 5);
  const tiny = sbM.monitors.tiny;
  check(tiny._textCount >= 1 && tiny._textDataLen > 0, '预算极小时仍保留最后一行（不清空）', tiny._textCount);

  // ---------- M29-d：容量起步值 + 扩容正确性 ----------
  check(/new Uint8Array\(TEXT_BUF_INIT\)/.test(html) && /var TEXT_BUF_INIT = 64 \* 1024;/.test(html),
    'M29-d：紧凑存储改为小容量起步（不再每个监视器预分配 1.7 MB）');
  check(/nOffsets\.set\(m\._textOffsets\)/.test(html), '索引数组扩容时拷贝旧数据');
  check(/bufferCompactCapacity\(monitors\[mid\]\);/.test(html), '「清空输出」时回收紧凑存储容量');
  // 三条监视器创建路径（createMonitorPane / addWslMonitor / initWslMonitor）都必须设字节预算，
  // 否则 bufferEnforceBudget 里 `len <= undefined` 恒为 false、`undefined >> 1` 为 0，
  // 会把该监视器的紧凑缓冲裁成只剩一行（保存/复制全废）—— 这个 bug 真实发生过。
  const bufDeclSites = (html.match(/_textData: new Uint8Array\(/g) || []).length;
  const budgetSites = (html.match(/_textDataMaxBytes:/g) || []).length;
  check(bufDeclSites > 0 && bufDeclSites === budgetSites,
    '每条监视器创建路径都设了字节预算', bufDeclSites + ' vs ' + budgetSites);
  check(!/_textData: new Uint8Array\(1024 \* 1024\)/.test(html), '没有遗留的 1 MB 预分配创建路径');

  // 跨扩容边界的回归防护：曾经只 new 更大的数组就替换 ⇒ 已积累的偏移表被清零，
  // 保存/复制/历史加载会读到错乱数据。原来要 10 万行才踩到，容量调小后 4096 行就会触发。
  sbM.monitors.grow = makeMon(64 * 1024, 64 * 1024 * 1024);   // 预算放大，确保只扩容不裁剪
  pushLines('grow', 5000);
  const grow = sbM.monitors.grow;
  check(grow._textCount === 5000, '写完 5000 行（跨过 4096 的扩容边界）', grow._textCount);
  check(grow._textOffsets[4095] > 0 && grow._textOffsets[4095] < grow._textOffsets[4096],
    '跨扩容边界后旧偏移仍有效（没被清零）',
    grow._textOffsets[4095] + ' / ' + grow._textOffsets[4096]);
  check(grow._textOffsets[4999] === grow._textDataLen, '最后一个偏移等于数据总长',
    grow._textOffsets[4999] + ' / ' + grow._textDataLen);

  // 空闲监视器（比如从没打开过的 WSL 分栏、加过又没用的额外监视器）容量能收回到起步值
  const idle = makeMon(4 * 1024 * 1024, 8 * 1024 * 1024);
  idle._textOffsets = new Uint32Array(200000);
  idle._textTypes = new Uint8Array(200000);
  idle._textTsLens = new Uint16Array(200000);
  sbM.monitors.idle = idle;
  vm.runInContext('bufferCompactCapacity(monitors.idle)', sbM);
  check(idle._textData.length === sbM.TEXT_BUF_INIT && idle._textOffsets.length === sbM.TEXT_IDX_INIT,
    '空闲监视器容量可回收到底线', idle._textData.length + ' / ' + idle._textOffsets.length);

  // 防御：漏设 _textDataMaxBytes 时回退到默认预算，而不是把缓冲裁空
  sbM.monitors.nofield = makeMon(64 * 1024, 8 * 1024 * 1024);
  delete sbM.monitors.nofield._textDataMaxBytes;
  pushLines('nofield', 200);
  check(sbM.monitors.nofield._textCount === 200,
    '漏设字节预算时回退到默认值（不会把缓冲裁成一行）', sbM.monitors.nofield._textCount);

  // ---------- 行为级：DOM 裁剪（延后，而不是永久跳过）----------
  const listeners = {};
  let selection = '';
  const sbD = {
    console,
    monitors: {},
    window: { getSelection() { return { toString() { return selection; } }; } },
    _els: {},
    document: {
      addEventListener(type, fn) { listeners[type] = fn; },
      getElementById(id) { return sbD._els[id] || null; },
    },
  };
  vm.createContext(sbD);
  const domConsts = ['OUT_DOM_MAX_LINES', 'OUT_DOM_SOFT_LIMIT', 'OUT_DOM_HARD_LIMIT']
    .map((n) => (new RegExp('var ' + n + ' = (\\d+);').exec(html) || [])[0])
    .filter(Boolean).join('\n');
  vm.runInContext([
    domConsts,
    extractFunction('hasTextSelection'),
    extractFunction('trimOutputDom'),
  ].join('\n'), sbD);
  check(sbD.OUT_DOM_MAX_LINES === 10000 && sbD.OUT_DOM_SOFT_LIMIT === 15000 && sbD.OUT_DOM_HARD_LIMIT === 60000,
    'DOM 三档上限齐备（10000 / 15000 / 60000）',
    [sbD.OUT_DOM_MAX_LINES, sbD.OUT_DOM_SOFT_LIMIT, sbD.OUT_DOM_HARD_LIMIT].join('/'));

  const fakeOut = (n) => {
    const el = {
      children: [], _lineCount: n, scrollTop: 0, scrollHeight: n * 10,
      get firstChild() { return this.children[0] || null; },
      removeChild(c) {
        const i = this.children.indexOf(c);
        if (i >= 0) { this.children.splice(i, 1); this.scrollHeight -= 10; }
        return c;
      },
    };
    for (let i = 0; i < n; i++) el.children.push({ classList: { contains() { return false; } } });
    return el;
  };

  // A. 正常情况：与旧行为一致
  const elA = fakeOut(20000);
  elA.scrollTop = 5000;
  sbD.monitors.main = { _bufferStart: 0 };
  sbD._els['main-output'] = elA;
  const removedA = sbD.trimOutputDom('main', elA);
  check(elA.children.length === 10000, '正常：超过 15000 行裁到 10000', elA.children.length);
  check(removedA === 10000 && sbD.monitors.main._bufferStart === 10000, '返回并累计移除的非空行数', removedA);
  // 行号计数器**不能**因为裁剪而回退：残留行的行号是按它写死的，减回去就会让新行复用
  // 屏幕上的行号（行号重复）。裁掉的只是 DOM，不是"行号的历史"。（2026-09 审计发现）
  check(elA._lineCount === 20000, '裁剪不改行号计数器（减回去会让新行与残留行重号）', elA._lineCount);
  check(elA.scrollTop === 0, '移除高度远超滚动位置时 scrollTop 收敛到 0', elA.scrollTop);

  // B. 用户在顶部看历史：只裁到硬上限，不再无限跳过
  const elB = fakeOut(70000);
  sbD.monitors.main = { _bufferStart: 0 };
  const removedB = sbD.trimOutputDom('main', elB);
  check(elB.children.length === 60000, '在顶部时只裁到硬上限 60000（不再无限增长）', elB.children.length);
  check(removedB === 10000, '只移除超出部分，最小干预', removedB);

  // C. 有选区：仍受硬上限约束 + 标记待补裁，选区消失后补裁
  selection = 'selected text';
  const elC = fakeOut(70000);
  elC.scrollTop = 400000;
  const monC = { _bufferStart: 0 };
  sbD.monitors.main = monC;
  sbD._els['main-output'] = elC;   // 补裁监听要靠 id 找到同一个元素
  sbD.trimOutputDom('main', elC);
  check(elC.children.length === 60000, '有选区时仍受硬上限约束', elC.children.length);
  check(monC._domTrimPending === true, '有选区且仍超标 → 标记待补裁（不是永久跳过）');
  check(elC.scrollTop === 300000, '滚动被补偿：视觉位置保持不动', elC.scrollTop);

  const scMarker = "document.addEventListener('selectionchange', function() {";
  const scStart = html.indexOf(scMarker);
  const scEnd = html.indexOf('\n});', scStart);
  check(scStart > 0 && scEnd > scStart, 'index.html 注册了 selectionchange 补裁监听');
  vm.runInContext('var onSelectionChange = function() {'
    + html.slice(scStart + scMarker.length, scEnd + 1) + '};', sbD);
  selection = '';
  sbD.onSelectionChange();
  check(elC.children.length === 10000, '选区消失后补裁到正常上限 10000', elC.children.length);
  check(monC._domTrimPending === false, '补裁完成后清掉待裁标记');

  // D. force：用户已滚回底部，忽略保护
  const elD = fakeOut(20000);
  sbD.monitors.main = { _bufferStart: 0 };
  sbD.trimOutputDom('main', elD, true);
  check(elD.children.length === 10000, 'force=true（滚回底部）时忽略保护直接裁到 10000', elD.children.length);

  // E. 首节点是被插进来的**文本节点**（输出区是 contenteditable，用户打字/粘贴就会有）：
  //    老代码直接取 `el.firstChild.classList` 会抛 TypeError，而调用方的 catch 只 console.warn
  //    → 裁剪永久失效、DOM 无上限增长（M29 修过的缺陷会这样复活）。2026-09 修。
  const elE = fakeOut(20000);
  elE.children.unshift({ nodeType: 3 });     // 文本节点：没有 classList
  elE.scrollTop = 5000;                      // 不在顶部 → 走"正常裁剪"那条路
  sbD.monitors.main = { _bufferStart: 0 };
  let trimThrew = null;
  try { sbD.trimOutputDom('main', elE); } catch (e) { trimThrew = String(e); }
  check(trimThrew === null, '首节点是文本节点时不能抛异常（抛了裁剪就永久失效）', trimThrew);
  check(elE.children.length === 10000, '文本节点被一并清掉，元素行数仍收敛到上限', elE.children.length);
  check(sbD.monitors.main._bufferStart === 10000, '文本节点不算「非空行」（行号/缓冲区起点不能虚增）',
    sbD.monitors.main._bufferStart);

  console.log('\n【MCP 服务器（入口 / 协议 / 配置隔离）】');

  const mcpBtnIdx = html.indexOf('id="mcpBtn"');
  const themeIdx = html.indexOf('id="themeStyleWrap"');
  check(mcpBtnIdx > 0, '标题栏有 MCP 图标');
  check(mcpBtnIdx > 0 && themeIdx > 0 && mcpBtnIdx < themeIdx,
    'MCP 图标在「风格」下拉的左边', mcpBtnIdx + ' vs ' + themeIdx);
  // 顶栏间距：以前各控件自带 margin（图标按钮 12 / 提交issue·更新 8 / 主题开关 10 /
  // 加监视器 0+app-info 10），相邻间距在 8·10·12 之间跳，肉眼看着不齐。现在统一成容器的 gap。
  // 取 8px：先试过 12px（三种里的最大值），整条栏比原先松，用户反馈不符合原先的审美。
  check(/\.global-bar \{[\s\S]{0,1200}?gap:8px;/.test(html), '顶栏用容器 gap 统一定义间距（8px）');
  check(!/\.global-bar \{[\s\S]{0,1200}?gap:12px;/.test(html), '没有留下 12px 那版（太松）');
  {
    // 结束标记必须带 `<div class=`：只写 `win-ctrl` 会命中**前面的 CSS 规则**（位置比顶栏还靠前），
    // 切片直接成空串 —— 那种"空切片恒真/恒假"的断言最会骗人，所以这里还断言了长度。
    const barFrom = html.indexOf('<div class="global-bar"');
    const barTo = html.indexOf('<div class="win-ctrl"');
    const bar = (barFrom >= 0 && barTo > barFrom) ? html.slice(barFrom, barTo) : '';
    check(bar.length > 500, '取到了顶栏标记片段（否则下面的检查都是空转）', bar.length);
    check(!/style="margin-(left|right)/.test(bar) && !/margin-left:12px/.test(bar),
      '顶栏控件不再各自内联 margin（那是间距不齐的根源）');
    const ruleOf = (sel) => {
      const re = new RegExp('^' + sel.replace(/[.#]/g, '\\$&') + ' \\{[^}]*\\}', 'm');
      return (re.exec(html) || [''])[0];
    };
    ['.app-info', '.issue-btn', '.update-btn', '.theme-switch', '#mcpBtn'].forEach((sel) => {
      const r = ruleOf(sel);
      check(r !== '' && !/margin-(left|right)/.test(r), '顶栏 ' + sel + ' 不再自带左右 margin');
    });
  }
  // ===== 帮助按钮（2026-11）：在「提交issue」右侧，跳到在线文档 =====
  check(/class="issue-btn help-btn"[^>]*open_url[^>]*https:\/\/seahi-serial\.c-hi\.cn\/guide\/quick-start/.test(html),
    '帮助按钮在「提交issue」右侧，点击打开在线指南');
  check(/class="issue-btn help-btn"[^>]*aria-label="帮助"/.test(html),
    '帮助按钮有简短的 aria-label（控件注册表拿它当名字，title 只是悬停说明）');
  check(/class="issue-btn help-btn"[\s\S]{0,2200}?fill="currentColor"/.test(html),
    '帮助图标是内联 SVG + currentColor（跟随主题换色）');
  check(!/class="issue-btn help-btn"[\s\S]{0,2200}?#bfbfbf/.test(html),
    '帮助图标没有抄进图形源里写死的 #bfbfbf');
  check(/id="mcpBtn"[\s\S]{0,1400}?fill="currentColor"/.test(html),
    '图标是内联 SVG 且用 currentColor（能跟主题换色）');
  check(!/id="mcpBtn"[\s\S]{0,1400}?#bfbfbf/.test(html),
    '没有把图形源里写死的 #bfbfbf 抄进来');
  // 2026-09 换过一版图标（用户给的 MCP.svg）：钉住新图形的起点，防止回退成旧的那份
  check(/id="mcpBtn"[\s\S]{0,400}?<path d="M895\.67 256\.204/.test(html),
    '图标是新版 MCP.svg 的那份（viewBox 1024、单条 path）');
  // 图形源**不留在仓库里**：图标本体就是 index.html 里那段内联 SVG，那才是唯一真源。
  // 留着一份 .svg 只会让人以为改它能生效（它其实不会被任何地方引用）。
  check(!fs.existsSync(path.join(root, 'mcp.svg'))
    && !fs.existsSync(path.join(root, 'doc', 'IMG', 'mcp.svg')),
    '仓库里不再留图形源 svg（避免出现"改了不生效"的第二份真源）');
  check(/<span class="mcp-dot" id="mcpDot">/.test(html), '图标上有状态点');
  // 图标颜色与「风格」下拉里的图标同一个 token（用户要求"和风格那个图标一个色"）
  check(/#mcpBtn \{[^}]*color:var\(--text\)/.test(html),
    'MCP 图标显式用 var(--text)（与 .sel 的「风格」控件同色）');
  check(/^\.sel \{[^}]*color:var\(--text\)/m.test(html),
    '「风格」下拉确实也是 var(--text)（两边同 token，才不会一边亮一边暗）');
  // 同色 ≠ 同观感：螺旋形墨量比调色板大，看着更亮，所以要单独压一点亮度
  check(/#mcpBtn > svg \{ opacity:\.8; \}/.test(html),
    '图形本身压到 0.8 亮度（用户实测反馈"显得更亮、不是灰的"）');
  check(!/#mcpBtn \{[^}]*opacity/.test(html),
    '亮度只能压在 svg 上：挂在 #mcpBtn 会把右下角状态点一起压暗（那是状态指示，不能失真）');

  // 用户改主意了：**一个切换按钮**（原来并排的"启用/关闭"两个按钮已删）
  check(/id="mcpToggleBtn"[^>]*onclick="mcpToggleEnabled\(\)"/.test(html), '有且只有一个切换按钮');
  check(!/id="mcpEnableBtn"|id="mcpDisableBtn"/.test(html), '两个并列按钮已删除');
  check(/function mcpToggleEnabled\(\)/.test(html), '切换函数存在');
  check(/var running = !!\(_mcpStatus && _mcpStatus\.running\);\s*\n\s*mcpSetEnabled\(!running\);/.test(html),
    '切换以最近一次真实状态为准（不靠界面猜）');
  check(/tg\.textContent = running \? '关闭 MCP 服务器' : '启用 MCP 服务器'/.test(html),
    '按钮文案写的是"点了会发生什么"（关着→启用 / 开着→关闭）');
  check(/_mcpBusy = true;/.test(html) && /tg\.disabled = !!_mcpBusy;/.test(html),
    '命令发出期间按钮禁用（连点会陆续发两条相反的 IPC）');
  check(/id="mcpUrl"/.test(html) && /id="mcpClientCfg"/.test(html) && /id="mcpPrompt"/.test(html)
    && /id="mcpStreamableUrl"/.test(html) && /id="mcpClientCfgStreamable"/.test(html),
    '弹窗有 两种传输各自的「地址 + 客户端配置」+ MCP 安装提示词 + CLI 接入提示词，共六块');
  const copyBtns = (html.match(/onclick="mcpCopy\(/g) || []).length;
  check(copyBtns === 6, '六块各有一个复制按钮（MCP 五块 + CLI 提示词）', copyBtns);
  check(/id="cliPrompt"/.test(html) && /invoke\('cli_integration_prompt'\)/.test(html)
    && /kind === 'cliPrompt'/.test(html),
    'CLI 接入提示词有显示位、加载 invoke 和复制分支');
  // ⛔ 弹窗里**不再**摆"可复制的工作指引"（曾经有过一块「用法说明」，2026-10 删掉）。
  // 为什么删：那是三条兜底里最贵的一条 —— 贴进客户端「自定义指令 / Rules」的文字
  // **每次请求都会进上下文**，而 initialize.instructions 只在握手发一次、prompts 按需取、
  // 客户端不显示 prompts 时还有 mcp_status.nextSteps 让模型自己问到。
  // 这条地雷守着"别再加回来"：前端源码里出现指引正文的特征句子就算 fail。
  check(html.indexOf('按下面的顺序工作能省掉大部分来回') < 0
    && !/id="mcpInstructions"/.test(html),
    '弹窗里没有"可复制的工作指引"那块（更贵的那条路，别再摆回来）');
  // 用户要求删掉底部那行"版本 · 工具 · 请求 · 丢弃 · 发现文件"
  check(!/id="mcpMeta"/.test(html), '底部那行元信息已删除（界面不再占一行）');
  check(/stText\.title = parts\.join\(' · '\)/.test(html),
    '这些数字挪进状态文案的悬停提示（排查"丢了多少条"时还查得到）');
  check(/class="ble-modal-mask" id="mcpModal"/.test(html), '弹窗复用现有模态框外观');
  // 滚动条：同一个弹窗里不能一半是细灰条、一半是 Chromium 默认的白宽条。
  // 断言按"成员是否在这条规则的选择器列表里"来查，而不是钉死整段文本 —— 以后往里加
  // 选择器（这次就加了 MCP 弹窗主体）不必再改断言。
  const sbRuleSel = (/([^\n]*(?:,\s*\n[^\n]*)*) \{ width:10px; height:10px; \}/.exec(html) || [, ''])[1];
  const inSbRule = (s) => sbRuleSel.indexOf(s + '::-webkit-scrollbar') >= 0;
  check(inSbRule('.mcp-url') && inSbRule('.mcp-code') && inSbRule('#mcpModal .ble-modal-body'),
    '连接 URL / 客户端配置 / 安装提示词 / 弹窗主体（窗口太矮时滚动）都套上同一份滚动条规则');
  check(/\.mcp-url::-webkit-scrollbar-thumb,[\s\S]{0,220}?background-clip:content-box/.test(html),
    'MCP 弹窗的滚动条滑块与面板日志同一套配色（半透明中性灰）');
  // 横竖交汇处（corner）：只改 track/thumb 不够，漏了这块就留一个白色方块（用户截图指出来了）
  check(/\.mcp-code::-webkit-scrollbar-corner,[\s\S]{0,120}?\{ background:transparent; \}/.test(html),
    '滚动条交汇处不再是默认白方块（MCP 弹窗）');
  check(/\.ble-log::-webkit-scrollbar-corner,[\s\S]{0,400}?background:transparent/.test(html),
    '滚动条交汇处一并覆盖数据日志区（同一个毛病，别只修看得见的那一处）');
  // 横竖交汇处（corner）：只改 track/thumb 不够，漏了这块就留一个白色方块（用户截图指出来了）。
  // ⚠️ 原来这条钉的是"corner 规则数量 === 4" —— 而**加一个可滚动区就得来改这个数字**，
  // 偏偏"加可滚动区"正是最容易漏 corner 的时刻（2026-09 补 6 处滚动条时它当场 fail 了）。
  // 改成按**选择器集合对账**：凡是"设了尺寸的滚动条规则"，都必须有一条同名 corner 规则。
  // 判定取选择器末段（`.output` / `.ble-modal-body`），这样主题前缀（`[data-theme=…] .output`）
  // 不会误报；而**有意隐藏**的写法（`display:none`，如 .sel-drop / xterm）本来就不需要 corner。
  {
    const tailOf = (s) => s.trim().replace(/::?[a-z-]+.*$/i, '').trim().split(/\s+/).pop();
    const needCorner = new Set();
    for (const m of html.matchAll(/([^{}]+)::-webkit-scrollbar\s*\{([^{}]*)\}/g)) {
      if (!/width\s*:/.test(m[2]) || /display\s*:\s*none/.test(m[2])) continue;
      m[1].split(',').forEach((s) => { const t = tailOf(s); if (t) needCorner.add(t); });
    }
    const haveCorner = new Set();
    for (const m of html.matchAll(/([^{}]+)::-webkit-scrollbar-corner[^{}]*\{/g)) {
      m[1].split(',').forEach((s) => { const t = tailOf(s); if (t) haveCorner.add(t); });
    }
    const noCorner = [...needCorner].filter((s) => !haveCorner.has(s));
    check(needCorner.size >= 4,
      '确实扫到了"设了尺寸的滚动条规则"（数量太少说明抽取口径坏了，这条就成了自我安慰）',
      String(needCorner.size));
    check(noCorner.length === 0,
      '★ 每个设了尺寸的滚动条区都写了 corner（漏了就是横竖交汇处一个白方块）',
      noCorner.join(' | '));
  }
  // 标题在上、内容占满整行；复制按钮压在**内容框内的右上角**（用户指定的两轮调整结果）
  check(/\.mcp-label \{ display:block; font-size:12px; color:var\(--text-d\); margin-bottom:5px; \}/.test(html),
    '标题单独一行（不再和内容左右并排）');
  check(/\.mcp-box \{ position:relative; \}/.test(html)
    && /\.mcp-copy-btn \{ position:absolute; top:3px; right:4px;/.test(html),
    '复制按钮绝对定位在内容框右上角');
  check(/class="ble-modal-btn mcp-copy-btn"/.test(html)
    && (html.match(/class="ble-modal-btn mcp-copy-btn"/g) || []).length === 6,
    '六块内容各有且只有一个复制按钮（MCP 五块 + CLI 提示词）',
    (html.match(/class="ble-modal-btn mcp-copy-btn"/g) || []).length);
  check(/<div class="mcp-box">\s*\n\s*<span class="mcp-url" id="mcpUrl"><\/span>\s*\n\s*<button class="ble-modal-btn mcp-copy-btn"/.test(html),
    '按钮和 URL 在同一个定位容器里（用户举的例子：URL 框的右上角）');
  check(/padding:26px 64px 5px 8px;/.test(html) && /padding:8px 64px 8px 8px;/.test(html),
    '内容右侧留出按钮的位置（按点击后变宽的"已复制"算，否则会盖住内容）');
  // 单行内容必须**整体下移一行**给按钮让位 —— 用几何关系断言，避免只改数字改出重叠
  {
    const urlRule = (/\.mcp-url \{[^}]*\}/.exec(html) || [''])[0];
    const btnRule = (/\.mcp-copy-btn \{[^}]*\}/.exec(html) || [''])[0];
    const padTop = +((/padding:(\d+)px 64px/.exec(urlRule) || [, 0])[1]);
    const btnTop = +((/top:(\d+)px/.exec(btnRule) || [, 0])[1]);
    const btnH = +((/height:(\d+)px/.exec(btnRule) || [, 0])[1]);
    check(padTop >= btnTop + btnH,
      'URL 内容下移一整行避开按钮（上内边距 ' + padTop + 'px ≥ 按钮底边 ' + (btnTop + btnH) + 'px）');
    const lh = +((/line-height:(\d+)px/.exec(urlRule) || [, 0])[1]);
    const padBottom = +((/padding:\d+px 64px (\d+)px/.exec(urlRule) || [, 0])[1]);
    const minH = +((/min-height:(\d+)px/.exec(urlRule) || [, 0])[1]);
    check(minH === padTop + lh + padBottom,
      'min-height 与内边距 + 行高一致（' + minH + ' = ' + padTop + '+' + lh + '+' + padBottom + '）');
  }
  check(/\.mcp-url \{ display:block; box-sizing:border-box; min-height:49px; line-height:18px;/.test(html),
    'URL 框：块级 + border-box + 与内边距对齐的最小高度');
  check(/\.mcp-url \{ display:block;/.test(html),
    'URL 是 span，必须 display:block —— 以前靠"是 flex 子项"被块级化，现在不在 flex 里了');
  check(!/mcp-field-head/.test(html), '标题行容器已删除（上下结构后不再需要）');
  check(/overflow-y:auto;/.test(html.split('id="mcpModal"')[1] || ''),
    '弹窗主体可滚动（窗口太矮时不会把内容裁掉）');
  check(/listen\('mcp-status-changed'/.test(html), '前端监听后端的状态变化事件');
  // 会话增减现在会推状态（后端 transport 里调 core.emit_status）。钉住两端：
  // 后端"连上/断开各推一次"由 Rust 测试 session_add_and_remove_push_status_to_the_ui 守着；
  // 这里守前端——事件来了必须用 payload 重画，而不是拿旧缓存重画（那样等于没更新）。
  check(/listen\('mcp-status-changed', function\(ev\) \{[\s\S]{0,160}?_mcpStatus = ev && ev\.payload;/.test(html),
    '状态事件必须用 ev.payload 更新缓存再重画（不能用旧 _mcpStatus 重画，那样界面永远不变）');
  check(/function openMcpModal\(\)[\s\S]{0,600}?refreshMcpStatus\(\);/.test(html),
    '打开弹窗时主动拉一次状态（推送漏了也能纠正）');

  // ---- MCP 模块源码（命令实现与隔离性都在这里，不在 main.rs）----
  const mcpDir = path.join(root, 'src-tauri', 'src', 'mcp');
  const mcpFiles = ['mod.rs', 'protocol.rs', 'transport.rs', 'aiconfig.rs', 'bridge.rs', 'loghub.rs', 'calllog.rs', 'registry.rs', 'report.rs'];
  const mcpSrc = mcpFiles
    .map((f) => fs.readFileSync(path.join(mcpDir, f), 'utf8'))
    .join('\n');
  // 生产代码部分（去掉测试模块）：
  // "绝不碰 config.json" 这类断言针对生产代码 —— 测试里为了验证隔离会故意造一个 config.json。
  //
  // ⚠️ 切点必须是**真正的测试模块**（`#[cfg(test)]` 紧跟 `mod tests`），不能是"第一个
  // `#[cfg(test)]`"：条目级的 cfg(test) 会让切片过早截断。这个坑踩过两次 ——
  // 一次是 `protocol.rs` 里的 `test_panic` 工具，一次是 `mod.rs` 里单测专用的 `test_ui` 字段
  // （它出现在 `serve()` 之前，于是"停机标志只有一处复位"这类断言看到的是一片空白，直接误报失败）。
  const mcpProd = mcpFiles
    .map((f) => {
      const s = fs.readFileSync(path.join(mcpDir, f), 'utf8');
      const m = /#\[cfg\(test\)\]\s*\nmod tests\b/.exec(s);
      return m ? s.slice(0, m.index) : s;
    })
    .join('\n');

  // ---- 前后端契约 ----
  const mcpCmds = ['mcp_status', 'mcp_set_enabled', 'mcp_reset_token', 'mcp_client_config'];  mcpCmds.forEach((c) => {
    check(new RegExp("invoke\\('" + c + "'").test(html), '前端调用 ' + c);
    check(new RegExp('fn ' + c + '\\(').test(mcpSrc), '后端实现 ' + c);
    check(new RegExp('^\\s*mcp::' + c + ',\\s*$', 'm').test(mainRs), '后端已注册 ' + c);
  });
  // CTS 的界面呈现（A 方案）：读到/收到 2A2B·2A0F 时调后端解读 ——
  // **解码只有 Rust 一份**（与 MCP 的 ble_cts_time 共用 ble_cts_decode + ble_cts_summary）。
  // 放在这里而不是 BLE 段前面：`mainRs`/`mcpSrc` 要到这一节才定义（引用在前会直接崩）。
  check(/fn ble_cts_decode_value\(/.test(mainRs) && /^\s*ble_cts_decode_value,\s*$/m.test(mainRs),
    'Rust 侧有 ble_cts_decode_value 且已注册（漏注册 = 解读失败: command not found）');
  check(/pub\(crate\) fn ble_cts_summary\(/.test(mainRs)
    && /cap_text_summary\(crate::ble_cts_summary\(v\)\)/.test(mcpSrc),
    '界面日志与 MCP 文本摘要**共用同一份** ble_cts_summary（不许两种说法）');
  // Local Time Information 的两个字段必须按 SIG 的 GATT Specification Supplement 解：
  //   · DST Offset 的值是 **15 分钟单位**：0 标准 / 2 半小时夏令时 / 4 夏令时 / **8 双倍夏令时** / 255 未给出；
  //   · Time Zone `-128` = **未给出时区**（不是 -32:00）。
  // 回归：这一档曾经整体错了一档（2 当成 +1h、4 当成 +2h、合法的 8 被说成保留值），
  // 还把 -128 算成一个确定的 -32:00 —— 时区对、时间对，只有 DST 差半小时，肉眼看不出来。
  check(/\n\s*2 => \("半小时夏令时", Some\(30\)\)/.test(mainRs)
    && /\n\s*4 => \("夏令时", Some\(60\)\)/.test(mainRs)
    && /\n\s*8 => \("双倍夏令时", Some\(120\)\)/.test(mainRs)
    && /matches!\(dst, 0 \| 2 \| 4 \| 8 \| 255\)/.test(mainRs)
    && /tz_raw == -128/.test(mainRs),
    'DST 偏移按 SIG 规范（15 分钟单位：2=+30 / 4=+60 / 8=+120），时区 -128 当"未给出"处理');
  // CTS 自动解读（B 方案）：`ble_get_output` 的条目里带 charUuid + hex 时**就地**补
  // decoded/decodedSummary —— AI 读一次日志就看到"设备现在几点"，不用再单独调 ble_cts_time。
  check(/attach_cts_decodes\(&mut all\)/.test(mcpSrc)
    && /fn attach_cts_decodes\(items: &mut \[Value\]\)/.test(mcpSrc),
    'ble_get_output 的条目会就地附上 CTS 解读（省掉一次 ble_cts_time 往返）');
  // ⚠️ 判据必须**只看 charUuid**：描述符行给的是 descUuid（CCCD 0x2902 的值也是 2 字节 0100），
  // 一旦按它去解就会把一个"通知开关"说成一个确定的时区 —— 错得很像真的，比不解读更糟。
  {
    const ctsAttachBody = (mcpSrc.match(/fn attach_cts_decodes[\s\S]*?\n\}/) || [''])[0];
    check(/it\.get\("charUuid"\)/.test(ctsAttachBody) && !/descUuid/.test(ctsAttachBody),
      '解读判据只看 charUuid：描述符的值（CCCD 也是 2 字节）一概不解读',
      ctsAttachBody.slice(0, 120));
    check(/"2a2b" => 10[\s\S]{0,120}?"2a0f" => 2[\s\S]{0,80}?"2a14" => 4/.test(ctsAttachBody)
      && /bytes\.len\(\) != want/.test(ctsAttachBody),
      '三个短号（2a2b=10 / 2a0f=2 / 2a14=4）都要认，长度不符不猜');
  }
  // 摘要里要把解读结果**提到最前面**：通用渲染按预算只展开前几个键，正好可能把那行
  // 人话时间挤出去（"读一次就知道设备几点"这个目的就落空了 —— 契约测试会因此失败）。
  check(/fn summarize_ble_output\(/.test(mcpSrc) && /decodedSummary/.test(mcpSrc)
    && /tool == "ble_get_output"[\s\S]{0,120}?summarize_ble_output\(v\)/.test(mcpSrc),
    'ble_get_output 的文本摘要会把解读出来的时间提到最前面');
  check(/AI_CONFIG_FILE: &str = "ai-config\.json"/.test(mcpSrc), 'AI 配置写独立文件 ai-config.json');
  check(!/save_config|load_config|backup_config/.test(mcpSrc),
    'MCP 模块绝不调用用户配置的读写命令（R5 的硬约束）');
  // 只查"当字面量用"的 config.json；注释里说明"绝不碰 config.json"是允许的
  check(!/["']config\.json["']/.test(mcpProd), 'MCP 生产代码里根本不把 config.json 当文件名用');
  check(/fn write_atomic/.test(mcpSrc) && /std::fs::rename\(&tmp, path\)/.test(mcpSrc),
    'AI 配置用临时文件 + rename 原子写（不重犯 M7）');
  check(/enabled: true/.test(mcpSrc) && /host: "127\.0\.0\.1"/.test(mcpSrc),
    '默认随程序启动，且只监听回环');
  // 要拦的是"真的绑 0.0.0.0"；测试数据里出现 "0.0.0.0" 是为了验证它会被拒，属正常
  check(!/bind\([^)]*0\.0\.0\.0/.test(mcpSrc) && !/host:\s*"0\.0\.0\.0"/.test(mcpSrc),
    '绝不把 0.0.0.0 当监听地址用（只监听回环）');
  check(/"\/healthz"/.test(mcpSrc) && /"\/sse"/.test(mcpSrc) && /"\/messages"/.test(mcpSrc),
    '有 /healthz、/sse、/messages 三个端点（遗留 SSE 那条路）');
  // ---- Streamable HTTP（2025-03-26+ 规范）：单端点三动词 ----
  check(/"\/mcp"/.test(mcpSrc) && /Method::POST, "\/mcp"/.test(mcpSrc)
    && /Method::GET, "\/mcp"/.test(mcpSrc) && /Method::DELETE, "\/mcp"/.test(mcpSrc),
    '有 /mcp 的 POST / GET / DELETE 三个动词');
  check(/fn post_mcp\(/.test(mcpSrc) && /fn get_mcp\(/.test(mcpSrc) && /fn delete_mcp\(/.test(mcpSrc),
    '三个处理函数都在（路由表里挂着，不是只写在文档里）');
  check(/with_session_header\(resp, &sid, is_new\)/.test(mcpSrc) && /MCP_SESSION_HEADER/.test(mcpSrc),
    '新会话下发 Mcp-Session-Id（客户端后续请求必须带回来）');
  check(/None => Response::builder\(\)[\s\S]{0,80}?\.status\(StatusCode::ACCEPTED\)/.test(mcpSrc),
    '通知回 202 + 空体（规范要求；回 200 加空 JSON 是错的）');
  check(/fn session_not_found\(/.test(mcpSrc) && /StatusCode::NOT_FOUND/.test(mcpSrc),
    '不认识的会话回 404（客户端据此重新 initialize；回 400 会让它一路失败）');
  check(/fn origin_allowed\(/.test(mcpSrc) && /origin_host_is_loopback/.test(mcpSrc),
    'Origin 只放行回环来源（防 DNS rebinding）');
  check(/fn protocol_version_problem\(/.test(mcpSrc) && /MCP_VERSION_HEADER/.test(mcpSrc),
    '校验 MCP-Protocol-Version（不认识的回 400，且消息里列出支持的版本）');
  check(/fn read_body_limited\(/.test(mcpSrc)
    && (mcpSrc.match(/read_body_limited\(req\)/g) || []).length >= 2,
    '/messages 与 /mcp 共用同一份带上限的读体逻辑（新入口不能绕过 1 MiB 上限）');
  // ⚠️ 判据必须是 `Session::kind`，**不能是 `tx`**：HTTP 会话按规范挂上 `GET /mcp` 流之后
  // tx 也是 Some —— 用 tx 判断会让这类客户端全部变成"不可淘汰"，4 个占满后第 5 个直接 429
  // （2026-09 实测证实：淘汰候选 = 0 → HTTP/1.1 429）。Rust 侧有回归测试守着。
  check(/http_session_evicted/.test(mcpSrc)
    && /filter\(\|\(_, s\)\| s\.kind == SessionKind::Http\)/.test(mcpSrc),
    '表满时只淘汰 HTTP 会话，且判据是 kind（不是 tx）');
  check(/pub enum SessionKind/.test(mcpSrc) && /kind: SessionKind::Sse/.test(mcpSrc)
    && /kind: SessionKind::Http/.test(mcpSrc),
    '两类会话有显式的 kind（淘汰策略的唯一判据）');
  check(/fn http_sessions_with_a_get_stream_are_still_evictable/.test(mcpSrc)
    && /fn delete_mcp_refuses_to_remove_an_sse_session/.test(mcpSrc),
    '两个回归测试都在：挂了 GET 流的 HTTP 会话仍可淘汰、DELETE 删不掉 SSE 会话');
  check(/keep_session_on_drop/.test(mcpSrc) && /keep_session: bool/.test(mcpSrc),
    'GET /mcp 的流断开只摘通道、不删会话（会话还要继续给 POST 用）');
  check(/transport_mode\(\)/.test(mcpSrc) && /serves_http\(\)/.test(mcpSrc) && /serves_sse\(\)/.test(mcpSrc)
    && !/TransportMode::Both/.test(mcpSrc) && /pub enum TransportMode[\s\S]{0,160}?Http,[\s\S]{0,40}?Sse,/.test(mcpSrc),
    '传输是**单档**的（http / sse；`both` 已删除 —— 两条不再同时提供）');
  check(/\(Method::GET, "\/sse"\) if mode\.serves_sse\(\)/.test(mcpSrc)
    && /\(Method::POST, "\/mcp"\) if mode\.serves_http\(\)/.test(mcpSrc),
    '/sse 与 /mcp 各自被档位守着（不在档里的端点落进 404 分支）');
  check(/"transport": mode\.as_str\(\)/.test(mcpSrc) && /"streamableHttp": mode\.serves_http\(\)/.test(mcpSrc),
    '状态里既有 transport 档位、也有派生的 streamableHttp（老客户端/老断言仍然能用）');
  check(/"urlStreamable"/.test(mcpSrc) || /url_streamable/.test(mcpSrc),
    '端点发现文件里带上了 Streamable HTTP 地址（安装器与外部工具要靠它）');
  check(/constant_time_eq/.test(mcpSrc), 'token 用定长比较');
  check(/event: endpoint/.test(mcpSrc), 'SSE 首帧下发 endpoint');
  check(/: ping/.test(mcpSrc), '有 SSE 心跳（防中间层断流）');
  check(/fn limits_json/.test(mcpSrc) && /maxSessions/.test(mcpSrc), '硬性上限可被 AI 查询');
  check(/E_USER_DENIED/.test(mcpSrc) && /E_UI_TIMEOUT/.test(mcpSrc),
    '自定义错误码已定义（供后续危险工具确认/前端桥超时使用）');
  check(/jsonrpc/.test(mcpSrc) && /"isError"/.test(mcpSrc),
    '工具失败返回 isError 而不是 JSON-RPC error（规范要求）');
  // 前提：不能开 panic=abort，否则工具里一次 panic 会杀掉整个进程
  check(!/panic\s*=\s*"abort"/.test(fs.readFileSync(path.join(root, 'src-tauri', 'Cargo.toml'), 'utf8')),
    'Cargo.toml 没有 panic=abort（工具 panic 不能杀进程）');
  // release 不带 DevTools（用户要求）。真正的开关是 tauri 的 cargo feature：
  //   tauri-runtime-wry 里 `with_devtools(...)` 整块被 `#[cfg(any(debug_assertions, feature = "devtools"))]` 门控，
  //   所以 release（debug_assertions 关闭）只要不开这个 feature，那段代码根本不编译 —— wry 的默认值 false 生效。
  // 注意 tauri.conf.json 里的 `"devtools": true` 是**死配置**：tauri 2.11.2/codegen/build 里没有任何代码读它
  //   （已逐个 crate 搜过），留着只会让人以为 release 开了 devtools。已删除，这里一并钉住别再回来。
  {
    const cargoToml = fs.readFileSync(path.join(root, 'src-tauri', 'Cargo.toml'), 'utf8');
    check(!/^tauri\s*=\s*\{[^}]*"devtools"/m.test(cargoToml) && !/^tauri\s*=\s*\{[^}]*\bdevtools\b/m.test(cargoToml),
      'tauri 没开 devtools feature（release 构建里 DevTools 会被编译掉）',
      (/^tauri\s*=.*$/m.exec(cargoToml) || [''])[0].trim());
    const conf = fs.readFileSync(path.join(root, 'src-tauri', 'tauri.conf.json'), 'utf8');
    check(!/"devtools"/.test(conf), 'tauri.conf.json 里不再写 devtools（那行没人读，只会误导）');
  }

  // ---- 滚动条：**每个真的会滚的元素都必须有滚动条样式** ----
  // 用户 2026-09："确认所有的滚动条都已经做了美化"。靠人眼看界面确认不了：有些区域要先展开、
  // 要连上设备、或只在特定主题下才看得出来。所以拿**源码对账**：一份是"所有 `overflow:auto/scroll`
  // 的选择器"，另一份是"所有 `::-webkit-scrollbar` 规则的选择器"，前者必须是后者的子集。
  //
  // ⚠️ "有样式"不等于"有美化"：`.sel-drop` / `.no-scrollbar` / xterm 那几处是**有意隐藏**
  // （`display:none` / `scrollbar-width:none`），同样必须有规则 —— 所以这条只查"覆没覆盖"，
  // 不查长什么样。真漏掉的后果很具体：深色主题下那一片就是一条 Windows 原生白杠
  // （`.ble-devList` / `.ble-detail-sec` / `.ble-modal-inp` / `#paneContainer` / `.send-hist` /
  //  `.term-comp` 这 6 处就是这么查出来的）。
  {
    const cssFiles = ['01-theme.css', '02-global.css', '03-quickcmd.css', '04-misc.css'];
    const cssAll = cssFiles
      .map((f) => fs.readFileSync(path.join(root, 'src', 'css', f), 'utf8'))
      .join('\n')
      .replace(/\/\*[\s\S]*?\*\//g, ''); // 先剥注释：注释里会引用选择器名，留着会误判

    // ① 会滚的选择器（一个规则块里的选择器列表要逐个拆开）
    const scrollSels = [];
    for (const m of cssAll.matchAll(/([^{}]+)\{([^{}]*)\}/g)) {
      if (!/overflow(-[xy])?\s*:\s*(auto|scroll|overlay)/.test(m[2])) continue;
      m[1].split(',').forEach((s) => {
        const sel = s.trim();
        if (sel && !sel.startsWith('@')) scrollSels.push(sel);
      });
    }
    // ② 有滚动条规则的选择器（`::-webkit-scrollbar*` 是伪元素，取它前面那段基名）
    const covered = new Set();
    for (const m of cssAll.matchAll(/([^{}]+)::-webkit-scrollbar[^{}]*\{/g)) {
      m[1].split(',').forEach((s) => {
        const base = s.trim().replace(/::?[a-z-]+.*$/i, '').trim();
        if (base) covered.add(base);
      });
    }
    const isCovered = (sel) => {
      const base = sel.replace(/::?[a-z-]+.*$/i, '').trim();
      for (const c of covered) {
        if (c === base || c.endsWith(' ' + base) || base.endsWith(' ' + c)) return true;
      }
      return false;
    };
    const missing = [...new Set(scrollSels.filter((s) => !isCovered(s)))];

    check(scrollSels.length >= 10,
      '确实扫到了可滚动区域（数量太少说明 CSS 抽取口径坏了，这条就成了自我安慰）',
      '扫到 ' + scrollSels.length + ' 个可滚动选择器');
    check(missing.length === 0,
      '★ 每个 `overflow:auto/scroll` 的元素都有滚动条样式（含"有意隐藏"那几处）—— 漏掉的就是一条原生白杠',
      missing.join(' | '));
  }

  // ---- 行为：状态点与按钮禁用 ----
  const mcpEls = {};
  // 假元素。除了 className/textContent/style，还要给 getAttribute/setAttribute/addEventListener：
  // 顶栏那几颗控件现在把说明存进 `data-mcp-tip`、用 addEventListener 绑悬停（原生 title 会一闪一闪），
  // 假 DOM 不认这两样就会直接崩。`fire()` 是给测试手动触发事件用的。
  const mcpEl = (id) => {
    if (!mcpEls[id]) {
      mcpEls[id] = {
        id: id, className: '', textContent: '', title: '', disabled: false, style: {},
        attrs: {}, handlers: {},
        getAttribute(n) {
          return Object.prototype.hasOwnProperty.call(this.attrs, n) ? this.attrs[n] : null;
        },
        setAttribute(n, v) { this.attrs[n] = String(v); },
        removeAttribute(n) { delete this.attrs[n]; },
        addEventListener(t, fn) { (this.handlers[t] = this.handlers[t] || []).push(fn); },
        fire(t) { (this.handlers[t] || []).forEach((fn) => fn({ target: this })); },
      };
    }
    return mcpEls[id];
  };
  const sbMcp = {
    console,
    document: { getElementById: (id) => mcpEl(id) },
    showToast() {},
    invoke() { return Promise.resolve({}); },
    setTimeout() {},
    navigator: {},
    window: {},
    _mcpStatus: null,
    _mcpBusy: false,
  };
  vm.createContext(sbMcp);
  vm.runInContext([
    'var _mcpBusy = false;',
    'var _mcpReadOnlyBusy = false;',
    // Streamable HTTP 那颗开关的在途标志（三个开关各一份，缺一个就在这里 ReferenceError）
    'var _mcpTransportBusy = false;',
    'var _mcpTransportCur = null;',
    extractFunction('_mcpDotClass'),
    extractFunction('renderMcpStatus'),
  ].join('\n'), sbMcp);

  check(sbMcp._mcpDotClass(null) === 'mcp-dot', '状态未知时点是灰的');
  check(sbMcp._mcpDotClass({ running: false }) === 'mcp-dot', '未启用是灰的');
  check(sbMcp._mcpDotClass({ running: false, lastError: 'x' }) === 'mcp-dot err', '启动失败是红的');
  check(sbMcp._mcpDotClass({ running: true, sessions: 0 }) === 'mcp-dot on', '监听中无会话是绿的');
  check(sbMcp._mcpDotClass({ running: true, sessions: 2 }) === 'mcp-dot live', '有会话是蓝的');
  // 三态（2026-11）：有推送流 / 刚活动过 = 真在线；只剩空闲表项 = 空心环
  check(sbMcp._mcpDotClass({ running: true, sessions: 1, sessionsDetail: [{ hasStream: true, idleSecs: 9999 }] }) === 'mcp-dot live',
    '挂着推送流的会话 = 真在线（蓝）');
  check(sbMcp._mcpDotClass({ running: true, sessions: 1, sessionsDetail: [{ hasStream: false, idleSecs: 12 }] }) === 'mcp-dot live',
    '刚活动过的 HTTP 会话仍算在线（它没有推送流，但随时可用）');
  check(sbMcp._mcpDotClass({ running: true, sessions: 1, sessionsDetail: [{ hasStream: false, idleSecs: 900 }] }) === 'mcp-dot idle',
    '只剩空闲表项 → 空心环（别再声称在线）');
  check(/\.mcp-dot\.idle \{[^}]*box-shadow/.test(fs.readFileSync(path.join(root, 'src', 'css', '02-global.css'), 'utf8')),
    '空心环有对应样式（否则 status 有值、画面上看不出来）');

  sbMcp.renderMcpStatus({
    running: false, enabled: true, host: '127.0.0.1', port: 7777, sessions: 0,
    version: '0.9.9', toolCount: 4, requests: 0, dropped: 0,
  });
  check(mcpEl('mcpToggleBtn').disabled === false, '未运行时切换按钮可点');
  check(mcpEl('mcpToggleBtn').textContent === '启用 MCP 服务器', '未运行时按钮说"启用"',
    mcpEl('mcpToggleBtn').textContent);
  check(mcpEl('mcpToggleHint').textContent === '', '未运行时按钮旁边没有多余的灰字');
  check(mcpEl('mcpOnBox').style.display === 'none', '未运行时隐藏 URL / 提示词区块');
  check(mcpEl('mcpStateText').textContent === '已关闭', '未运行时状态文案正确');
  check(mcpEl('mcpBtn').title.indexOf('MCP 服务器：已关闭') === 0
    && mcpEl('mcpBtn').title.indexOf('AI 客户端') > 0,
    '未运行时图标提示：状态 + 一句"这个是干什么的"', mcpEl('mcpBtn').title);
  check(mcpEl('mcpStateText').title.indexOf('工具 4 个') > 0,
    '删掉的那行数字挪进了状态文案的悬停提示', mcpEl('mcpStateText').title);

  sbMcp.renderMcpStatus({
    running: true, host: '127.0.0.1', port: 7777, sessions: 1,
    version: '0.9.9', toolCount: 4, requests: 3, dropped: 0,
  });
  check(mcpEl('mcpToggleBtn').disabled === false, '运行中切换按钮仍可点（它就是用来关的）');
  check(mcpEl('mcpToggleBtn').textContent === '关闭 MCP 服务器', '运行中按钮说"关闭"',
    mcpEl('mcpToggleBtn').textContent);
  check(mcpEl('mcpToggleHint').textContent === '',
    '运行中不再有"点按钮可停止"这类提示（用户 2026-09-16 要求删掉；在途时它才显示"处理中…"）',
    mcpEl('mcpToggleHint').textContent);
  check(String(mcpEl('mcpToggleBtn').getAttribute('data-mcp-tip')).indexOf('释放端口') > 0,
    '运行中按钮说明写的是"释放端口并清日志中心内存"');
  // 悬停说明要"说明主要作用"，不能只是换个名字
  check(/^关闭 MCP 服务器 —— /.test(String(mcpEl('mcpToggleBtn').getAttribute('data-mcp-tip')))
    && String(mcpEl('mcpToggleBtn').getAttribute('data-mcp-tip')).indexOf('日志中心') > 0,
    '运行中：说明关掉会发生什么（释放端口 + 清日志中心内存）',
    mcpEl('mcpToggleBtn').getAttribute('data-mcp-tip'));
  {
    const titles = (html.match(/title="[^"]{12,}"/g) || []).join('\n');
    [['Streamable HTTP（新版客户端用这个）', '访问令牌'],
     ['遗留 SSE（老客户端用这个）', '访问令牌'],
     ['安装提示词', '发给 AI 客户端']]
      .forEach(([label, must]) => {
        const re = new RegExp('title="([^"]*)"[^>]*>' + label + '<');
        const m = re.exec(html);
        check(!!m && m[1].indexOf(must) > 0,
          '「' + label + '」的悬停说明讲了它的作用（含"' + must + '"）', m ? m[1] : '(没有 title)');
      });
    check(/title="复制 Streamable HTTP 连接地址（含访问令牌）"/.test(titles),
      '复制 Streamable HTTP 地址的悬停说明');
    check(/title="复制 SSE 连接地址（含访问令牌）"/.test(titles), '复制 SSE 地址的悬停说明');
    check(/title="复制 SSE 客户端配置 JSON（type=sse）/.test(titles),
      '复制 SSE 客户端配置的悬停说明');
    check(/title="复制 Streamable HTTP 的客户端配置 JSON（type 一般写 http；Cline 等要写 streamableHttp）"/.test(titles),
      '复制 Streamable HTTP 配置的悬停说明里写清了 type 的两种写法（猜错会静默按老形态解析）');
    check(/title="复制这段提示词发给 AI，让它自己完成客户端配置"/.test(titles),
      '复制安装提示词的悬停说明');
    check(/onclick="closeMcpModal\(\)" title="只关闭这个窗口，不影响 MCP 服务器运行"/.test(html),
      '底部「关闭」说清它只关窗口、不关服务器（最容易被误解的一处）');
    check(/id="appInfoWrap"[^>]*title="加载中\.\.\."/.test(html)
      && /点击回到串口主界面/.test(html),
      '左上角图标悬停：版本号 + 点击会做什么');
  }
  check(!/en\.style\.opacity|dis\.style\.opacity/.test(html),
    '变暗只由 CSS 的 :disabled 负责（JS 再写一份内联 opacity 就是两处口径，迟早漂移）');
  check(/\.ble-modal-btn:disabled \{ cursor:default; opacity:\.45; \}/.test(html),
    '有统一的按钮禁用态样式（压暗 + 不再是手型光标）');
  check(/\.ble-modal-btn:disabled:hover \{ border-color:var\(--border\); filter:none; \}/.test(html),
    '禁用态悬停不再有"可点"的反馈（边框不变亮、primary 不提亮）');
  check(mcpEl('mcpOnBox').style.display === 'block', '运行中显示 URL / 提示词区块');
  check(mcpEl('mcpDot').className === 'mcp-dot live', '有 1 个会话时状态点为蓝');
  check(mcpEl('mcpBtn').title.indexOf('1 个会话') > 0, '图标提示带会话数');
  check(mcpEl('mcpDot').className === mcpEl('mcpModalDot').className, '图标与弹窗的状态点一致');

  // 处理中：按钮禁用 + 提示"处理中…"（挡住连点发两条相反的 IPC）
  sbMcp._mcpBusy = true;
  sbMcp.renderMcpStatus({ running: true, host: '127.0.0.1', port: 7777, sessions: 0, version: '0.9.9', toolCount: 4, requests: 0, dropped: 0 });
  check(mcpEl('mcpToggleBtn').disabled === true, '命令进行中按钮禁用');
  check(mcpEl('mcpToggleHint').textContent === '处理中…', '命令进行中提示"处理中…"');
  sbMcp._mcpBusy = false;

  // 启动失败要把原因显示出来（否则用户只看到一个红点不知道怎么修）
  sbMcp.renderMcpStatus({ running: false, lastError: '端口全被占用' });
  check(mcpEl('mcpError').style.display === 'block' && mcpEl('mcpError').textContent.indexOf('端口全被占用') > 0,
    '启动失败原因可见');

  // ---- 只读（沙箱）模式开关：开启之后**必须还点得动** ----
  // 真实故障（2026-09 用户报"只读模式开了之后无法关闭"）：mcpToggleReadOnly 为了挡连点
  // 先把按钮置灰，而 renderMcpStatus 只改文案、**从不把 disabled 放回来** → 状态回来以后
  // 那颗按钮仍是禁用态（CSS 只有 opacity:.45，肉眼看不出差别）→ 而它又是"关掉只读模式的
  // 唯一入口"（只读下 AI 连 mcp_config_set 都会被拒）→ 用户只能重启应用或手改 ai-config.json。
  // 断言集里当时只有"按钮存在""文案跟着状态"两条，恰好漏了"还点不点得动"。
  {
    const flush = () => new Promise((r) => setTimeout(r, 0));
    const roToasts = [];
    const sbRo = {
      console, Promise, setTimeout,
      document: { getElementById: (id) => mcpEl(id) },
      showToast(m) { roToasts.push(m); },
      _roFail: false,
      // 假后端：mcp_set_read_only 把状态翻成入参那样，并原样回一份完整状态
      invoke(name, args) {
        if (sbRo._roFail) return Promise.reject(new Error('后端炸了'));
        sbRo._mcpStatus = { running: true, host: '127.0.0.1', port: 7777, sessions: 0,
          version: '0.9.9', toolCount: 4, requests: 0, dropped: 0, readOnly: !!args.enabled };
        return Promise.resolve(sbRo._mcpStatus);
      },
    };
    sbRo._mcpStatus = { readOnly: false };
    sbRo.refreshMcpStatus = function() { sbRo.renderMcpStatus(sbRo._mcpStatus); };
    vm.createContext(sbRo);
    vm.runInContext([
      'var _mcpBusy = false;',
      'var _mcpReadOnlyBusy = false;',
      'var _mcpTransportBusy = false;',
      'var _mcpTransportCur = null;',
      extractFunction('_mcpDotClass'),
      extractFunction('renderMcpStatus'),
      extractFunction('mcpToggleReadOnly'),
    ].join('\n'), sbRo);

    check(mcpEl('mcpReadOnlyBtn').disabled === false, '初始只读开关可点（否则第一次就开不了）');
    sbRo.mcpToggleReadOnly();
    check(mcpEl('mcpReadOnlyBtn').disabled === true, '点下去立刻置灰（挡住连点发两条相反的 IPC）');
    check(mcpEl('mcpReadOnlyBtn').textContent === '只读模式',
      '**按钮文案固定「只读模式」**（状态不进按钮文字）', mcpEl('mcpReadOnlyBtn').textContent);
    check(mcpEl('mcpReadOnlyBtn').getAttribute('data-mcp-tip') === '处理中…', '在途状态放在悬停说明里',
      mcpEl('mcpReadOnlyBtn').getAttribute('data-mcp-tip'));
    await flush();
    check(sbRo._mcpStatus.readOnly === true, '第一次点：只读模式打开');
    check(mcpEl('mcpReadOnlyBtn').textContent === '只读模式'
      && /^只读模式：开 —— AI 只能看/.test(mcpEl('mcpReadOnlyBtn').getAttribute('data-mcp-tip')),
      '开完：文案不变，悬停显示"只读模式：开 —— AI 只能看…"',
      mcpEl('mcpReadOnlyBtn').getAttribute('data-mcp-tip'));
    check(mcpEl('mcpReadOnlyBtn').disabled === false,
      '**开完必须解禁** —— 不禁用回来，用户就再也关不掉只读模式（本次回归的那一条）');

    // 第二次点：关掉（就是用户报的那一步）
    sbRo.mcpToggleReadOnly();
    await flush();
    check(sbRo._mcpStatus.readOnly === false, '**再点一下真的能关掉**（"开了之后无法关闭"回归）');
    check(mcpEl('mcpReadOnlyBtn').textContent === '只读模式'
      && /^只读模式：关 —— /.test(mcpEl('mcpReadOnlyBtn').getAttribute('data-mcp-tip')),
      '关完：文案不变，悬停显示"只读模式：关 —— …"',
      mcpEl('mcpReadOnlyBtn').getAttribute('data-mcp-tip'));
    check(mcpEl('mcpReadOnlyBtn').disabled === false, '关完照样还能再点（来回切不卡死）');
    check(roToasts.length === 2 && /已关闭只读模式/.test(roToasts[1]), '关掉时给出反馈', roToasts.join(' / '));

    // 在途期间后端推来的状态（'mcp-status-changed' 监听器会 render）不能把按钮提前解禁
    sbRo._mcpReadOnlyBusy = true;
    sbRo.renderMcpStatus({ readOnly: true });
    check(mcpEl('mcpReadOnlyBtn').disabled === true, '在途期间推来的状态不会提前解禁（防连点）');
    check(mcpEl('mcpReadOnlyBtn').textContent === '只读模式'
      && mcpEl('mcpReadOnlyBtn').getAttribute('data-mcp-tip') === '处理中…',
      '在途期间文案也不变，悬停仍是"处理中…"');
    sbRo._mcpReadOnlyBusy = false;

    // 失败路径：命令被拒/后端抖动也要解禁，否则一次失败就把这颗按钮永久锁死
    sbRo._roFail = true;
    sbRo.mcpToggleReadOnly();
    await flush();
    check(mcpEl('mcpReadOnlyBtn').disabled === false, '**命令失败也要解禁**（一次抖动不能锁死这颗按钮）');
    check(roToasts.length === 3 && /只读模式切换失败/.test(roToasts[2]), '失败时把原因说出来',
      roToasts.join(' / '));
  }

  // ---- 传输档位：三档单选，与只读模式同一套纪律（独立 busy、成败都要解禁、区块跟着档位隐显）----
  {
    const flush = () => new Promise((r) => setTimeout(r, 0));
    const sbToasts = [];
    const sbSt = {
      console, Promise, setTimeout,
      document: { getElementById: (id) => mcpEl(id) },
      showToast(m) { sbToasts.push(m); },
      _fail: false,
      invoke(name, args) {
        if (sbSt._fail) return Promise.reject(new Error('后端炸了'));
        const t = args.transport;
        sbSt._mcpStatus = { running: true, host: '127.0.0.1', port: 7777, sessions: 0,
          version: '0.9.9', toolCount: 4, requests: 0, dropped: 0,
          transport: t,
          streamableHttp: t !== 'sse',
          url: t === 'http' ? null : 'http://127.0.0.1:7777/sse?token=x',
          streamableUrl: t === 'sse' ? null : 'http://127.0.0.1:7777/mcp?token=x' };
        return Promise.resolve(sbSt._mcpStatus);
      },
    };
    sbSt._mcpStatus = { transport: 'http' };
    sbSt.refreshMcpStatus = function() { sbSt.renderMcpStatus(sbSt._mcpStatus); };
    vm.createContext(sbSt);
    vm.runInContext([
      'var _mcpBusy = false;',
      'var _mcpReadOnlyBusy = false;',
      'var _mcpTransportBusy = false;',
      'var _mcpTransportCur = null;',
      extractFunction('_mcpDotClass'),
      extractFunction('renderMcpStatus'),
      extractFunction('mcpTransportPicked'),
    ].join('\n'), sbSt);

    sbSt.renderMcpStatus(sbSt._mcpStatus);
    check(mcpEl('mcpTransportSel').value === 'http',
      '默认选中 HTTP（与后端默认值一致）', mcpEl('mcpTransportSel').value);
    check(mcpEl('mcpTransportSel').disabled === false, '非在途时下拉框可操作');
    check(mcpEl('mcpStreamableField').style.display === 'block'
      && mcpEl('mcpSseField').style.display === 'none',
      '单档：默认 HTTP，只展示那一条连接方式（另一条必然 404，不该摆出来）');

    // 选 SSE：另一条要藏起来
    sbSt.mcpTransportPicked('sse');
    check(mcpEl('mcpTransportSel').disabled === true, '在途时禁用（挡连点）');
    check(mcpEl('mcpTransportSel').value === 'sse', '**在途就先把选中态画过去**（反馈要快）');
    await flush();
    check(sbSt._mcpStatus.transport === 'sse', '切到 SSE');
    check(mcpEl('mcpTransportSel').disabled === false,
      '**切完必须解禁**（漏掉这一句，下拉框就再也动不了了）');
    check(mcpEl('mcpTransportSel').value === 'sse', '选中态跟着回执走');
    check(mcpEl('mcpStreamableField').style.display === 'none'
      && mcpEl('mcpSseField').style.display === 'block',
      'SSE 时只展示 SSE 那一块（展示一个只会 404 的地址等于让人白配一遍）');

    // 再选 HTTP
    sbSt.mcpTransportPicked('http');
    await flush();
    check(mcpEl('mcpTransportSel').value === 'http', '切到 HTTP');
    check(mcpEl('mcpStreamableField').style.display === 'block'
      && mcpEl('mcpSseField').style.display === 'none', 'HTTP 时反过来');

    // 选当前项 = 不发 IPC（别白写一次盘）
    const toastsBefore = sbToasts.length;
    sbSt.mcpTransportPicked('http');
    await flush();
    check(sbToasts.length === toastsBefore, '选已选中的项什么都不做');

    // 失败路径
    sbSt._fail = true;
    sbSt.mcpTransportPicked('sse');
    await flush();
    check(mcpEl('mcpTransportSel').disabled === false, '**命令失败也要解禁**（一次抖动不能锁死它）');
    check(mcpEl('mcpTransportSel').value === 'http',
      '失败时下拉框**拨回真实值**（不留在"选了但没成"的样子）', mcpEl('mcpTransportSel').value);
    check(sbToasts.some((m) => /传输切换失败/.test(m)), '失败时把原因说出来', sbToasts.join(' / '));
  }

  // 三个开关的 busy 标志必须各一份：共用一个会让"A 在途时把 B 也置灰"
  {
    const busyVars = (html.match(/var _mcp\w*Busy = false;/g) || []);
    check(busyVars.length === 3, '三个 MCP 开关各有独立的在途标志', busyVars.join(' '));
    check(/mcp::mcp_set_transport,/.test(fs.readFileSync(path.join(root, 'src-tauri', 'src', 'main.rs'), 'utf8')),
      'mcp_set_transport 命令已注册到 invoke_handler（漏了就是"切换失败: command not found"）');
    check(/pub fn mcp_set_transport\(/.test(mcpSrc), '命令实现存在');
    check(/"transport" =>/.test(mcpSrc) && /server\.transport 必须是字符串/.test(mcpSrc),
      'AI 侧也能通过 mcp_config_set 改 server.transport（与界面同一份配置）');
    check(/\bserver\.streamableHttp\b[\s\S]{0,240}?set_transport_mode/.test(mcpSrc),
      '老的 server.streamableHttp 布尔写法仍然被接受（改名不能把老调用方变成静默失效）');
    check(/fn old_config_migrates_transport_mode/.test(mcpSrc)
      && /fn transport_mode_roundtrips_and_clears_the_legacy_field/.test(mcpSrc),
      '老配置迁移有回归测试守着（意愿丢了 = 升级后某类客户端莫名连不上）');
  }

  // ---- 布局：传输下拉框在「开关按钮」右侧；旧的三档按钮组与两处灰字都删掉 ----
  {
    // 三样东西必须挤在**同一行**：开关按钮 → 传输下拉框 → 只读模式按钮（用户 2026-09-16 指定的布局）
    const row = /<div class="mcp-row" style="flex-wrap:wrap;">[\s\S]{0,400}?id="mcpToggleBtn"[\s\S]{0,400}?id="mcpTransportSel"[\s\S]{0,1400}?id="mcpReadOnlyBtn"[\s\S]{0,900}?<\/div>/
      .exec(html);
    check(!!row, '「开关按钮 + 传输下拉框 + 只读模式」在同一行（且顺序如此）');
    check(!/<\/div>\s*<div class="mcp-row">\s*<button[^>]*id="mcpReadOnlyBtn"/.test(html),
      '只读模式不再单独占一行（原来那一行已删）');
    const selMatch = /<select[^>]*id="mcpTransportSel"[\s\S]*?<\/select>/.exec(html);
    check(!!selMatch, '用的是原生 <select>（不是一排按钮）');
    const sel = selMatch ? selMatch[0] : '';
    check(/<option value="http" selected>HTTP<\/option>/.test(sel)
      && /<option value="sse">SSE<\/option>/.test(sel)
      && !/value="both"/.test(sel),
      '只有两个选项 HTTP / SSE（单档；All 已删）', sel);
    check(/id="mcpTransportSel"[^>]*data-mcp-tip="[^"]*单档：只能二选一/.test(html),
      '下拉框的悬停说明讲清了两个选项各自的后果，并写明单档（灰字没了，这条信息不能也丢）');
    // 宽度：用固定像素，别让原生 select 按内容自适应（切选项时会抖）或被 min-width 撑宽
    check(/id="mcpTransportSel"[^>]*style="[^"]*width:\d+px/.test(html)
      && !/id="mcpTransportSel"[^>]*style="[^"]*min-width:9/.test(html)
      && !/id="mcpTransportSel"[^>]*style="[^"]*width:auto/.test(html),
      '下拉框是固定窄宽度（不被 min-width:96px 撑开、也不随选项抖动）');
    check(/<button class="ble-modal-btn" id="mcpReadOnlyBtn"[^>]*>只读模式<\/button>/.test(html)
      && !/textContent = [^;]*只读模式：/.test(html),
      '只读模式按钮的文案就是「只读模式」（状态不再写进按钮文字，只进 title）');
    check(!/mcpTransportBothBtn/.test(html) && !/mcpTransportHttpBtn/.test(html)
      && !/mcpTransportSseBtn/.test(html),
      '原来那排「传输」三档按钮连渲染代码一起删掉了');
    check(!/mcpSetTransport/.test(html), '旧函数名 mcpSetTransport 不再被引用（换成了 mcpTransportPicked）');
    check(!/id="mcpReadOnlyHint"/.test(html) && !/getElementById\('mcpReadOnlyHint'\)/.test(html),
      '「写操作全被拒（-32007）」那行灰字仍然不存在（连渲染它的死代码一起清掉）');
    check(!/id="mcpTransportHint"/.test(html) && !/getElementById\('mcpTransportHint'\)/.test(html),
      '传输的说明灰字仍然不存在（"两条都在跑…"不占界面行数）');
    check(/ro\.setAttribute\('data-mcp-tip', _mcpReadOnlyBusy \? '处理中…'/.test(html)
      && /错误码 -32007/.test(html),
      '只读模式的解释仍在悬停说明里（灰字删了，但含义查得到；说明走 data-mcp-tip，**不写 title**）');

    // ---- 顶栏说明：不再用原生 title，改成"常驻说明区 + 停顿一下才显示 + 能换行" ----
    // 用户两张截图：原生 title ①鼠标一扫就弹、划过一排按钮一闪一闪；②一行铺开横跨整个窗口。
    ['mcpToggleBtn', 'mcpTransportSel', 'mcpReadOnlyBtn', 'mcpResetTokenBtn'].forEach((id) => {
      const withTitle = new RegExp('id="' + id + '"[^>]*\\stitle=');
      check(!withTitle.test(html), '「' + id + '」不再用原生 title（说明走 data-mcp-tip）');
    });
    check(!/ro\.title =/.test(html) && !/tg\.title =/.test(html),
      'JS 里也不再把说明写回 title（否则原生 tooltip 又会冒出来一闪一闪）');
    // 控件注册表的 label 取的是 `title || aria-label`（mcpMakeEntry）—— title 删了必须补 aria-label，
    // 否则 AI 在 ui_list 里看到的控件名会退化成元素 id
    check(/aria-label="传输形态"/.test(html) && /aria-label="只读模式"/.test(html)
      && /aria-label="重置令牌"/.test(html) && /aria-label="启用\/关闭 MCP 服务器"/.test(html),
      '四个控件都有简短的 aria-label（注册表的 label 不会退化成 id）');
    check(/id="mcpTipRow"/.test(html) && /white-space:pre-line/.test(html)
      && /\.mcp-tip \{ min-height:\d+px/.test(html),
      '弹窗里有常驻说明区：min-height 占位（不跳动）+ pre-line（长说明能换行）');
  }

  // ---- 行为：说明区的延迟与清空（假 DOM 真跑 mcpTipBind + 假定时器手动推进）----
  {
    const timers = [];
    const sbTip = {
      console,
      document: { getElementById: (id) => mcpEl(id) },
      setTimeout(fn, ms) { timers.push({ fn, ms }); return timers.length; },
      clearTimeout() { timers.length = 0; },
    };
    mcpEl('mcpToggleBtn').setAttribute('data-mcp-tip', '开启 MCP 服务器 —— 只监听本机 127.0.0.1。');
    mcpEl('mcpTransportSel').setAttribute('data-mcp-tip', '传输形态：\n· HTTP …\n· SSE …');
    vm.createContext(sbTip);
    vm.runInContext([
      'var _mcpTipTimer = null;',
      'var _mcpTipBound = false;',
      extractFunction('mcpTipBind'),
    ].join('\n'), sbTip);

    sbTip.mcpTipBind();
    check(mcpEl('mcpToggleBtn').handlers.mouseenter && mcpEl('mcpToggleBtn').handlers.mouseenter.length === 1,
      '顶栏控件绑上了悬停事件', JSON.stringify(Object.keys(mcpEl('mcpToggleBtn').handlers || {})));
    sbTip.mcpTipBind();
    check(mcpEl('mcpToggleBtn').handlers.mouseenter.length === 1,
      '重复调用只绑一次（弹窗是常驻 DOM，绑两次会挂一堆计时器）');

    // 鼠标"路过"：到点之前什么都不显示 —— 这就是"不闪"的关键
    mcpEl('mcpToggleBtn').fire('mouseenter');
    check(mcpEl('mcpTipRow').textContent === '', '**还没到延迟时间，说明区是空的**（鼠标扫过不会闪）');
    check(timers.length === 1 && timers[0].ms >= 300,
      '延迟 ≥300ms 才显示', timers.length ? String(timers[0].ms) : '(没排定时器)');

    // 停住了：到点显示
    timers[0].fn();
    check(mcpEl('mcpTipRow').textContent.indexOf('开启 MCP 服务器') >= 0, '到点后显示说明',
      mcpEl('mcpTipRow').textContent);
    check(/show/.test(mcpEl('mcpTipRow').className), '显示时挂上 show（有底色/边框）',
      mcpEl('mcpTipRow').className);

    // 移开就清空
    mcpEl('mcpToggleBtn').fire('mouseleave');
    check(mcpEl('mcpTipRow').textContent === '' && !/show/.test(mcpEl('mcpTipRow').className),
      '移开就清空、去掉 show', mcpEl('mcpTipRow').className);

    // 长说明必须带换行符（靠 CSS 的 pre-line 显示成多行，而不是一行铺开）
    const longTip = String(mcpEl('mcpTransportSel').getAttribute('data-mcp-tip') || '');
    check(longTip.indexOf('\n') > 0, '下拉框的长说明里带换行（否则又一行铺到窗口边上）');

    // 键盘 Tab 过去也要能看到（无障碍），且不延迟 —— 那是明确的意图
    mcpEl('mcpTransportSel').fire('focus');
    check(mcpEl('mcpTipRow').textContent === longTip, 'focus 直接显示（不等延迟）',
      mcpEl('mcpTipRow').textContent.slice(0, 40));
    mcpEl('mcpTransportSel').fire('blur');
    check(mcpEl('mcpTipRow').textContent === '', 'blur 后清空');
  }

  // ---- WSL 分栏：**同一套** serial_* 靠 pane 区分；两种分栏的"数据源"不同，不是两套工具 ----
  check(/fn pane_is_wsl\(/.test(mcpSrc) && /if !pane_is_wsl\(args\)/.test(mcpSrc),
    'serial_open 的前置检查按 pane 分流：WSL 分栏不再被 Windows 端口数卡住（usbipd bind 之后那正是常态）');
  check(/fn pane_is_wsl_matches_only_wsl_panes/.test(mcpSrc),
    'pane_is_wsl 的判据有单测（判错哪个方向都有代价）');
  check(/if \(m\.isWsl\) refreshWslMonPorts\(mid\);/.test(html)
    && /else MCP_SERIAL_FUNCS\.refreshPorts\(mid\);/.test(html),
    'refreshPorts 按 isWsl 分流（这个坑在"设备变更"那条路径上已经踩过一次）');
  // 不为 WSL 单开第二套工具：工具名里不该出现 wsl_serial_* 之类
  check(!/wsl_serial_(open|close|send|list|select)/.test(mcpSrc),
    '没有为 WSL 单开一套串口工具（功能一样，只靠 pane 区分分栏）');

  // ---- 行为：写动作切页（顺带建出懒创建的分栏）、只读不切、refreshPorts 走对数据源 ----
  {
    const calls = [];
    const revealed = [];
    const sbSer = {
      console,
      // **冷启动**：monitors 里只有 main —— WSL 分栏要等面板第一次打开
      // （`openWslMapping()` → `initWslMonitor('wsl')`）才存在。真机上"配置里有 wsl、运行时没有"
      // 就是这个状态，也是 `serial_get_state{pane:"wsl"}` 一度回"没有这个分栏"的原因。
      monitors: { main: { isConnected: false } },
      MCP_SERIAL_FUNCS: { refreshPorts: (mid) => calls.push('windows:' + mid) },
      refreshWslMonPorts: (mid) => calls.push('wsl:' + mid),
      document: { getElementById: () => null },
      // 真的 mcpRevealPaneFor 走"点那颗入口按钮 → openWslMapping()"，而 openWslMapping 第一次
      // 会 `initWslMonitor('wsl')` 把分栏建出来 —— **这正是"写操作冷启动也能成功"的机制**，
      // 所以假环境必须照样把分栏建出来，否则测的就不是这个机制。
      mcpRevealPaneFor: (panel) => {
        revealed.push(panel);
        if (panel === 'wsl' && !sbSer.monitors.wsl) sbSer.monitors.wsl = { isWsl: true, isConnected: false };
        return true;
      },
    };
    vm.createContext(sbSer);
    vm.runInContext([
      extractVarObject('MCP_SERIAL_WRITE_ACTIONS'),
      extractFunction('mcpSerialPanes'),
      extractFunction('mcpSerialResolvePane'),
      extractFunction('mcpPanelOfMid'),
      extractFunction('mcpSerialRevealForPane'),
      extractFunction('mcpSerialMissingPaneHint'),
      extractFunction('mcpSerialOp'),
    ].join('\n'), sbSer);

    // ① 写操作：先切页（用户看得见 AI 在动哪一栏），并顺带把懒创建的分栏建出来
    const coldWrite = sbSer.mcpSerialOp({ action: 'refreshPorts', pane: 'wsl' });
    check(coldWrite.ok === true && revealed.join(',') === 'wsl',
      '写操作先把该分栏的面板切到前台（否则"AI 在操控 WSL 分栏、界面却停在别处"= 看不见 AI 在干什么）',
      JSON.stringify({ ok: coldWrite.ok, revealed, panes: Object.keys(sbSer.monitors) }));
    check(calls.join(',') === 'wsl:wsl',
      '切页顺带建出了懒创建的 WSL 分栏 —— 所以冷启动（面板从没打开过）时写操作也能直接成功，'
      + '不用 AI 先手动开面板', calls.join(','));
    sbSer.mcpSerialOp({ action: 'refreshPorts', pane: 'main' });
    check(calls.join(',') === 'wsl:wsl,windows:main',
      'Windows 分栏刷新端口仍走 list_ports', calls.join(','));
    const panes = sbSer.mcpSerialOp({ action: 'panes' });
    check(panes.ok && panes.value.panes.indexOf('wsl') >= 0 && panes.value.panes.indexOf('main') >= 0,
      'WSL 分栏出现在 pane 列表里（同一个工具就能寻到它）', JSON.stringify(panes));

    // ② 只读工具**绝不**切页：客户端一 poll 就把用户从别的页面拽走，比"看不见"更烦人
    //    （与 mcpBleOp 顶部那条纪律一致）
    revealed.length = 0;
    sbSer.mcpSerialOp({ action: 'panes' });
    sbSer.mcpSerialOp({ action: 'state', pane: 'wsl-x9' });
    check(revealed.length === 0, '只读动作一个页面都不切（panes / state 都不切）', String(revealed.length));

    // ③ 分栏"还没建出来"时要给可操作的出路，而不是只说"没有这个分栏"
    const coldRead = sbSer.mcpSerialOp({ action: 'state', pane: 'wsl-x9' });
    check(!coldRead.ok && coldRead.notFound === true && /global\.ui\.wslToggleBtn/.test(coldRead.error)
      && /写操作会自动打开它/.test(coldRead.error),
      '只读碰到"懒创建的分栏还不存在"时，报错给出下一步（并说明写操作不需要手动开面板）',
      coldRead.error);
    const typo = sbSer.mcpSerialOp({ action: 'state', pane: 'com9' });
    check(!/懒创建/.test(typo.error) && /没有这个分栏: com9/.test(typo.error),
      '名字真的写错时不套那段"懒创建"提示（提示只在该出现时出现，否则等于噪音）', typo.error);
    const extraPane = sbSer.mcpSerialOp({ action: 'state', pane: 'extra-3' });
    check(/addMonitorBtn/.test(extraPane.error),
      '额外监视器还没创建时指向那颗"加监视器"按钮', extraPane.error);

    // ④ 跨端：protocol.rs 发给 serial 面板的**每个** action 都要被分成写/读两类 ——
    //    否则以后加一个写动作会**静默地不切页**（两边各自的测试都绿，只有用户觉得"看不见 AI 在干啥"）。
    const sentActions = new Set();
    for (const m of mcpSrc.matchAll(/serial_call\(core, "(\w+)"/g)) sentActions.add(m[1]);
    for (const m of mcpSrc.matchAll(/"action": "(quickRun|quickList|setSendAs)"/g)) sentActions.add(m[1]);
    sentActions.add('refreshPorts');   // 分派里真有这个分支（界面那颗"刷新端口"按钮走自己的 onclick）
    const writeTable = extractVarObject('MCP_SERIAL_WRITE_ACTIONS');
    const readActions = ['state', 'history', 'quickList', 'panes', 'wfList'];
    const unclassified = [...sentActions].filter(
      (a) => !new RegExp('\\b' + a + ': true').test(writeTable) && readActions.indexOf(a) < 0);
    check(sentActions.size >= 12 && unclassified.length === 0,
      'protocol.rs 发出的每个 serial action 都归了类（写=切页 / 读=不切），没有漏网的',
      '未分类: [' + unclassified.join(',') + ']  共 ' + sentActions.size + ' 个 action');
  }

  console.log('\n【MCP 控件注册表与界面桥（S4 / S5）】');

  // 选择器必须覆盖所有"可交互载体"，否则会漏掉控件
  check(/button, input, select, textarea, \[onclick\], \[role="tab"\]/.test(html),
    'MCP_SELECTOR 覆盖 button/input/select/textarea/[onclick]/[role=tab]');

  // ---- 危险动作的"另一个入口"必须被注册表挡掉 ----
  // 危险门（confirm）是按**工具名**判的，而 `ui_click` / `ui_set` 不是危险工具 ——
  // 界面上那颗能达成同一件事的按钮如果不挡，AI 点一下就等于绕过确认门。
  const dangerTools = [...(/pub const DANGER_TOOLS: &\[\(&str, &str\)\] = &\[([\s\S]*?)\n\];/.exec(mcpProd) || ['', ''])[1]
    .matchAll(/"([a-z_]+)"/g)].map((m) => m[1]).sort();
  const dangerUiSrc = (/var MCP_DANGER_CONTROLS = \{([\s\S]*?)\n\};/.exec(html) || ['', ''])[1];
  const dangerNoUiSrc = (/var MCP_DANGER_NO_UI = \{([\s\S]*?)\n\};/.exec(html) || ['', ''])[1];
  const dangerUi = {};
  [...dangerUiSrc.matchAll(/^\s*([a-z_]+):\s*'([^']+)'/gm)].forEach((m) => { dangerUi[m[1]] = m[2]; });
  const dangerNoUi = {};
  [...dangerNoUiSrc.matchAll(/^\s*([a-z_]+):/gm)].forEach((m) => { dangerNoUi[m[1]] = true; });
  const dangerNamed = Object.keys(dangerUi).concat(Object.keys(dangerNoUi)).sort();
  // 第三张表：**界面上有危险按钮、但后端还没有对应工具**（阶段差）。
  // 典型例子：OTA 的「开始升级」—— 阶段 1 起真的会写设备，而 MCP 的 ota_start 属阶段 3。
  // 它必须带 data-mcp-skip（AI 点不到），又**不能**登记进 MCP_DANGER_CONTROLS
  // （那张表的 key 必须与 Rust DANGER_TOOLS 一一对应，虚报一条就 fail）。
  const skipNoToolSrc = (/var MCP_SKIP_NO_TOOL = \{([\s\S]*?)\n\};/.exec(html) || ['', ''])[1];
  const skipNoTool = {};
  [...skipNoToolSrc.matchAll(/^\s*([a-z_]+):\s*'/gm)].forEach((m) => { skipNoTool[m[1]] = true; });
  const skipNoToolNamed = Object.keys(skipNoTool).sort();
  check(skipNoToolNamed.every((k) => dangerNamed.indexOf(k) < 0),
    '★ 三张表互斥：「有入口、工具还没做」的那些不能又出现在另外两张表里（同一件事两处打架）',
    skipNoToolNamed.join(','));
  check(skipNoToolNamed.length > 0 && /ota_start:/.test(skipNoToolSrc) && /阶段 3/.test(skipNoToolSrc),
    '★ OTA 的「开始升级」在"工具还没做"那张表里，且写明了理由（阶段 3 才有 ota_start）');
  check(dangerTools.length >= 3, '扫到了 Rust 的危险动作表（不是空扫）', dangerTools.join(','));
  check(JSON.stringify(dangerTools) === JSON.stringify(dangerNamed),
    '危险动作表里每个工具都交代了"界面上有没有另一个入口"（有 → skip；没有 → 写清为什么）'
    + '—— 以后新增危险工具时漏了这条就会 fail',
    'Rust=' + dangerTools.join(',') + ' / 前端=' + dangerNamed.join(','));
  check(/nodes\[i\]\.closest && nodes\[i\]\.closest\('\[data-mcp-skip\]'\)/.test(html),
    'mcpBuildRegistry 真的跳过带 data-mcp-skip 的控件（closest 带存在性判断，假 DOM 里不炸）');
  const skipCount = (html.match(/data-mcp-skip=/g) || []).length;
  check(skipCount === Object.keys(dangerUi).length + skipNoToolNamed.length,
    'data-mcp-skip 的出现次数 == 登记的危险控件数 +「工具还没做」那张表（加一个忘一个会被这条逮住）',
    '源码 ' + skipCount + ' 处 / 表里 ' + (Object.keys(dangerUi).length + skipNoToolNamed.length) + ' 个');
  check(Object.keys(dangerUi).every((k) => html.indexOf(dangerUi[k]) >= 0),
    '表里记的控件标识在源码里真的存在（名字写错 = 根本没保护）',
    Object.keys(dangerUi).filter((k) => html.indexOf(dangerUi[k]) < 0).join(',') || '(都在)');

  function extractVarObject(name) {
    const marker = 'var ' + name + ' = {';
    const i = html.indexOf(marker);
    if (i < 0) throw new Error('not found: ' + name);
    const j = html.indexOf('\n};', i);
    return html.slice(i, j + 3);
  }

  // ---- 假 DOM：够跑注册表与读写 ----
  const mcpFakeEl = (tag, attrs) => {
    attrs = attrs || {};
    const el = {
      tagName: String(tag).toUpperCase(),
      id: attrs.id || '',
      className: attrs.class || '',
      parentNode: null,
      children: [],
      attrs: Object.assign({}, attrs),
      style: {},
      disabled: !!attrs.disabled,
      checked: !!attrs.checked,
      value: attrs.value === undefined ? '' : attrs.value,
      _opts: [],
      _clicks: 0,
      onclick: null,
      getAttribute(k) { return this.attrs[k] === undefined ? null : this.attrs[k]; },
      setAttribute(k, v) { this.attrs[k] = v; },
      classList: (() => {
        const s = new Set(String(attrs.class || '').split(/\s+/).filter(Boolean));
        return {
          contains: (c) => s.has(c),
          add: (c) => s.add(c),
          remove: (c) => s.delete(c),
          toggle: (c) => { if (s.has(c)) s.delete(c); else s.add(c); },
          _s: s,
        };
      })(),
      querySelectorAll(sel) { return sel === '.sel-opt' ? this._opts : []; },
      appendChild(c) { c.parentNode = this; this.children.push(c); return c; },
      dispatchEvent() { return true; },
      // 模拟真实 DOM：checkbox/radio 被点击时自己翻转（否则测不出"值没变就不重复点"）
      click() {
        this._clicks++;
        if (this.tagName === 'INPUT' && (this.attrs.type === 'checkbox' || this.attrs.type === 'radio')) {
          this.checked = !this.checked;
        }
        if (this.onclick) this.onclick();
      },
    };
    return el;
  };

  const pane = mcpFakeEl('div', { id: 'paneContainer' });
  // 自定义下拉：#main-portSelect，内部两个选项；点选项时模拟真实行为（更新 data-val）
  const portSel = mcpFakeEl('div', { id: 'main-portSelect', class: 'sel', 'data-val': 'COM1' });
  const optCOM3 = mcpFakeEl('div', { class: 'sel-opt', 'data-val': 'COM3' });
  optCOM3.onclick = () => { portSel.setAttribute('data-val', 'COM3'); };
  portSel._opts = [optCOM3];
  const btnStart = mcpFakeEl('button', { id: 'main-btnStart', title: '开始/停止' });
  const baud = mcpFakeEl('input', { id: 'main-baudRate', type: 'number', value: '115200' });
  const chk = mcpFakeEl('input', { id: 'main-chkDTR', type: 'checkbox', checked: false });
  const iBtn = mcpFakeEl('button', { id: 'main-btnTs', class: 'ibtn' });
  // 模拟真实的 toggleIbtn(this)：点击就是翻转 on 类
  iBtn.onclick = () => { iBtn.classList.toggle('on'); };
  const globalBar = mcpFakeEl('div', { id: 'globalBar' });
  const themeSwitch = mcpFakeEl('span', { id: 'themeSwitch', onclick: 'toggleTheme()' });
  const noIdBtn = mcpFakeEl('button', { onclick: 'clearLog("main")' });
  const nativeSel = mcpFakeEl('select', { id: 'extra-1-viewMode' });
  // WSL 端口映射设备区：设备行是**动态 innerHTML** 出来的，行里的「映射」复选框靠
  // `wslMap-<busid>` 这样的稳定 id 才在注册表里"有名有姓"（此前只有 input_<全局序号>）。
  const wslPane = mcpFakeEl('div', { id: 'wsl-pane' });
  const wslMap = mcpFakeEl('input', {
    id: 'wslMap-2-1', type: 'checkbox', 'data-wsl-busid': '2-1',
    'aria-label': '映射到 WSL：COM7（USB-SERIAL CH340）',
  });
  wslPane.appendChild(wslMap);
  const wslDeviceList = mcpFakeEl('div', { id: 'main-wslDeviceList' });
  // WSL 分栏的端口下拉：`portOptions` 读的就是"下拉里那一份"（与下拉本身同一个真源）
  const wslPortDrop = mcpFakeEl('div', { id: 'wsl-portDrop' });
  const wslOptA = mcpFakeEl('div', { class: 'sel-opt', 'data-val': '/dev/ttyUSB0' });
  wslOptA.textContent = '/dev/ttyUSB0(CH340)';
  const wslOptB = mcpFakeEl('div', { class: 'sel-opt port-in-use', 'data-val': '/dev/ttyACM0' });
  wslOptB.textContent = '/dev/ttyACM0 [占用中]';
  wslPortDrop._opts = [wslOptA, wslOptB];
  [portSel, btnStart, baud, chk, iBtn].forEach((e) => pane.appendChild(e));
  [themeSwitch, noIdBtn].forEach((e) => globalBar.appendChild(e));
  // 额外监视器的控件在真机上当然也在树里 —— 不挂上去的话，"元素还在不在 DOM 里"那条探测
  // 会因为一个假元素永远判 stale，测试就变成了"每次都重建"（等于没测）。
  pane.appendChild(nativeSel);
  const mcpNodes = [portSel, btnStart, baud, chk, iBtn, themeSwitch, noIdBtn, nativeSel, wslMap];

  const sbReg = {
    console,
    document: {
      querySelectorAll: () => mcpNodes,
      getElementById: (id) => ({ 'main-wslDeviceList': wslDeviceList, 'wsl-portDrop': wslPortDrop }[id] || null),
      // 真 DOM 有这个（注册表的"元素还在不在"探测要用）；上溯到三个假根之一即算在树里
      contains: (el) => {
        let n = el;
        while (n) {
          if (n === pane || n === globalBar || n === wslPane) return true;
          n = n.parentNode;
        }
        return false;
      },
    },
    scheduleConfigSave() {},
    invoke() { return Promise.resolve({}); },
    showToast() {},
    // `mcpEnsureRegistry` 重建后会 `mcpReportRegistry()`（去抖 300ms）—— 假环境里给个空实现，
    // 否则"注册表重建"这条新路径一跑到就 ReferenceError（真机上它是 Tauri 的定时器）。
    setTimeout() { return 0; },
  };
  vm.createContext(sbReg);
  vm.runInContext([
    "var MCP_REGISTRY = {}; var MCP_REGISTRY_LIST = []; var _mcpRegistrySig = -1; var _mcpUiOrigin = 0;",
    "var _mcpReportTimer = null; var _mcpRegistryReported = '';",
    "var _wslDevices = []; var _wslBusy = {}; var _wslRunning = false; var _wslTargetDist = '';",
    extractVarObject('MCP_GROUP_BY_FIELD'),
    /var MCP_SELECTOR = '[^']+';/.exec(html)[0],
    ...['mcpSlug', 'mcpPanelOfMid', 'mcpPanelOfNode', 'mcpGroupOfField', 'mcpJoinPath',
        'mcpKindOf', 'mcpReadEl', '_mcpDispatch', '_mcpFindOption', 'mcpWriteEl',
        'mcpElEnabled', 'mcpDisabledReason', 'mcpEntryFor', 'mcpBuildRegistry',
        'mcpEnsureRegistry', 'mcpReportRegistry', 'mcpInputSchemaFor', 'mcpEntryPublic', 'mcpHandleUiCmd',
        'mcpRevealPaneFor', 'mcpNotifyState',
        // WSL 设备表那一组（ui_get_state{section:"wslDevices"} 与映射回执都靠它们）
        'mcpWslDeviceByBusid', 'mcpWslControlPath', 'mcpWslDevicesState', 'mcpWslMapOutcome',
        'mcpSerialPortOptions'].map(extractFunction),
  ].join('\n'), sbReg);

  // ---- 纯函数：路径派生 ----
  check(sbReg.mcpSlug('port-Select!') === 'port_Select', 'mcpSlug 清洗非字母数字', sbReg.mcpSlug('port-Select!'));
  check(sbReg.mcpSlug('') === 'x', 'mcpSlug 空串有兜底');
  check(sbReg.mcpPanelOfMid('main') === 'serial' && sbReg.mcpPanelOfMid('extra-3') === 'serial',
    'main/extra-N 归串口面板');
  check(sbReg.mcpPanelOfMid('wsl') === 'wsl' && sbReg.mcpPanelOfMid('wsl-x2') === 'wsl', 'wsl/wsl-xN 归 WSL');
  check(sbReg.mcpPanelOfMid('ble-mon') === 'ble', 'ble-mon 归蓝牙');
  check(sbReg.mcpPanelOfMid('') === 'global', '空 mid 归全局');
  check(sbReg.mcpGroupOfField('portSelect') === 'conn' && sbReg.mcpGroupOfField('btnStart') === 'conn',
    '连接类字段归 conn');
  check(sbReg.mcpGroupOfField('btnSend') === 'send', 'btnSend 归 send');
  check(sbReg.mcpGroupOfField('btnTs') === 'toolbar', '其余 btn* 归 toolbar');
  check(sbReg.mcpGroupOfField('qcmd3') === 'adv', 'qcmd* 归 adv');
  check(sbReg.mcpGroupOfField('whatever') === 'misc', '认不出的归 misc');
  check(sbReg.mcpJoinPath('serial', 'conn', 'portSelect') === 'serial.conn.portSelect', '路径拼接');

  // ---- 控件类型识别 ----
  check(sbReg.mcpKindOf(portSel) === 'select', '带 .sel 类的 div 视为 select');
  check(sbReg.mcpKindOf(nativeSel) === 'select', '原生 select');
  check(sbReg.mcpKindOf(chk) === 'checkbox', 'checkbox');
  check(sbReg.mcpKindOf(baud) === 'number', 'number');
  check(sbReg.mcpKindOf(iBtn) === 'toggle', '.ibtn 视为 toggle');
  check(sbReg.mcpKindOf(btnStart) === 'button', '普通 button');

  // ---- 读写往返：写回的必须是"写后的真实值" ----
  sbReg.mcpWriteEl(portSel, 'select', 'COM3');
  check(portSel.getAttribute('data-val') === 'COM3', '自定义下拉：写值点中了对应选项');
  check(sbReg.mcpReadEl(portSel, 'select') === 'COM3', '读回写入的值');
  sbReg.mcpWriteEl(baud, 'number', 9600);
  check(sbReg.mcpReadEl(baud, 'number') === '9600', '数字输入写后读回字符串形式的真实值');
  sbReg.mcpWriteEl(chk, 'checkbox', true);
  check(chk.checked === true, 'checkbox 由合成 click 打开');
  sbReg.mcpWriteEl(chk, 'checkbox', true);
  check(chk._clicks === 1, '值没变就不重复点（避免无意义的状态抖动）');
  sbReg.mcpWriteEl(iBtn, 'toggle', true);
  check(iBtn.classList.contains('on'), 'toggle 写 true 后加上 on 类');
  sbReg.mcpWriteEl(btnStart, 'button', true);
  check(btnStart._clicks === 1, '按钮写值 = 点一次');

  // ---- 注册表构建：路径 + data-mcp 注入 + 唯一性 ----
  const total = sbReg.mcpBuildRegistry();
  check(total === mcpNodes.length, '每个可交互元素都进了注册表', total);
  check(!!sbReg.MCP_REGISTRY['serial.conn.portSelect'], 'main-portSelect → serial.conn.portSelect');
  check(!!sbReg.MCP_REGISTRY['serial.conn.btnStart'], 'main-btnStart → serial.conn.btnStart');
  check(!!sbReg.MCP_REGISTRY['serial.conn.baudRate'], 'main-baudRate → serial.conn.baudRate');
  check(!!sbReg.MCP_REGISTRY['serial.conn.chkDTR'], 'main-chkDTR → serial.conn.chkDTR');
  check(!!sbReg.MCP_REGISTRY['serial.toolbar.btnTs'], 'main-btnTs → serial.toolbar.btnTs');
  check(!!sbReg.MCP_REGISTRY['global.ui.themeSwitch'], 'themeSwitch → global.ui.themeSwitch');
  check(!!sbReg.MCP_REGISTRY['serial.conn.viewMode'], 'extra-N 是串口监视器 → serial.conn.viewMode');
  const uniq = Object.keys(sbReg.MCP_REGISTRY).length;
  check(uniq === mcpNodes.length, '路径唯一（撞了就加序号）', uniq);

  // ---- WSL 设备行：控件得"认得出是哪台设备"，AI 拿到的路径得"点得中" ----
  // 背景：设备行是动态 innerHTML，行里的「映射」复选框原本连 id 都没有 → 只能落到
  // "input_<全局序号>" 的兜底名字，既认不出设备、序号还会随任何 DOM 变化而漂移。
  check(!!sbReg.MCP_REGISTRY['wsl.ui.wslMap_2_1'],
    '设备行的「映射」复选框有稳定路径（由 busid 决定，不是 input_<全局序号>）');
  check(/COM7/.test(sbReg.MCP_REGISTRY['wsl.ui.wslMap_2_1'].label),
    '它的 label 带设备身份（COM 名）—— ui_list 才认得出哪一行是哪台设备',
    sbReg.MCP_REGISTRY['wsl.ui.wslMap_2_1'].label);
  // 路径规则必须只有一处：mcpWslControlPath 算出来的要和注册表里的**完全一致**，
  // 否则 `ui_get_state{section:"wslDevices"}` 给 AI 的 mapControlPath 是个点不中的地址。
  check(sbReg.mcpWslControlPath('2-1', 'map') === 'wsl.ui.wslMap_2_1'
    && sbReg.MCP_REGISTRY[sbReg.mcpWslControlPath('2-1', 'map')] !== undefined,
    'mcpWslControlPath 与注册表路径一致（AI 直接用 mapControlPath，不用自己猜 slug 规则）',
    sbReg.mcpWslControlPath('2-1', 'map'));

  // 设备表本身：COM 名、状态、以及"可直接交给 ui_set 的路径"三样都得在
  sbReg._wslRunning = true;
  sbReg._wslDevices = [
    { busid: '2-1', port: 'COM7', name: 'USB-SERIAL CH340', vidpid: '1A86:7523', hasCom: true, status: 'unmapped' },
    { busid: '3-4', port: '-', name: 'CP2102', vidpid: '10C4:EA60', hasCom: false, status: 'mapped', wslPath: '/dev/ttyUSB0' },
  ];
  const wslState = sbReg.mcpWslDevicesState();
  check(wslState.count === 2 && wslState.mapped === 1 && wslState.devices[0].port === 'COM7',
    'wslDevices 报出 COM 名与已映射台数（用户嘴里的"把 COM7 映射到 WSL"就靠它对上号）',
    JSON.stringify(wslState.devices[0]));
  check(wslState.devices[1].mapControlPath === 'wsl.ui.wslMap_3_4'
    && wslState.devices[1].wslPath === '/dev/ttyUSB0',
    '每条设备都带 mapControlPath 与 WSL 路径（AI 不用在 busid 和控件路径之间做翻译）',
    JSON.stringify(wslState.devices[1]));
  // 面板是懒初始化的：没打开过时设备表为空，必须说清是"还没加载"而不是"没有设备"
  check(wslState.panelOpened === true && wslState.note === null,
    '设备列表容器在（面板打开过）→ 不再提示"先打开面板"');
  sbReg.document.getElementById = () => null;
  check(/面板还没打开过/.test(sbReg.mcpWslDevicesState().note),
    '面板没打开过时要说"还没加载"，不能让 AI 以为这台机器没有 USB 设备',
    String(sbReg.mcpWslDevicesState().note));
  sbReg.document.getElementById = (id) => ({ 'main-wslDeviceList': wslDeviceList, 'wsl-portDrop': wslPortDrop }[id] || null);

  // ---- 假成功防线：点了之后"到底跑起来没有"，只能看 _wslBusy ----
  // `toggleWslMapping` 在**第一个 await 之前**就置 busy，所以点击返回的同一刻就能判定；
  // 因此不需要等待/轮询，也就不会去撞界面桥的 5s 预算（等过头 = -32004 假失败）。
  sbReg._wslBusy = {};
  const mapNotStarted = sbReg.mcpWslMapOutcome('2-1', true);
  check(mapNotStarted.settled === true && mapNotStarted.alreadyInTargetState === false
    && !/已发起/.test(mapNotStarted.note),
    '没跑起来就如实说"没跑起来"，不谎报成功', JSON.stringify(mapNotStarted));
  sbReg._wslBusy = { '2-1': true };
  const mapInFlight = sbReg.mcpWslMapOutcome('2-1', true);
  check(mapInFlight.settled === false && mapInFlight.inFlight === true && /不要重试/.test(mapInFlight.note),
    '真在跑 → settled=false + 明确"不要重试"（映射几十秒，还可能卡在授权框上等用户点）',
    JSON.stringify(mapInFlight));
  const mapStale = sbReg.mcpWslMapOutcome('9-9', true);
  check(mapStale.stale === true && /不在当前设备表/.test(mapStale.note),
    '拿过期 busid 操作要能自解释（设备表每 5 秒刷新一次）', JSON.stringify(mapStale));
  sbReg._wslBusy = {};

  // ---- portOptions：读的就是该分栏下拉里那一份（WSL 是 /dev 路径，Windows 是 COM 名）----
  const portOpts = sbReg.mcpSerialPortOptions('wsl');
  check(portOpts.length === 2 && portOpts[0].value === '/dev/ttyUSB0'
    && portOpts[0].label === '/dev/ttyUSB0(CH340)' && portOpts[0].inUse === false
    && portOpts[1].inUse === true,
    'portOptions 从 <mid>-portDrop 的 .sel-opt[data-val] 读，并标出被占用的端口',
    JSON.stringify(portOpts));
  check(sbReg.mcpSerialPortOptions('main').length === 0,
    '没有对应下拉时回空数组（不是抛错），免得读状态这条路被带崩');
  check(portSel.getAttribute('data-mcp') === 'serial.conn.portSelect',
    'data-mcp 属性已注入（这是唯一锚点）', portSel.getAttribute('data-mcp'));
  const noIdPath = noIdBtn.getAttribute('data-mcp');
  check(!!noIdPath && noIdPath.indexOf('global.') === 0,
    '没有 id 的控件也有稳定路径（靠面板+标签+文档序兜底）', noIdPath);

  // ---- 禁用原因要能说清楚（AI 最需要这个）----
  const disBtn = mcpFakeEl('button', { id: 'main-btnX', disabled: true });
  sbReg.MCP_REGISTRY['serial.misc.btnX'] = sbReg.mcpEntryFor(
    Object.assign(disBtn, { getAttribute: disBtn.getAttribute.bind(disBtn) }), 99);
  check(sbReg.mcpDisabledReason(disBtn) !== null, '被禁用的控件能给出原因');

  // ---- ui 命令处理 ----
  const all = sbReg.mcpHandleUiCmd('list', {});
  check(all.ok === true && all.value.total === mcpNodes.length, 'ui_list 返回全部', JSON.stringify(all.value && all.value.total));
  const onlySerial = sbReg.mcpHandleUiCmd('list', { panel: 'serial' });
  check(onlySerial.value.controls.every((c) => c.panel === 'serial'), 'ui_list 能按面板过滤');
  const q = sbReg.mcpHandleUiCmd('list', { query: 'baud' });
  check(q.value.total === 1 && q.value.controls[0].path.indexOf('baudRate') > 0,
    'ui_list 能按关键字过滤', JSON.stringify(q.value.controls.map((c) => c.path)));
  const page1 = sbReg.mcpHandleUiCmd('list', { limit: 2 });
  check(page1.value.controls.length === 2 && !!page1.value.nextCursor, 'ui_list 分页给出 nextCursor');
  const page2 = sbReg.mcpHandleUiCmd('list', { limit: 2, cursor: page1.value.nextCursor });
  check(page2.value.controls[0].path !== page1.value.controls[0].path, '第二页与第一页不重复');

  // 游标必须夹到非负：JS `slice` 对负数是从末尾算的，`cursor:-5` 会静默返回末尾几条，
  // 还把负数当 nextCursor 回传（客户端此后每页都空、并永久跳过前半段控件）。2026-09 修。
  const negCur = sbReg.mcpHandleUiCmd('list', { limit: 2, cursor: -5 });
  check(negCur.ok === true
      && negCur.value.controls[0].path === all.value.controls[0].path
      && Number(negCur.value.nextCursor) > 0,
    'cursor 为负数时按 0 处理（不能走"负数从末尾算"的语义）',
    JSON.stringify({ first: negCur.value.controls[0] && negCur.value.controls[0].path, next: negCur.value.nextCursor }));
  check(sbReg.mcpHandleUiCmd('list', { limit: 2, cursor: '-5' }).value.controls[0].path
      === all.value.controls[0].path,
    'cursor 传字符串负数同样夹到 0');

  const desc = sbReg.mcpHandleUiCmd('describe', { path: 'serial.conn.portSelect' });
  check(desc.ok === true && desc.value.inputSchema, 'ui_describe 返回输入格式');
  check(Array.isArray(desc.value.inputSchema.properties.value.enum)
     && desc.value.inputSchema.properties.value.enum.indexOf('COM3') >= 0,
    '下拉的可选值作为 enum 暴露（AI 不用猜）',
    JSON.stringify(desc.value.inputSchema.properties.value));

  const g = sbReg.mcpHandleUiCmd('get', { path: 'serial.conn.baudRate' });
  check(g.ok === true && g.value.value === '9600', 'ui_get 读实时值', JSON.stringify(g.value));

  const nf = sbReg.mcpHandleUiCmd('get', { path: 'no.such.control' });
  check(nf.ok === false && nf.notFound === true,
    '找不到控件时带 notFound 标记（后端据此返回协议级 -32602）', JSON.stringify(nf));

  // 先把值改回去，确保这次 set 真的产生差异（前面"读写往返"把夹具改成了 COM3）
  portSel.setAttribute('data-val', 'COM1');
  const setRes = sbReg.mcpHandleUiCmd('set', { path: 'serial.conn.portSelect', value: 'COM3' });
  check(setRes.ok === true && setRes.value.effects.length === 1, 'ui_set 记录前后值差异',
    JSON.stringify(setRes.value.effects));
  check(setRes.value.results[0].ok === true && setRes.value.results[0].value === 'COM3',
    'ui_set 返回写后的真实值', JSON.stringify(setRes.value.results[0]));

  // 单目标失败 = **整次调用失败**：只给一个 path 却回 ok:true，调用方会以为点成功了
  const disSet = sbReg.mcpHandleUiCmd('set', { path: 'serial.misc.btnX', value: 'x' });
  check(disSet.ok === false && !!disSet.disabledReason,
    '单目标操作被禁用 → 整次调用失败并给出原因（而不是顶层 ok:true）',
    JSON.stringify(disSet));

  const singleNf = sbReg.mcpHandleUiCmd('click', { path: 'no.such.control' });
  check(singleNf.ok === false && singleNf.notFound === true,
    '单目标点了不存在的控件 → ok:false + notFound（→ 协议级 -32602，而不是 -32006）',
    JSON.stringify(singleNf));

  const batch = sbReg.mcpHandleUiCmd('set', { items: [
    { path: 'serial.conn.baudRate', value: 57600 },
    { path: 'no.such.control', value: 1 },
  ] });
  check(batch.ok === true && batch.value.results.length === 2 && batch.value.results[0].ok === true && batch.value.results[1].ok === false,
    '多目标才是批量语义：调用本身成功、逐条返回成败（一条失败不影响其它）', JSON.stringify(batch.value.results));

  // 回执管道：两端各自的单测都绿过，中间这段没人管 —— 于是 notFound 在真机上一次都没传到后端
  // （2026-09 独立一致性检查发现：所有"路径/取值不存在"都退化成了 -32006）。
  check(/notFound: !!\(res && res\.notFound\)/.test(html) && /invalidParams: !!\(res && res\.invalidParams\)/.test(html),
    'mcp_ui_ack 回执必须回传 notFound / invalidParams（丢了它们，-32602 那条映射就是死代码）');
  check(/fn ui_ack_payload\(/.test(mcpSrc) && /"notFound": not_found/.test(mcpSrc) && /"invalidParams": invalid_params/.test(mcpSrc),
    '后端 ack 侧确实有这两个字段，且与前端字段名一致');

  check(sbReg.mcpHandleUiCmd('bogus', {}).ok === false, '未知 ui 操作明确失败');

  // ---- innerHTML 重画（节点数不变）也必须让注册表失效 ----
  // WSL 设备表每 5 秒整棵重画一次，设备个数不变时**节点总数恰好一样** ——
  // 只比数量的旧实现会把一批已脱离 DOM 的旧元素留在注册表里：它们照样 enabled()、
  // 照样能 click()，于是 ui_set 点的是空气却回 ok:true（行内 onchange 里还可能带着旧下标，
  // 去操作**另一台设备**）。这里模拟"换个新元素顶上、数量不变"。
  {
    const beforeRebuild = sbReg.MCP_REGISTRY['serial.conn.portSelect'].el;
    portSel.parentNode = null;                       // 旧元素脱离 DOM
    mcpNodes[0] = mcpFakeEl('div', { id: 'main-portSelect', class: 'sel', 'data-val': 'COM1' });
    sbReg.mcpEnsureRegistry(false);
    check(sbReg.MCP_REGISTRY['serial.conn.portSelect'].el !== beforeRebuild
      && sbReg.MCP_REGISTRY['serial.conn.portSelect'].el === mcpNodes[0],
      '节点数没变但元素换过（面板 innerHTML 重画）→ 注册表必须重建，'
      + '否则 ui_set 点的是已脱离 DOM 的旧元素却回 ok:true');
    // 反方向：元素都还在树里时**不该**无谓重建（每次都重建 = 每次都重报一遍 ctl_* 注册表）。
    // 用"条目对象换没换"来判：重建会为每个元素造一个新的 entry 对象。
    mcpNodes[0].parentNode = pane;                   // 新元素也在树里（真机就是这样）
    const entryBefore = sbReg.MCP_REGISTRY['wsl.ui.wslMap_2_1'];
    sbReg.mcpEnsureRegistry(false);
    check(sbReg.MCP_REGISTRY['wsl.ui.wslMap_2_1'] === entryBefore,
      '元素都在树里、数量也没变 → 不重建（entry 对象都不换）');
  }

  // ---- 跨端：ui_get_state 的区段清单（Rust enum ↔ 前端分支 ↔ 报错提示）----
  // 少写一边的表现是**静默**的：照描述传 section:"wslDevices"，前端回一句"没有这个区段"，
  // 而两端各自的单测都是绿的（与 2026-09 那次 notFound 丢字段同源）。
  check(/sec === 'wslDevices'/.test(html),
    '前端 ui_get_state 真有 wslDevices 分支（Rust 的 enum 里有它）');
  check(/"enum": \["serial", "wsl", "ble", "bleDevices", "wslDevices", "theme", "window", "monitors"\]/.test(mcpSrc),
    'Rust 侧 section 的 enum 与前端分支对得上（多一个少一个都会静默失败）');
  check(/description[\s\S]{0,600}?mapControlPath/.test(mcpSrc)
    || /mapControlPath[\s\S]{0,600}?description/.test(mcpSrc),
    'Rust 的 section 描述里点出了 mapControlPath（AI 靠这一句才知道控件路径能从哪拿）');

  // ---- 映射那条链路的源码形状 ----
  // 按 busid 寻址（下标会随 innerHTML 重画过期 → 会去操作另一台设备）
  check(/onchange="toggleWslMapping\(\\'' \+ jsBusid \+ '\\', this\.checked\)"/.test(html),
    '「映射」复选框按 busid 调 toggleWslMapping（不再传下标）');
  check(!/toggleWslMapping\(\\'' \+ mid \+ '\\', ' \+ idx/.test(html),
    '旧的 (mid, idx, checked) 调用已经删掉');
  check(/async function toggleWslMapping\(busid, checked\)/.test(html),
    'toggleWslMapping 的签名就是 (busid, checked)');
  check(/var device = mcpWslDeviceByBusid\(busid\);/.test(html),
    '函数体内按 busid 取设备（唯一真源 _wslDevices）');
  check(/var attachId = device\.busid;/.test(html) && /var autoAttachId = d\.busid;/.test(html) &&
        !/hasCom \? (?:device|d)\.port : (?:device|d)\.busid/.test(html),
    '手动/自动映射都按 busid 寻址（usbipd 5.3 的 COM 后缀可能过期或撞号，按 COM 找会映射错设备）');
  check(/usbipd_connected_lines/.test(mainRs) && /Persisted:/.test(mainRs),
    '后端只从 usbipd list 的 Connected 段找设备（5.3 的 Persisted 段是历史 GUID 行，不能当匹配源）');
  check(/if \(mapBusid\) itemRes\.mapRequest = mcpWslMapOutcome\(mapBusid, after\);/.test(html),
    '界面桥把 mapRequest 挂进回执（同步回执只能说"发起了"，不能说"映射好了"）');
  // 映射前必须先停掉目标 COM 口的监控：attach 后 Windows 侧端口消失，
  // 继续开着监控只会连续读失败/自动重连，端口也释放不干净。
  check(/async function stopMonitoringForWslMap\(portName\)/.test(html),
    '存在映射前停止目标 COM 口监控的 helper');
  check(/!m\.isWsl && m\.portName === portName/.test(html),
    'helper 只停 Windows 分栏，且只停目标端口（不误伤 WSL 分栏）');
  check((html.match(/await stopMonitoringForWslMap\(device\.port\)/g) || []).length >= 2,
    '手动映射和自动映射都在 attach 前调用停止监控');
  check(/id="wslMap-' \+ safeBusid \+ '" data-wsl-busid="' \+ safeBusid \+ '"/.test(html),
    '设备行给「映射」复选框写了 id 与 data-wsl-busid（前者给路径，后者给回执判据）');
  check(/id="wslAutoMap-' \+ safeBusid \+ '"/.test(html),
    '「自动」开关同样有稳定 id（按 busid 而不是 VID:PID —— 同型号设备会撞 id）');
  check(/id="wslRow-' \+ safeBusid \+ '"/.test(html),
    '设备行本身也有稳定 id（否则它在注册表里只是 div_<全局序号>）');
  check(/aria-label="' \+ safeMapLabel \+ '"/.test(html) && /aria-label="' \+ safeAutoLabel \+ '"/.test(html)
    && /aria-label="' \+ safeRowLabel \+ '"/.test(html),
    '三个控件都用 aria-label 承载身份（注册表 label 读 title || aria-label）');

  // ---- WSL 设备表：第一列从 BUSID 改为「映射前的 Windows 端口」（列名 WIN 端口，2026-12 用户要求，例：COM9）----
  check(/WSL_HOST_PORT_COL_WIDTH \+ 'px;flex-shrink:0;text-align:center;">WIN 端口<\/span>/.test(html),
    'WSL 设备表第一列表头是「WIN 端口」，不再是 BUSID');
  check(/min-width:140px;text-align:center;">WSL 端口<\/span>/.test(html),
    '第二列表头改成「WSL 端口」，避免与 Windows 端口重名');
  check(!/>BUSID<\/span>/.test(html), 'WSL 设备表不再渲染 BUSID 表头或 BUSID 单元格');
  check(/probe\.innerHTML = '<span style="width:' \+ WSL_HOST_PORT_COL_WIDTH \+ 'px;flex-shrink:0;text-align:center;">WIN 端口<\/span>'/.test(html),
    '表头测量探针与真实表头共用同一列宽和文案（避免「设备名称」标题错位）');
  check(/wslDisplayHostPort\(device\)/.test(html)
    && /wslRememberHostPort\(device\)/.test(extractFunction('toggleWslMapping')),
    '映射前记住 Windows 端口，设备行显示映射前的值');
  (function wslHostPortColumnBehaviour() {
    const listEl = { innerHTML: '' };
    const xs = {
      document: { getElementById: (id) => (id === 'main-wslDeviceList' ? listEl : null) },
      _wslDevices: [], _wslBusy: {}, _wslSelectedBusid: null, _wslAutoMap: {}, _wslPreMapPorts: {}, _wslRunning: true,
      wslNameHeaderMargin: function() { return 0; },
      wslDeviceStatus: function() { return { cls: 'free', tip: '' }; },
      WSL_HOST_PORT_COL_WIDTH: 112,
    };
    vm.createContext(xs);
    vm.runInContext([
      extractFunction('escapeHtml'),
      ...['wslHostPortValid', 'wslRememberHostPort', 'wslSyncHostPorts', 'wslDisplayHostPort', 'renderWslDeviceList']
        .map(extractFunction),
    ].join('\n'), xs);
    xs._wslDevices = [
      { busid: '2-1', port: 'COM9', name: 'USB 串行设备', vidpid: '1A86:7523', hasCom: true, status: 'unmapped' },
      { busid: '3-4', port: '-', name: 'CP2102', vidpid: '10C4:EA60', hasCom: false, status: 'mapped', wslPath: '/dev/ttyUSB0' },
    ];
    xs.wslSyncHostPorts(xs._wslDevices);
    xs.renderWslDeviceList('main');
    let out = listEl.innerHTML;
    check(/>COM9<\/span>/.test(out) && />WIN 端口<\/span>/.test(out) && !/>2-1<\/span>/.test(out),
      '未映射设备第一列显示 Windows 端口 COM9，不显示 busid 2-1');
    check(/>WSL 端口<\/span>[\s\S]*?\/dev\/ttyUSB0/.test(out),
      '已映射设备的第二列显示 WSL 路径');
    check(xs.wslDisplayHostPort({ busid: '9-9', port: '-', status: 'unmapped', hasCom: false }) === '—',
      '没有 COM 口的设备第一列显示破折号，不拿 busid 冒充 Windows 端口');
    // 模拟映射后刷新：Windows 侧 COM 口消失，usbipd 返回的 port 变成 "-"。
    // 第一列仍须显示映射前的 COM9，而不是变回 busid 或破折号。
    xs._wslDevices[0].status = 'mapped';
    xs._wslDevices[0].port = '-';
    xs._wslDevices[0].wslPath = '/dev/ttyACM1';
    xs.wslSyncHostPorts(xs._wslDevices);
    xs.renderWslDeviceList('main');
    out = listEl.innerHTML;
    check(/>COM9（映射前）<\/span>[\s\S]*?\/dev\/ttyACM1/.test(out),
      '映射后 port 被刷新为 "-"，第一列显示「COM9（映射前）」（WSL 路径在第二列）');
    check(!/>COM9<\/span>[\s\S]*?\/dev\/ttyUSB0/.test(out) && !/>COM9<\/span>[\s\S]*?\/dev\/ttyACM1/.test(out),
      '未映射设备的当前 COM9 不标「映射前」，已映射行标明「映射前」以区分被复用的 COM 号');
    check(xs.wslDisplayHostPort(xs._wslDevices[0]) === 'COM9',
      '映射后的设备仍按映射前 Windows 端口显示');
    // 取消映射后 Windows 重新枚举出新的 COM 口，第一列应更新为新端口
    xs._wslDevices[0].status = 'unmapped';
    xs._wslDevices[0].port = 'COM12';
    xs.wslSyncHostPorts(xs._wslDevices);
    xs.renderWslDeviceList('main');
    check(/>COM12<\/span>/.test(listEl.innerHTML) && !/COM9/.test(listEl.innerHTML),
      '取消映射后 Windows 重新分配 COM12，第一列更新为当前端口');
  })();

  console.log('\n【MCP 日志中心（S7）】');

  // 源码：生产端旁路点（设计原则是"在生产处复制"，而不是去抢前端轮询的队列）
  check(/loghub::hub\(\)\s*\.push\(\s*"app"/.test(mainRs), 'dbg_log 旁路进 app 通道');
  check(/loghub::hub\(\)\s*\.push\(\s*"error"/.test(mainRs), 'report_error 旁路进 error 通道');
  check(/"ble:rx"/.test(mainRs), 'BLE 通知循环旁路进 ble:rx（生产端复制，不抢队列）');
  check(/fn log_push_batch\(/.test(mcpSrc) && /mcp::log_push_batch,/.test(mainRs),
    '后端有并注册了 log_push_batch');
  check(/invoke\('log_push_batch'/.test(html), '前端回灌调用后端');
  // 「MCP 不能影响主程序」落到代码上 = 外部输入必须有界，且校验必须在**碰主程序之前**。
  // 用 mcpSrc 而不是 mcpProd：protocol.rs 的 cfg(test) 截断点落在**常量声明之后、分派之前**，
  // 所以"常量 + 分派"跨不过去（这不是要测测试代码，是截断点的限制）。
  // 用**下标比较**而不是"900 字符窗口"：窗口一旦被新增校验撑破，这条断言就会假红，
  // 而它真正想说的是"校验代码在下发到界面之前"。
  const uiSetCheckAt = mcpSrc.indexOf('n > MAX_UI_SET_ITEMS');
  const uiCallSetAt = mcpSrc.indexOf('core.ui_call("set", payload)');
  check(/pub const MAX_UI_SET_ITEMS: usize = 200;/.test(mcpSrc)
    && uiSetCheckAt > 0 && uiCallSetAt > uiSetCheckAt,
    'ui_set.items 有上限，且在**下发到界面之前**就被挡住（那条链路跑在 WebView 主线程上）');
  check(/pub const MAX_SEND_CHARS: usize = 64 \* 1024;/.test(mcpSrc)
    && /chars\(\)\.count\(\) > MAX_SEND_CHARS/.test(mcpSrc),
    'serial_send.data 有上限（串口写队列不能被一次灌满）');
  check(/maxUiSetItems/.test(mcpSrc) && /maxSendChars/.test(mcpSrc),
    '两条上限都在 mcp_limits 里对客户端公开（不让人靠撞墙发现）');
  // 只挡"条数"挡不住"一条巨型字符串"：单条 value 也得有界，且同样校验在碰界面之前
  check(/pub const MAX_UI_SET_VALUE_CHARS: usize = 8192;/.test(mcpSrc)
    && /check_text_len\(it, "value", MAX_UI_SET_VALUE_CHARS/.test(mcpSrc)
    && /maxUiSetValueChars/.test(mcpSrc),
    'ui_set 单条 value 也有上限、也发生在下发之前、也进 mcp_limits');
  // 快速指令的"只报告不执行"缺陷：这三个常量原来只出现在常量声明与 limits_json 里
  check(/fn check_text_len\(/.test(mcpSrc)
    && /check_text_len\(args, "value", MAX_QUICK_CMD_VALUE_CHARS/.test(mcpSrc)
    && /check_text_len\(args, "name", MAX_QUICK_CMD_LABEL_CHARS/.test(mcpSrc),
    '快速指令的 value / 组名长度上限**真的被执行**（原来只报告不执行）');
  check(/mcpLogPush\(mcpCh/.test(html), 'bufferPush 里接了回灌（所有输出行的唯一漏斗）');
  // 通道名规则**只允许有一处**（mcpSerialLogChannels）：写侧（bufferPush）与读侧
  // （serial_get_output 拿 mcpSerialState 里的 logChannels）必须用同一套名字。
  check(/function mcpSerialLogChannels\(mid\)[\s\S]{0,220}?\(m\.isWsl \? 'wsl:' : 'serial:'\) \+ mid/.test(html),
    '通道名按 WSL/串口 + 收发方向区分，且只在这一处拼');
  check(/'ui:err' : 'ui:sys'/.test(html), '界面系统提示进 ui:sys / ui:err 通道');
  check(/var _mcpLogBatchMax = 200;/.test(html) && /var _mcpLogQueueMax = 2000;/.test(html),
    '回灌有"单批 + 队列"双上限');
  check(/_mcpLogFlushMs = 200/.test(html), '回灌节流 200ms（避免高频串口把 IPC 打爆）');

  // 源码：日志工具与硬约束
  ['log_channels', 'log_tail', 'log_search', 'log_stats', 'log_clear'].forEach((t) => {
    check(new RegExp('"name": "' + t + '"').test(mcpSrc), '日志工具已定义 ' + t);
  });
  // `log_export` 被故意删掉（2026-09，用户要求）：它是唯一能把全部通道日志一次塞进返回体的工具
  // （省略 channels = 全部 × 上限 20000 行/通道），而**返回体没有大小上限** —— 一次可能几十 MB。
  // 这条守着"别顺手加回来"，以及"旧客户端拿着旧名字调过来要能被指路"。
  check(!/"name": "log_export"/.test(mcpProd) && /log_export 已删除/.test(mcpProd)
    && /fn log_export_is_gone_and_the_old_name_points_somewhere/.test(mcpSrc),
    'log_export 已删除，且旧名字会得到"已删除 + 替代方案"的报错（有测试守着）');
  check(/fn drop_all/.test(mcpSrc), '停用时真正释放通道，而不是只清空内容');
  // 全局内存兜底必须**被执行**，不能只是报告值（`log_stats` 里的 totalCapBytes 曾是空头承诺）
  check(/pub const TOTAL_CAP_BYTES/.test(mcpSrc) && /pub const MAX_CHANNELS/.test(mcpSrc),
    '有全局字节上限与通道数上限两个常量');
  check(/fn reclaim\(/.test(mcpSrc) && /if self\.total_bytes\.load\(Ordering::Relaxed\) > TOTAL_CAP_BYTES/.test(mcpSrc),
    'push 超全局预算时真的触发回收（不是只把数字报出去）');
  check(/fn handle_capped\(/.test(mcpSrc) && /if map\.len\(\) >= MAX_CHANNELS/.test(mcpSrc),
    '通道表本身也有上限（通道名是动态的，开多个监视器就多几个通道）');
  check(/try_lock\(\)[\s\S]{0,600}?MAX_RECLAIM_PER_CALL/.test(mcpSrc),
    '回收用 try_lock 且单次只动固定几个通道（有界代价，不拖累生产者）');
  check(/channel_skips/.test(mcpSrc) && /reclaims/.test(mcpSrc),
    '两种新的丢弃/回收计数都被暴露出来（丢了多少要能查）');
  check(/fn global_budget_is_enforced_across_channels/.test(mcpSrc)
    && /fn channel_count_is_capped_and_skips_are_counted/.test(mcpSrc)
    && /fn reclaim_never_blocks_the_producer/.test(mcpSrc),
    '三条内存兜底单测都在（全局预算 / 通道封顶 / 回收不阻塞）');
  check(/fn cap_for\(/.test(mcpSrc) && /512 \* 1024/.test(mcpSrc), '每通道有字节上限表');
  check(/try_lock\(\)/.test(mcpSrc) && /lock_skips/.test(mcpSrc),
    '写入用 try_lock：拿不到锁就丢弃并计数（绝不阻塞生产者）');
  check(/MAX_LINE_BYTES/.test(mcpSrc) && /被截断/.test(mcpSrc), '单条日志会截断并留标记');
  check(/OVERHEAD_PER_LINE/.test(mcpSrc), '字节统计含每行固定开销（否则上限形同虚设）');
  check(/enabled: AtomicBool::new\(false\)/.test(mcpSrc), '默认关闭：MCP 停用时零成本');
  check(/since_seq/.test(mcpSrc), '支持按 seq 增量拉取日志');
  // 读日志的**编码档**（省 token，2026-09）：json 逐行结构化是默认，text 是一行一条纯文本。
  // 三条底线：① 两种编码共用同一次选取（数据/丢弃账一致）；② "一行一条"的写法只有一处；
  // ③ 头部必须带丢弃账与漏读量 —— 省 token 不能变成"让 AI 以为日志是完整的"。
  check(/pub enum LogFormat/.test(mcpProd) && /pub fn tail_fmt\(/.test(mcpProd)
    && /LogFormat::Json => \{[\s\S]{0,200}?out\["lines"\]/.test(mcpProd),
    '读日志有 json/text 两档编码，且共用同一次选取（换编码只换写法）');
  check(/pub fn push_text_line\(/.test(mcpProd) && /fn push_escaped\(/.test(mcpProd),
    '"一行一条"的文本写法（含转义）只有一处，两个工具不许各写一遍');
  check(/'\\n' => out\.push_str/.test(mcpProd) && /'\\r' => out\.push_str/.test(mcpProd),
    '正文里的 CR/LF 必须转义：否则一条记录跨多行、还能伪造出头部行');
  check(/fn render_text_page\(/.test(mcpProd) && /missed=/.test(mcpProd)
    && /dropped=/.test(mcpProd) && /mayBeIncomplete=/.test(mcpProd)
    && /nextSinceSeq=/.test(mcpProd),
    'text 编码的头部必须带 dropped/missed/mayBeIncomplete/nextSinceSeq');
  check(/fn serial_text_header\(/.test(mcpProd) && /fn serial_output_reads_rx_tx/.test(mcpSrc),
    'serial_get_output 的文本页头部同样带两通道各自的丢弃账');
  check(/fn log_format_arg\(/.test(mcpProd) && /"enum": \["json", "text"\]/.test(mcpProd),
    'format 只认 json/text，写错报 -32602（绝不静默退回 json）');
  check(/const TEXT_PAYLOAD_TOOLS: &\[&str\] = &\["log_tail", "serial_get_output"\]/.test(mcpProd)
    && /fn take_rendered_text\(/.test(mcpProd),
    'text 编码的正文要搬进 content 文本（只一份，不重复计费），工具清单登记在案');
  check(/fn text_format_tools_are_all_in_the_text_payload_list/.test(mcpSrc)
    && /fn log_tail_text_format_puts_the_logs_in_the_content_text/.test(mcpSrc)
    && /fn log_tail_text_format_is_cheaper_on_the_wire/.test(mcpSrc),
    '有测试守着"漏登记就退化成摘要"和"确实更省 token"');
  check(/"truncated": returned >= lines/.test(mcpProd),
    'truncated 只表示"这一页被行数顶住"（漏了多少另有 missed），不再要求 dropped>0');
  // log_search 的三档模式（用**信息量**换 token）+ 字面量快路径。
  // 起因：用户问"日志改用 ripgrep 会不会更省" —— 实测 rg 子进程光启动就 20 ms，
  // 而我们全通道扫描 13~23 ms，省 token 的关键是**回多少文本**，不是搜得多快。
  check(/pub enum SearchMode/.test(mcpProd) && /pub fn search_with\(/.test(mcpProd)
    && /"mode": "count"/.test(mcpProd) && /"mode": "matches"/.test(mcpProd),
    'log_search 有三档 mode（lines/matches/count），且各档在返回里自报 mode');
  check(/fn search_mode_arg\(/.test(mcpProd) && /"enum": \["lines", "matches", "count"\]/.test(mcpProd),
    'mode 取值白名单在 Rust 侧也拦一道（写错报 -32602，不静默退回 lines）');
  check(/if use_regex \|\| need_ranges/.test(mcpProd)
    && /text\.contains\(&self\.literal\)/.test(mcpProd),
    '字面量 + 只要布尔值时走 contains 快路径（全塞进 regex 会慢 3 倍）');
  check((mcpProd.match(/filter\(\|m\| !m\.is_empty\(\)\)/g) || []).length >= 2,
    'matches/count 都跳过零长匹配（否则 `a*` 之类会用空片段把 limit 塞满）');
  check(/context 只对 mode/.test(mcpProd) && /MAX_SEARCH_CONTEXT/.test(mcpProd),
    'context 只对 lines 档有意义、且有上限（配错档要报错，不静默忽略）');
  check(/count 不该被它截断|必须扫完/.test(mcpProd),
    'count 档必须扫完（被 limit 提前打断会让"有几次"这个数字变成错的）');
  check(/fn log_search_modes_trade_information_for_tokens/.test(mcpSrc)
    && /fn count_mode_scans_everything_and_is_exact/.test(mcpSrc)
    && /fn literal_search_treats_metacharacters_as_plain_text/.test(mcpSrc),
    '有测试守着"计数精确""三档体积拉开""字面量不当正则"');
  check(/text: Box<str>,/.test(mcpProd) && !/text: Arc<str>/.test(mcpProd),
    '日志正文是独占字符串（Arc 试过又换回：省 2.6% 搜索时间，代价是多花 11% 日志内存）');
  // 读输出类工具（adb / ble）与 log_search 共用同一套检索词汇与**同一份匹配器**
  check(/fn parse_output_query\(/.test(mcpProd) && /fn shape_output_items\(/.test(mcpProd)
    && (mcpProd.match(/LogMatcher::new\(/g) || []).length >= 3,
    'adb_shell_read / ble_get_output 与 log_search 共用检索参数与匹配器（不许各写一遍）');
  check(/fn ble_get_output\(/.test(mcpProd) && /extra\["limit"\] = json!\(n\)/.test(mcpProd)
    && /extra\["sinceSeq"\]/.test(mcpProd),
    'ble_get_output 真的把 limit/sinceSeq 转发给前端（老实现只转 action/pane，两个参数从来没生效）');
  check(/fn check_search_pattern\(/.test(mcpProd) && /maxSearchPatternChars/.test(mcpProd),
    'pattern 有长度上限且能在 mcp_limits 里查到（1 MiB 请求体塞得进一条巨型正则）');
  check(/fn adb_shell_read_modes_search_the_pty_blocks/.test(mcpSrc)
    && /fn ble_get_output_forwards_paging_and_searches_the_items/.test(mcpSrc)
    && /fn search_pattern_length_is_capped_across_the_three_tools/.test(mcpSrc),
    '有测试守着 adb 检索档 / ble 转发+过滤 / 三方共用的图案上限');

  // 行为：批量与上限
  const logCalls = [];
  const logTimers = [];
  const sbHub = {
    console,
    invoke(cmd, args) { logCalls.push({ cmd: cmd, args: args }); return Promise.resolve(0); },
    setTimeout(fn) { logTimers.push(fn); return logTimers.length; },
    clearTimeout() {},
  };
  vm.createContext(sbHub);
  vm.runInContext([
    'var _mcpLogPending = []; var _mcpLogTimer = null; var _mcpLogFlushMs = 200;',
    'var _mcpLogBatchMax = 200; var _mcpLogQueueMax = 2000; var _mcpLogDropByCh = {};',
    extractFunction('mcpLogSchedule'),
    extractFunction('mcpLogFlush'),
    extractFunction('mcpLogPush'),
  ].join('\n'), sbHub);

  sbHub.mcpLogPush('serial:main:rx', 'info', 'rx', 'AT', 2);
  sbHub.mcpLogPush('serial:main:rx', 'info', 'rx', 'OK', 2);
  check(logCalls.length === 0, '未到冲刷窗口时不发送（批量而不是逐行）');
  logTimers[0]();
  check(logCalls.length === 1 && logCalls[0].cmd === 'log_push_batch', '到点后一次性发出');
  check(logCalls[0].args.lines.length === 2, '一批带走两行', logCalls[0].args.lines.length);
  check(logCalls[0].args.lines[0].channel === 'serial:main:rx' && logCalls[0].args.lines[0].dir === 'rx',
    '通道与方向确实带上了');

  logCalls.length = 0;
  for (let i = 0; i < 2500; i++) sbHub.mcpLogPush('ui:sys', 'info', 'none', 'l' + i, 1);
  check(sbHub._mcpLogPending.length === 2000, '待发队列有硬上限（防无界堆积）', sbHub._mcpLogPending.length);
  sbHub.mcpLogFlush();
  // 老实现只发最后 200 条、其余 1800 条静默丢掉且不计数（log_tail 会说"日志完整"）——
  // 现在拆成多批全部发出，队列丢弃的部分按通道记账。
  check(logCalls.length === 10, '2000 条按单批 200 拆成 10 批**全部**发出（不再只发最后 200 条）', logCalls.length);
  check(logCalls[0].args.lines.length === 200 && logCalls[9].args.lines.length === 200, '每批 200 条');
  check(logCalls[0].args.lines[0].text === 'l500',
    '队列满时丢的是最旧的（l0..l499 被丢，所以第一批从 l500 起）', logCalls[0].args.lines[0].text);
  check(logCalls[9].args.lines[199].text === 'l2499', '最新的那条一定发得出去', logCalls[9].args.lines[199].text);
  check(logCalls[0].args.droppedByChannel && logCalls[0].args.droppedByChannel['ui:sys'] === 500,
    '队列丢掉的那 500 条**按通道记了账**（log_tail 的 mayBeIncomplete 才会说真话）',
    JSON.stringify(logCalls[0].args.droppedByChannel));

  console.log('\n【MCP AI 调用记录与配置（S8）】');

  check(/CALL_LOG_FILE: &str = "ai-calls\.jsonl"/.test(mcpSrc), '调用记录写独立文件 ai-calls.jsonl');
  // 只看非注释的代码行：注释里写"与用户配置 config.json 严格隔离"正是我们想要的说明，
  // 要拦的是**代码里真的去碰它**。
  const mcpProdCode = mcpProd
    .split('\n')
    .filter((l) => !/^\s*(\/\/|\/\*|\*)/.test(l))
    .join('\n');
  // 注意不能写成 /config\.json/ —— 那会命中我们自己的 `ai-config.json`。
  // 真正要拦的是"独立的 config.json"（前面不是 - 或标识符字符）。
  check(!/(^|[^a-zA-Z0-9_-])config\.json/.test(mcpProdCode),
    'MCP 生产代码里不出现独立的 config.json（S8 的核心约束）');
  check(/fn rotate\(/.test(mcpSrc) && /rotate_keep/.test(mcpSrc), '记录文件按大小轮转且保留份数有界');
  check(/READ_TAIL_BYTES/.test(mcpSrc), '查询只读文件尾部窗口（不把整个文件读进内存）');
  check(/#\[serde\(rename_all = "camelCase"\)\]/.test(mcpSrc),
    '记录设置用 camelCase（与工具入参一致）');
  check(/#\[serde\(rename = "maxFileMiB"\)\]/.test(mcpSrc),
    'maxFileMiB 显式重命名（serde 的 camelCase 会写成 maxFileMib，导致"写出去的名字读不回来"）');
  check(/fn fit\(/.test(mcpSrc) && /_truncated/.test(mcpSrc), '超长入参截断并留标记');
  check(/include_results: false/.test(mcpSrc), '默认不记返回值（可能很大或含敏感内容）');

  // 记录器的挂载点：每一次工具调用（含协议级失败）
  check(/core\.calllog\.record\(/.test(mcpSrc), '工具调用漏斗里调用了记录');
  check(/\(missing-name\)/.test(mcpSrc), '连"缺少 name"这种协议级失败也要记');
  check(/let effects = result_val/.test(mcpSrc), '把 ui_set 的 effects 单独提出来（事后能查 AI 改了什么）');
  check(/fn handle_raw_with_session/.test(mcpSrc), '协议层带会话 id（记录要能查明是谁调的）');
  check(/handle_raw_(with_session|guarded)\(core, &text, &sid\)/.test(mcpSrc), '传输层把真实 sessionId 传下去');
  check(/fn apply_config_patch_with\(/.test(mcpSrc), '写盘动作可注入（单测不碰用户真实配置）');
  check(/不接受通过工具修改 token/.test(mcpSrc), '工具不能改 token（必须走界面重置）');
  check(/只允许监听回环地址/.test(mcpSrc), '不允许通过工具把服务器暴露到局域网');
  check(/need_restart/.test(mcpSrc) && /重新启用 MCP 服务器/.test(mcpSrc),
    '改 server.* 只保存不重启（否则会掐断正在回话的这次调用）');
  check(/tokenMasked/.test(mcpSrc) && /config_summary/.test(mcpSrc),
    '配置摘要里 token 只回打码值');

  ['mcp_calls', 'mcp_stats', 'mcp_config_get', 'mcp_config_set'].forEach((t) => {
    check(new RegExp('"name": "' + t + '"').test(mcpSrc), '工具已定义 ' + t);
  });
  check(/"callLog": self\.calllog\.stats\(\)/.test(mcpSrc), '状态里带调用记录概览（界面/工具都能看）');

  // 配置文件的名字必须与"用户配置"彻底分开
  check(/pub struct AiConfig/.test(mcpSrc) && /pub call_log/.test(mcpSrc), 'AI 配置含 callLog 段');
  check(/serde\(default, rename = "callLog"\)/.test(mcpSrc),
    'callLog 段缺省可升级（老 ai-config.json 不会因为少字段而失效）');

  console.log('\n【MCP 全量控件工具（S6）】');

  // 前后端契约：前端上报注册表
  check(/fn mcp_report_registry\(/.test(mcpSrc) && /mcp::mcp_report_registry,/.test(mainRs),
    '后端有并注册了 mcp_report_registry');
  check(/invoke\('mcp_report_registry'/.test(html), '前端会调用上报');
  check(/function mcpReportRegistry\(/.test(html) && /_mcpRegistryReported/.test(html),
    '上报带签名去重（面板渲染会反复重建注册表，不能每次都发）');
  check(/_mcpReportTimer\) return/.test(html) && /\}, 300\)/.test(html), '上报 300ms 合并');
  check(/mcpBuildRegistry\(\);\s*mcpReportRegistry\(\)/.test(html),
    '重建注册表后紧接着上报');
  check(/mcpEnsureRegistry\(true\)/.test(html), '启动时强制采集并上报一次');
  check(/function mcpEnumValuesFor\(/.test(html) && /options: mcpEnumValuesFor\(e\)/.test(html),
    '下拉的可选值随注册表一起上报（AI 才不用猜）');

  // 后端：命名 / schema / 上限 / 门控
  check(/pub fn tool_name_for\(/.test(mcpSrc) && /"ctl_"/.test(mcpSrc),
    '控件工具名以 ctl_ 开头（客户端不允许工具名带点号）');
  check(/MAX_TOOL_NAME_LEN: usize = 64/.test(mcpSrc) && /NAME_BUDGET/.test(mcpSrc),
    '工具名有 64 字符上限并留出加序号的余量');
  check(/while used\.contains\(&n\)/.test(mcpSrc), '清洗后撞名要加序号保证唯一');
  check(/pub fn schema_for\(/.test(mcpSrc) && /"enum": options/.test(mcpSrc),
    '入参 schema 按控件类型派生（下拉给 enum）');
  check(/pub const MAX_CTL_TOOLS: usize = 400/.test(mcpSrc),
    '生成数量有上限（工具列表要进模型上下文，不能无限）');
  check(/pub fn exposed_tools\(/.test(mcpSrc), '有统一的 exposed_tools（三处口径一致）');
  check(/let all = exposed_tools\(core\)/.test(mcpSrc), 'tools/list 用 exposed_tools');
  check(/n if n\.starts_with\("ctl_"\)/.test(mcpSrc), 'ctl_* 调用解析回控件路径走同一条界面桥');
  check(/path_for_tool\(n\)/.test(mcpSrc) && /界面可能已经变了/.test(mcpSrc),
    '未知控件工具要给可执行的下一步');
  // Rust 里字段是 snake_case、默认 false；JSON 表面（rename_all=camelCase）才是 autoControlTools
  check(/auto_control_tools: false/.test(mcpSrc) && /autoControlTools/.test(mcpSrc),
    '全量控件工具默认关闭（§5.6 D2 的取舍）');
  check(/未知面板名/.test(mcpSrc), '命名空间打错字要报错（否则"工具全没了"却查不出原因）');

  // ui_get_state
  check(/"name": "ui_get_state"/.test(mcpSrc), '有 ui_get_state 工具');
  check(/op === 'getState'/.test(html) && /collectConfig\(\)/.test(html),
    'ui_get_state 复用 collectConfig（与持久化同一份真源）');
  check(/sec === 'serial' \|\| sec === 'wsl'/.test(html), 'section 能按面板切出子树');

  // 行为：签名去重与 enum 采集
  const repCalls = [];
  const repTimers = [];
  const regEl = {
    kind: 'select', el: null,
  };
  const sbRep = {
    console,
    invoke(cmd, args) { repCalls.push({ cmd: cmd, args: args }); return Promise.resolve({}); },
    setTimeout(fn) { repTimers.push(fn); return repTimers.length; },
    _mcpRegistryReported: '', _mcpReportTimer: null,
    MCP_REGISTRY_LIST: [],
  };
  vm.createContext(sbRep);
  // 造两个假条目：一个下拉（有选项）、一个按钮
  const optEl = {
    _opts: [
      { getAttribute: (k) => (k === 'data-val' ? 'COM1' : null) },
      { getAttribute: (k) => (k === 'data-val' ? 'COM3' : null) },
    ],
    querySelectorAll(sel) { return sel === '.sel-opt' ? this._opts : []; },
  };
  sbRep.MCP_REGISTRY_LIST = [
    { path: 'serial.conn.portSelect', kind: 'select', label: '端口', panel: 'serial', group: 'conn',
      el: optEl, enabled: () => true, disabledReason: () => null },
    { path: 'serial.toolbar.btnSend', kind: 'button', label: '发送', panel: 'serial', group: 'toolbar',
      el: null, enabled: () => false, disabledReason: () => '串口未连接' },
  ];
  vm.runInContext([
    extractFunction('mcpEnumValuesFor'),
    extractFunction('mcpReportRegistry'),
  ].join('\n'), sbRep);

  sbRep.mcpReportRegistry();
  check(repCalls.length === 0, '上报也走合并窗口（不立刻发）');
  repTimers[0]();
  check(repCalls.length === 1 && repCalls[0].cmd === 'mcp_report_registry', '合并到点后发一次');
  const sent = repCalls[0].args.entries;
  check(sent.length === 2, '两条都上报', sent.length);
  check(JSON.stringify(sent[0].options) === '["COM1","COM3"]',
    '下拉选项被采成 enum', JSON.stringify(sent[0].options));
  check(sent[1].enabled === false && sent[1].disabledReason === '串口未连接',
    '不可用状态与原因一起上报（AI 才不会盲试）');
  check(sent[1].options.length === 0, '非下拉控件不带 options');

  // 同样内容再报一次：应被签名挡掉
  repTimers.length = 0;
  sbRep.mcpReportRegistry();
  repTimers[0]();
  check(repCalls.length === 1, '内容没变就不重复上报（省 IPC）');

  // 内容变了要重报
  sbRep.MCP_REGISTRY_LIST[1].enabled = () => true;
  repTimers.length = 0;
  sbRep.mcpReportRegistry();
  repTimers[0]();
  check(repCalls.length === 2, '可用状态变了要重报（工具列表会跟着变）');

  console.log('\n【MCP 运行期错误 → 错误上报（S11）】');

  // 以前 MCP 出问题只写本地日志，用户报障时我们既看不到、也不知道发生过多少次。
  // 现在接进程序既有的 report_error（LogHub + 本地日志 + Sentry + 自建服务/SQLite）。
  check(/pub mod report;/.test(mcpSrc), '有 report 模块');
  check(/fn report\(kind: &str, detail: &str\)/.test(mcpSrc) && /crate::report_error\(/.test(mcpSrc),
    'MCP 错误走的是程序既有的 report_error（换新通道就是两套上报，迟早分叉）');
  check(/fn report_with\(/.test(mcpSrc), '上报入口可注入（单测不碰网络/文件）');
  check(/DEDUP_WINDOW_SECS: u64 = 300/.test(mcpSrc) && /fn should_report\(/.test(mcpSrc),
    '同类错误 5 分钟内只上报一次（服务端去重是最后一道闸，不能靠它兜客户端刷屏）');
  check(/MAX_TRACKED: usize = 64/.test(mcpSrc), '去重表有上限（错误消息带变量时不会无限增长）');
  check(/fn sanitize\(/ && /token=\*\*\*\*/.test(mcpSrc), '上报前把 token=… 打码');
  check(/fn remember_secret\(/ && /report::remember_secret\(&token\)/.test(mcpSrc),
    '启动时把当前令牌登记为敏感串（连裸 token 也不会漏进错误库）');
  check(/fn panic_message\(/ && /fn guard</.test(mcpSrc), '有 panic 兜底工具函数');
  // 关键：文档一直写着"分派边界有 catch_unwind 兜底"，但 2026-09 核对时**全 crate 都没有**。
  // 现在真的有了，断言把它钉住，别让文档再次变成空话。
  check(/std::panic::catch_unwind\(f\)/.test(mcpSrc), 'catch_unwind 真的存在（不是只写在文档里）');
  check(/pub async fn handle_raw_guarded\(/.test(mcpSrc)
    && /futures::FutureExt::catch_unwind\(fut\)/.test(mcpSrc),
    '分派入口有 panic 兜底：panic → JSON-RPC 错误 + 上报，而不是把连接静默打死');
  {
    // 传输层有**两条**入口（/messages 与 POST /mcp），两个都必须走带兜底的那个 ——
    // 只守一处的话，"新加的入口忘了套 catch_unwind"会静默退化（panic 打死连接、无上报）
    const guardedCalls = (mcpSrc.match(/handle_raw_guarded\(core, &text, &sid\)/g) || []).length;
    check(guardedCalls === 2,
      '两个传输都走带 panic 兜底的入口（/messages 与 POST /mcp，一个都不能漏）', guardedCalls);
  }
  check(/E_INTERNAL, format!\("服务器内部错误（已上报）/.test(mcpSrc),
    'panic 转成的错误里告诉调用方"已上报"（否则用户不知道该不该反馈）');
  // 会话回收：客户端断开必须**立刻**回收，不能干等 30 分钟空闲超时 ——
  // 否则客户端重启/重连 4 次就把 MAX_SESSIONS 占满，之后所有连接吃 429
  // （官方 Python SDK 一致性检查在真机上抓到的真问题，见 §17 最新记录）
  check(/struct SseBody/.test(mcpSrc) && /impl Drop for SseBody/.test(mcpSrc),
    'SSE 响应体带 Drop 守卫：流被丢弃（= 客户端断开）时回收会话');
  check(/fn sse_response\([\s\S]{0,140}?core: Arc<McpCore>[\s\S]{0,80}?sid: String/.test(mcpSrc),
    'sse_response 拿得到 core 与 sid（否则守卫无从回收）');
  check(/sse_response\(core\.clone\(\), sid\.to_string\(\), rx, keep_session_on_drop\)/.test(mcpSrc),
    '调用点把 keep_session 也传进去了（GET /mcp 的流断开不能删会话）');
  check(/fn session_is_reclaimed_as_soon_as_the_client_disconnects/.test(mcpSrc),
    '有"连断 6 次、每次都要立刻回收"的回归测试');

  // 用户可读的工具参考文档必须与源码同步：doc/MCP_TOOLS.md 里得列出**全部**内置工具名。
  // （文档由 .walkthrough/gen_mcp_tools_doc.js 从 protocol.rs 生成，这里只防"加了工具忘了重跑"）
  {
    const toolsDoc = fs.readFileSync(path.join(root, 'doc', 'MCP_TOOLS.md'), 'utf8');
    const mcpDoc = fs.readFileSync(path.join(root, 'doc', 'MCP.md'), 'utf8');
    // 「看着重复的入口」必须有一张对照表，否则用户/模型会挨个试（用户 2026-09 问过"有没有重复的工具"）
    check(/同一份数据的多条入口/.test(mcpDoc)
      && /ble_list_devices`\s*·\s*`ui_get_state\{section:"bleDevices"\}/.test(mcpDoc)
      && /ui_click\{path\}`\s*\*\*≡\*\*\s*`ui_set\{path, value:true\}/.test(mcpDoc),
      'doc/MCP.md 有「同一份数据的多条入口」对照表（扫描结果两条路、ui_click ≡ ui_set 都写明）');
    const srcTools = [...new Set(
      // 用带捕获组的 matchAll 一次拿干净；上一版先 match 再 exec，每次都抓到 "name" 这个键名
      // 只扫 tool_defs() 函数体（到第一个 "    ]" 为止）。上一版扫到 limits_json()，
      // 把中间的 call_tool 函数体也包含进来了 —— 那里的 {"name": "port"} 会被误当成工具名。
      [...mcpSrc.slice(mcpSrc.indexOf('pub fn tool_defs()'),
                       mcpSrc.indexOf('\n    ]', mcpSrc.indexOf('pub fn tool_defs()')))
        .matchAll(/"name":\s*"([a-z][a-z0-9_]*)"/g)].map((m) => m[1])
    )];
    check(srcTools.length === 54, '源码里是 54 个内置工具（19 通用 + 16 串口语义 + 13 蓝牙语义 + 6 ADB 语义）', srcTools.length);
    const missing = srcTools.filter((n) => toolsDoc.indexOf('#### `' + n + '`') < 0);
    check(missing.length === 0, '工具参考文档 doc/MCP_TOOLS.md 列出了全部内置工具', '缺：' + missing.join(','));
    check((toolsDoc.match(/^#### `/gm) || []).length === srcTools.length,
      '文档里的工具小节数 == 工具数（没有多余/重复）');
    check(/POST \/mcp/.test(toolsDoc) && /Streamable HTTP/.test(toolsDoc) && /遗留 SSE/.test(toolsDoc)
      && /-32602/.test(toolsDoc),
      '文档写清了**两种**传输（Streamable HTTP 的 /mcp + 遗留 SSE）与错误码语义');
    // 用户文档同样要跟上：只写 SSE 会让人以为新版客户端连不上是必然的
    check(/Streamable HTTP/.test(mcpDoc) && /--transport http/.test(mcpDoc) && /\/mcp\?token=/.test(mcpDoc),
      'doc/MCP.md 也写了 Streamable HTTP 的配置与安装器的 --transport http');

    // ---- 跨边界：**后端会发的每个 op/action，前端都必须有分支** ----
    // 这类不一致最阴：后端发出去了、前端回一句"未知的 serial 操作"，工具就静默失败，
    // 而两边各自的单测都是绿的（各自测自己那一半）。
    const uiOps = [...new Set([...mcpProd.matchAll(/core\.ui_call\("([a-zA-Z]+)"/g)].map((m) => m[1]))];
    check(uiOps.length >= 5, '扫到了后端的 ui 操作（不是空扫）', uiOps.join(','));
    uiOps.forEach((op) => {
      check(html.includes("op === '" + op + "'"), '前端实现了后端会发的 ui 操作「' + op + '」');
    });
    const serialActions = [...new Set([
      ...[...mcpProd.matchAll(/\{ "action": "([a-zA-Z]+)"/g)].map((m) => m[1]),
      ...[...mcpProd.matchAll(/serial_call\(core, "([a-zA-Z]+)"/g)].map((m) => m[1]),
    ])];
    check(serialActions.length >= 6, '扫到了后端的 serial 动作（不是空扫）', serialActions.join(','));
    serialActions.forEach((a) => {
      check(html.includes("action === '" + a + "'"), '前端实现了后端会发的 serial 动作「' + a + '」');
    });

    // ---- 文本摘要不能把数据藏起来（用户就是被这个误导的）----
    check(/fn summarize_for_text/.test(mcpProd) && /fn render_brief/.test(mcpProd)
      && !/Value::Array\(a\) => format!\("\{\} 项", a\.len\(\)\)/.test(mcpProd),
      '文本摘要会真的展开数组内容（曾经只写「N 项」，`serial_list_ports` 的端口名就此消失）');
    check(/TEXT_SUMMARY_MAX_CHARS/.test(mcpProd), '文本摘要仍有长度上限（它是重复信息，不能撑爆上下文）');

    // ---- Agent 调用效率：三处"让它第一次就做对 / 别白等"的机制 ----
    // （必须放在 mcpProd/mcpSrc 定义之后 —— 上面那处曾把它们引在定义前，直接 ReferenceError 崩掉。）
    check(/pub const SERVER_INSTRUCTIONS/.test(mcpProd) && /"instructions": SERVER_INSTRUCTIONS/.test(mcpProd),
      'initialize 下发工作指引（Agent 靠它一次做对，而不是靠失败去猜）');
    check(/fn no_serial_port_hint\(/.test(mcpProd)
      && /"serial_open" => \{[\s\S]{0,900}?if !pane_is_wsl\(args\) \{[\s\S]{0,300}?no_serial_port_hint/
        .test(mcpSrc),
      '没有串口设备时 serial_open 立刻失败（不去白等 6 秒），且这个检查**只在非 WSL 分栏**做');
    check(/"id": req_id/.test(mcpProd) && !/"id": serde_json::Value::Null/.test(mcpProd),
      '限流回包带上本次请求的 id（用 null 的话客户端配不上号、那次调用会挂到超时）');

    // ---- 只读（沙箱）模式：AI 能自由探索，但一个字都改不到用户的东西 ----
    check(/pub const E_POLICY_DENIED: i64 = -32007;/.test(mcpProd), '被策略拒绝有独立错误码 -32007');
    check(/pub const WRITE_TOOLS: &\[&str\] = &\[/.test(mcpProd) && /fn is_write_call\(/.test(mcpProd),
      '写操作有唯一定义（WRITE_TOOLS + is_write_call）');
    check(/pub async fn call_tool\([\s\S]{0,900}?core\.read_only\(\) && is_write_call\(name, args\)/.test(mcpProd),
      '只读模式在 call_tool **最前面**拦截（不是改完再回滚）');
    check(/pub fn read_only\(&self\)/.test(mcpProd) && /"readOnly": cfg\.expose\.read_only/.test(mcpProd),
      'mcp_status 里带 readOnly（Agent 必须先看它，才不会一路撞墙）');
    check(/read_only: bool/.test(mcpProd) && /read_only: false/.test(mcpProd),
      'expose.readOnly 默认关（默认拒绝一切写会让「开箱即用」变成「怎么都改不动」）');

    // 界面开关：只读模式下 AI 连 mcp_config_set 都会被拒（故意的），所以**关它的唯一入口是界面**
    check(/id="mcpReadOnlyBtn"[^>]*onclick="mcpToggleReadOnly\(\)"/.test(html),
      '弹窗里有只读模式开关（否则打开后 AI 关不掉、用户也只能手改配置文件）');
    check(/function mcpToggleReadOnly\(\)[\s\S]{0,400}?invoke\('mcp_set_read_only'/.test(html),
      '开关调用 mcp_set_read_only');
    check(/ro\.textContent = '只读模式';/.test(html)
      && /on \? '只读模式：开 —— AI 只能看/.test(html) && /'只读模式：关 —— /.test(html),
      '按钮文案**固定**「只读模式」，开关状态只写在悬停说明里（用户 2026-09-16 要求）');
    // 禁用态**只由在途标志决定**，且要在 render 里解禁：写死 `btn.disabled = true` 而没人放回来，
    // 就是"只读模式开了之后无法关闭"（那颗按钮是关它的唯一入口）。行为断言在上面。
    check(/var _mcpReadOnlyBusy = false;/.test(html) && /ro\.disabled = !!_mcpReadOnlyBusy/.test(html),
      '只读开关的禁用态只认自己的在途标志，并在状态回来时解禁');
    check(/function mcpToggleReadOnly\(\) \{\s*\n\s*if \(_mcpReadOnlyBusy\) return;/.test(html),
      '在途时再点直接忽略（不靠 DOM 的 disabled 兜底）');

    // 文档的「读/写」列必须与 Rust 的 WRITE_TOOLS 一致（那列以前是手写的，没人核过）
    const genMeta = fs.readFileSync(path.join(root, '.walkthrough', 'gen_mcp_tools_doc.js'), 'utf8');
    const rustWrites = [...(/pub const WRITE_TOOLS: &\[&str\] = &\[([\s\S]*?)\];/.exec(mcpProd) || ['', ''])[1]
      .matchAll(/"([a-z_]+)"/g)].map((m) => m[1]).sort();
    // 「写⚠️」也算写（⚠️ 只是给读者的危险动作提示，不改变读写分类）
    const docWrites = [...genMeta.matchAll(/^\s{2}([a-z_]+): \['写/gm)].map((m) => m[1]).sort();
    check(rustWrites.length >= 10, '扫到了 Rust 的写工具表（不是空扫）', rustWrites.join(','));
    check(JSON.stringify(rustWrites.filter((n) => n !== 'serial_quick_cmd'))
        === JSON.stringify(docWrites.filter((n) => n !== 'serial_quick_cmd')),
      '文档「读/写」列与 Rust 的 WRITE_TOOLS 一致',
      'Rust=' + rustWrites.join(',') + ' / 文档=' + docWrites.join(','));
    check(/if name == "serial_quick_cmd"[\s\S]{0,120}?args\.get\("index"\)\.is_some\(\)/.test(mcpProd),
      'serial_quick_cmd 按**调用**判定（不带 index 是只读列举，带 index 才是真的发出去）');

    // 一页速查表里的「读/写」列：`写⚠️` 必须也渲染成写
    // （原先只认 rw === '写'，带 ⚠️ 的危险写被标成了「读」）
    const dangerNames = [...(/pub const DANGER_TOOLS: &\[\(&str, &str\)\] = &\[([\s\S]*?)\n\];/.exec(mcpProd) || ['', ''])[1]
      .matchAll(/"([a-z_]+)"/g)].map((m) => m[1]);
    check(dangerNames.length >= 2, '扫到了危险动作表（不是空扫）', dangerNames.join(','));
    const mislabeled = dangerNames.filter((n) => {
      const row = new RegExp('^\\| \\[`' + n + '`\\]\\(#[a-z0-9-]+\\) \\| ([^|]*)\\|', 'm').exec(toolsDoc);
      return !row || row[1].indexOf('写') < 0;
    });
    check(mislabeled.length === 0,
      '危险工具（会对外广播等）在一页速查表里必须标成「写」（标成读会让人以为它没副作用）',
      '标错：' + mislabeled.join(','));
    const summaryOnly = toolsDoc.slice(0, toolsDoc.indexOf('## 4.'));
    check(summaryOnly.indexOf('**写** ⚠️') >= 0, '危险工具在速查表里带 ⚠️ 标记');

    // ---- 「报得出来的开关，就必须设得了」----
    // 真机发现过的不对称：serial_get_state 报了 advOpen（更多设置栏展开），但 serial_set_display
    // 的字段名单里没有它 → 设它会回「至少要给一个：…」（连提示都没提它）。这类漏项以前只能靠人眼比对。
    const toggleKeys = [...(/var MCP_SERIAL_TOGGLES = \{([\s\S]*?)\n\};/.exec(html) || ['', ''])[1]
      .matchAll(/([a-zA-Z]+):\s*'/g)].map((m) => m[1]);
    const setDisplayList = (/for k in \[([\s\S]{0,400}?)\]\s*\{[\s\S]{0,200}?"serial_set_display"/.exec(mcpProd)
      || /"serial_set_display" => \{[\s\S]{0,400}?for k in \[([\s\S]{0,400}?)\]/.exec(mcpProd) || ['', ''])[1];
    check(toggleKeys.length >= 6, '扫到了前端的开关表（不是空扫）', toggleKeys.join(','));
    const missingToggles = toggleKeys.filter((k) => !new RegExp('"' + k + '"').test(setDisplayList));
    check(missingToggles.length === 0,
      'serial_get_state 报出来的每个开关，serial_set_display 都能设（否则"看得到改不了"）',
      '少：' + missingToggles.join(',') + ' / set_display 名单=' + setDisplayList.replace(/\s+/g, ' ').trim());
  }

  // 每个运行期错误点都要真的调用上报（漏一个就是一个盲区）
  const reportSites = [
    ['start_failed', 'MCP 起不来（端口被占是最常见的用户故障）'],
    ['start_timeout', '绑定超时'],
    ['config_save_failed', 'ai-config.json 写盘失败'],
    ['endpoint_write_failed', '端点发现文件写盘失败'],
    ['accept_failed', 'accept 循环出错'],
    ['unauthorized', 'token 不匹配（客户端配置过期）'],
    ['sse_endpoint_queue_full', '会话队列刚建就满'],
    ['session_slow_consumer_dropped', '慢消费者被断开'],
    ['rate_limited', '被限流'],
    ['ui_bridge_timeout', '前端 5 秒没回执'],
    ['calllog_write_failed', '调用记录写不进去'],
    ['dispatch_panic', '请求处理 panic'],
    ['registry_entry_invalid', '控件注册项解析失败（前后端结构漂移）'],
  ];
  reportSites.forEach(([kind, why]) => {
    check(new RegExp('report(::report)?\\(\\s*"' + kind + '"').test(mcpSrc)
      || new RegExp('"' + kind + '"').test(mcpSrc),
      '上报点存在：' + kind + '（' + why + '）');
  });
  check(/report::report\(\s*"accept_failed", &e\.to_string\(\)\)/.test(mcpSrc)
    && /report::report\(\s*"unauthorized"/.test(mcpSrc),
    'accept 失败与鉴权失败都带上了具体信息');
  // 上报线程必须真的被初始化，否则所有 report 都进黑洞
  check(/init_error_reporter\(\);/.test(mainRs), 'main.rs 里初始化了上报线程（否则上报全进黑洞）');
  check(/"errorReports": \{/.test(mcpSrc) && /"deduped": report::stats\(\)\.1/.test(mcpSrc),
    '状态里能看到报了多少条、被去重挡了多少次');

  console.log('\n【MCP 加固（S10：状态端点 / 工具变更通知 / 安装包约束）】');

  // ---- /status：必须验 token，且回显里绝不含 token 与完整 URL ----
  check(/\(Method::GET, "\/status"\)/.test(mcpSrc), '有 /status 详情端点');
  check(/"\/status"[\s\S]{0,320}?constant_time_eq\(&given, &core\.token\(\)\)/.test(mcpSrc),
    '/status 先验 token 才回详情（未授权只回 401）');
  check(/if !constant_time_eq\(&given, &core\.token\(\)\) \{[\s\S]{0,140}?unauthorized\(&core, "\/status"\)[\s\S]{0,140}?status_json_public\(\)/
    .test(mcpSrc), '/status 的未授权分支与授权分支分得很清楚');
  check(/pub fn status_json_public\(/.test(mcpSrc), '有「对外可见」的状态序列化函数');
  // 两个带 token 的 URL 都要摘掉：**新增传输时最容易漏的就是这里** ——
  // 只处理 url 的话，streamableUrl 会把完整 token 从 /status 与 mcp_status 一起漏出去
  check(/\[\(\"url\", \"urlMasked\"\), \(\"streamableUrl\", \"streamableUrlMasked\"\)\]/.test(mcpSrc)
    && /o\.remove\(full\)/.test(mcpSrc),
    '对外状态里两条完整 URL 都被换成打码版（url → urlMasked、streamableUrl → streamableUrlMasked）');
  check(/o\.remove\("token"\)/.test(mcpSrc), '对外状态里 token 被摘掉');
  check(/pub fn mask_url\(url: &str\) -> String/.test(mcpSrc), 'mask_url 在配置模块里（与写盘口径一致）');
  // /healthz 仍然只回 {"ok":true}（唯一免鉴权端点不能变成信息泄露点）
  check(/\(Method::GET, "\/healthz"\) => json_resp\(StatusCode::OK, serde_json::json!\(\{ "ok": true \}\)\)/.test(mcpSrc),
    '/healthz 仍只回 {"ok":true}（未因新增 /status 而放宽）');

  // ---- 工具名集合变化 → 主动广播 notifications/tools/list_changed ----
  check(/pub fn replace_and_diff\(/.test(mcpSrc), '注册表能算出「工具名集合是否变了」');
  check(/let \(n, tools_changed\) = core\.registry\.replace_and_diff\(parsed\)/.test(mcpSrc),
    '上报注册表时拿到 tools_changed');
  check(/if tools_changed && core\.running\.load\(Ordering::Relaxed\)/.test(mcpSrc),
    '只在服务器运行中且真的变了才通知（不打扰客户端）');
  check(/"method": "notifications\/tools\/list_changed"/.test(mcpSrc),
    '发的是规范里的 notifications/tools/list_changed（没有 id 的通知报文）');
  check(/transport::broadcast\(/.test(mcpSrc), '通知走 broadcast（非阻塞，不给任何人添堵）');
  check(/"toolsChanged": tools_changed/.test(mcpSrc), '返回值里也带上 toolsChanged（界面/测试可断言）');
  check(/notified/.test(mcpSrc), '广播了几个会话是可见的（便于排查"客户端没刷新"）');

  // ---- 启停幂等：停机标志只能有一个复位点，且必须在绑端口之前 ----
  check(/pub async fn serve\([\s\S]{0,900}?core\.shutdown\.store\(false, Ordering::Relaxed\)[\s\S]{0,200}?transport::bind\(/
    .test(mcpSrc), 'serve() 在绑端口前清掉停机标志（否则重启会"启动成功但第一圈就退出"）');
  check((mcpProdCode.match(/shutdown\.store\(false/g) || []).length === 1,
    '停机标志只有 serve() 一个复位点（两处口径会漂移）',
    (mcpProdCode.match(/shutdown\.store\(false/g) || []).length);
  check(/fn start_stop_is_idempotent_over_many_cycles/.test(mcpSrc),
    '有「启停 50 次幂等」的真机单测（S10 的验收门）');
  check(/for i in 0\.\.50/.test(mcpSrc) && /第 \{\} 次停止后端口/.test(mcpSrc),
    '单测真的跑 50 圈并逐圈检查端口释放');

  // ---- npm 包只是「客户端配置安装器」，不能偷偷装东西 ----
  const npmPkg = JSON.parse(fs.readFileSync(path.join(root, 'npm', 'seahi-serial-mcp', 'package.json'), 'utf8'));
  check(npmPkg.bin && npmPkg.bin['seahi-serial-mcp'] === 'cli.js', 'npm 包有 bin 入口');
  check(npmPkg.version === '0.1.0', 'npm 包版本独立于应用版本', npmPkg.version);
  check(!npmPkg.dependencies && !npmPkg.optionalDependencies && !npmPkg.peerDependencies,
    'npm 包零依赖（不下载任何东西）');
  check(!npmPkg.scripts || !npmPkg.scripts.install && !npmPkg.scripts.postinstall,
    'npm 包没有 install / postinstall 钩子（安装即改配置是不可接受的）');
  check(Array.isArray(npmPkg.os) && npmPkg.os.indexOf('win32') >= 0, 'npm 包声明仅 Windows');
  check((npmPkg.files || []).indexOf('cli.js') >= 0, 'npm 包只发布必要文件');
  const npmCli = fs.readFileSync(path.join(root, 'npm', 'seahi-serial-mcp', 'cli.js'), 'utf8');
  check(/--dry-run/.test(npmCli), '安装器支持 --dry-run 预览');
  check(/mcp-endpoint\.json/.test(npmCli), '安装器读应用的端点文件自动探测');
  check(/\.seahi-bak/.test(npmCli), '改客户端配置前先备份');
  check(!/child_process|execSync|spawnSync/.test(npmCli),
    '安装器不调用任何子进程（只读写 JSON 配置）');
  check(/function installFor/.test(npmCli) && /function uninstallFor/.test(npmCli),
    '有 install / uninstall 两条路径');

  console.log('\n【MCP 串口语义工具（S12：选口 / 波特率 / 开监控 / 发数据…）】');

  // ---- 源码：13 个工具齐全，且"开监控"必须确认状态而不是点完就返回 ----
  const serialTools = ['serial_get_state', 'serial_select_port', 'serial_set_baud', 'serial_set_frame',
    'serial_set_lines', 'serial_set_display', 'serial_open', 'serial_close', 'serial_send',
    'serial_clear', 'serial_get_history', 'serial_quick_cmd', 'serial_get_output'];
  serialTools.forEach((n) => {
    check(new RegExp('"name": "' + n + '"').test(mcpSrc), '串口语义工具已定义 ' + n);
  });
  check(/async fn serial_set_connected\(/.test(mcpSrc) && /tokio::time::sleep\(std::time::Duration::from_millis\(150\)\)/.test(mcpSrc),
    'serial_open/close 会轮询确认状态（点完不代表连上）');
  check(/E_DEVICE_NOT_READY,[\s\S]{0,200}?常见原因：端口被占用/.test(mcpSrc),
    '连接失败给出可操作的原因，并用 -32006（→ isError:true 而不是 JSON-RPC 错误）');
  check(/async fn serial_apply\(/.test(mcpSrc) && /core\.ui_call\("serial", payload\)/.test(mcpSrc),
    '串口工具最终仍走前端 ui_call("serial")（不是后端另开一条控制路径）');
  check(/action === 'apply'/.test(html) && /mcpWriteEl\(el, spec\[1\], value\)/.test(html),
    '前端 apply 用 mcpWriteEl（与 ui_set 同一个写值函数）');
  check(/for \(var i = 0; i < items.length; i\+\+\)/.test(html) && /tel\.click\(\)/.test(html),
    '开关类走 el.click()（复用 toggleIbtn 等既有 handler）');

  // ---- 行为：把真实函数丢进 vm，用假 DOM 跑 ----
  {
    const sfx = (id, opts) => {
      opts = opts || {};
      const s = new Set(String(opts.class || '').split(/\s+/).filter(Boolean));
      const el = {
        id: id, tagName: String(opts.tag || 'div').toUpperCase(),
        attrs: Object.assign({}, opts.attrs || {}),
        value: opts.value === undefined ? '' : opts.value,
        textContent: opts.text || '',
        disabled: !!opts.disabled, _clicks: 0, _opts: opts.opts || [],
        getAttribute(k) { return this.attrs[k] === undefined ? null : this.attrs[k]; },
        setAttribute(k, v) { this.attrs[k] = v; },
        classList: { contains: (c) => s.has(c), add: (c) => s.add(c), remove: (c) => s.delete(c), toggle: (c) => (s.has(c) ? s.delete(c) : s.add(c)) },
        querySelectorAll(sel) { return sel === '.sel-opt' || sel === '.send-as-opt' ? this._opts : []; },
        dispatchEvent() { return true; },
        click() { this._clicks++; if (this.tagName === 'INPUT' && this.attrs.type === 'checkbox') this.checked = !this.checked; },
      };
      return el;
    };
    const opt = (val, text) => ({ getAttribute: (k) => (k === 'data-val' ? val : null), textContent: text || val, _clicks: 0, click() { this._clicks++; } });

    const els = {
      'main-portSelect': sfx('main-portSelect', { attrs: { 'data-val': 'COM1' }, opts: [opt('COM1'), opt('COM3')] }),
      'main-baudRate': sfx('main-baudRate', { tag: 'input', attrs: { type: 'number' }, value: '115200' }),
      'main-lineEnding': sfx('main-lineEnding', { attrs: { 'data-val': 'crlf' }, opts: [opt('crlf'), opt('lf'), opt('none')] }),
      'main-viewMode': sfx('main-viewMode', { attrs: { 'data-val': 'text' }, opts: [opt('text'), opt('hex')] }),
      'main-dataBits': sfx('main-dataBits', { attrs: { 'data-val': '8' }, opts: [opt('8'), opt('7')] }),
      'main-stopBits': sfx('main-stopBits', { attrs: { 'data-val': '1' }, opts: [opt('1'), opt('2')] }),
      'main-parity': sfx('main-parity', { attrs: { 'data-val': 'none' }, opts: [opt('none'), opt('odd')] }),
      'main-chkDTR': sfx('main-chkDTR', { tag: 'input', attrs: { type: 'checkbox' }, checked: false }),
      // 端口下拉的**选项**（就是 `portOptions` 读的那一份：真机上 Windows 是 COM 名、
      // WSL 是 /dev 路径；AI 选端口前先看它，而 serial_list_ports 只有 Windows 的那一份）
      'main-portDrop': sfx('main-portDrop', {
        opts: [opt('COM1', 'CH340 (COM1)'), opt('COM3', 'CP2102 (COM3)')],
      }),
      'main-chkRTS': sfx('main-chkRTS', { tag: 'input', attrs: { type: 'checkbox' }, checked: true }),
      'main-advRow': sfx('main-advRow'),
      'main-sendAsText': sfx('main-sendAsText', { text: '文本' }),
      'main-sendAsDrop': sfx('main-sendAsDrop', { opts: [opt('text', '文本'), opt('hex', 'HEX')] }),
      'main-btnScroll': sfx('main-btnScroll', { class: 'ibtn on' }),
      'main-btnLineNum': sfx('main-btnLineNum', { class: 'ibtn' }),
      'main-btnStart': sfx('main-btnStart', { tag: 'button' }),
      'main-btnSend': sfx('main-btnSend', { tag: 'button', disabled: true }),
      'main-sendInput': sfx('main-sendInput', { tag: 'input' }),
      'main-btnEcho': sfx('main-btnEcho', { class: 'ibtn' }),
    };
    const monitorMap = {
      main: { isConnected: false, portName: '', sendHistory: ['AT', 'AT+GMR'], quickCmds: [{ label: '查版本', value: 'AT+GMR' }, { label: '空', value: '' }], _textCount: 12, _textDataLen: 345 },
      'extra-1': { isConnected: true, portName: 'COM5', sendHistory: [], quickCmds: [], _textCount: 0, _textDataLen: 0 },
      'ble-mon': { isConnected: false, bleEmbedded: true, sendHistory: [], quickCmds: [] },
    };
    const calls = { qcmd: [], cleared: 0, refreshed: 0 };
    // 假 DOM 要模拟真实下拉的行为：点选项 → 应用自己的 setSel() 会把 data-val/sel-text 改掉。
    // 不接这一步，"写入后读回"就会失败（那是测试替身的缺口，不是被测代码的问题）。
    ['main-portSelect', 'main-lineEnding', 'main-viewMode', 'main-dataBits', 'main-stopBits', 'main-parity']
      .forEach((selId) => {
        const sel = els[selId];
        sel._opts.forEach((o) => {
          o.click = function () {
            this._clicks++;
            sel.attrs['data-val'] = this.getAttribute('data-val');
          };
        });
      });
    els['main-sendAsDrop']._opts.forEach((o) => {
      o.click = function () {
        this._clicks++;
        els['main-sendAsText'].textContent = this.getAttribute('data-val') === 'hex' ? 'HEX' : '文本';
      };
    });
    const sbSer = {
      console,
      document: { getElementById: (id) => els[id] || null },
      monitors: monitorMap,
      _mcpUiOrigin: 0,
      scheduleConfigSave() {},
      mcpNotifyState() {},
      clearLog() { calls.cleared++; },
      refreshPorts() { calls.refreshed++; },
      copyOutput() {},
      sendQcmdItem(mid, gid, idx) { calls.qcmd.push([mid, gid, idx]); },
      // 切页在别处已经专门测过（见上面的"写动作切页"那一段）；这里只要它存在，
      // 不然每个 write action 都会在这里 ReferenceError。
      mcpRevealPaneFor() { return false; },
    };
    vm.createContext(sbSer);
    vm.runInContext([
      'var _mcpUiOrigin = 0;',
      // 三个映射表是模块级 var（不在函数里），必须单独抠出来注入，否则沙箱里 undefined
      /var MCP_SERIAL_FIELDS = \{[\s\S]*?\n\};/.exec(html)[0],
      /var MCP_SERIAL_TOGGLES = \{[\s\S]*?\n\};/.exec(html)[0],
      // 写/读动作分类表（`mcpSerialOp` 靠它决定要不要切页）
      /var MCP_SERIAL_WRITE_ACTIONS = \{[\s\S]*?\n\};/.exec(html)[0],
      extractFunction('mcpPanelOfMid'), extractFunction('mcpSerialRevealForPane'),
      extractFunction('mcpSerialMissingPaneHint'),
      /var MCP_SERIAL_FUNCS = \{[\s\S]*?\n\};/.exec(html)[0],
      extractFunction('mcpReadEl'), extractFunction('mcpWriteEl'), extractFunction('_mcpDispatch'),
      extractFunction('_mcpFindOption'), extractFunction('mcpKindOf'),
      // collectConfigForMonitor 现在会读分栏宽度 → 沙箱也得有 qcmdSideWidth 和它的上下限常量
      /var QCMD_SIDE_DEFAULT[^\n]*/.exec(html)[0],
      extractFunction('qcmdSideWidth'),
      // quickList 现在带出每条的发送参数（顺序号/超时/期望/重试/跳转/HEX）→ 读法与它们的上下限常量
      /var QCMD_SEQ_MAX[\s\S]*?var QCMD_EXPECT_MAX = \d+;/.exec(html)[0],
      /var QCMD_GOTO_MAX[\s\S]*?var QCMD_GOTO_END = \[[^\]]*\];/.exec(html)[0],
      extractFunction('qcmdItemSeq'), extractFunction('qcmdItemTimeout'),
      extractFunction('qcmdItemExpect'), extractFunction('qcmdItemRetry'), extractFunction('qcmdItemHex'),
      extractFunction('qcmdGotoNorm'), extractFunction('qcmdItemOkGoto'), extractFunction('qcmdItemErrGoto'),
      // 快速指令现在是组：quickList/quickRun 靠 qcmdAllItems 摊平（组序 = 循环行走顺序）
      /var QCMD_GROUP_DEFAULT_NAME[^\n]*/.exec(html)[0],
      extractFunction('qcmdNewGroupId'), extractFunction('qcmdGroups'), extractFunction('qcmdGroupById'),
      extractFunction('qcmdGroupIndex'), extractFunction('qcmdAllItems'), extractFunction('qcmdGroupOn'),
      extractFunction('collectConfigForMonitor'),
      extractFunction('mcpSerialPanes'), extractFunction('mcpSerialResolvePane'),
      extractFunction('mcpSerialEl'), extractFunction('mcpSerialOptions'),
      extractFunction('mcpSerialState'), extractFunction('mcpSerialApply'), extractFunction('mcpSerialOp'),
      extractFunction('mcpSerialLogChannels'), extractFunction('mcpSerialPortOptions'),
      // `mcpSerialOp` 的 send 分支在"这次发送没进日志中心"（echo 关着 / 输出区还没渲染）时会
      // **补记一条 tx**。本节只验证"发出去的 op/参数"与"回执形状"，日志那条链路
      // （mcpLogPush → 批量回灌 → Rust LogHub）另有专门的断言守着；
      // 所以这里**打桩**，不把 `_mcpLogPending`/`mcpLogFlush`/`invoke` 那一串依赖拖进来。
      'var __aiLogCalls = [];',
      'function mcpLogPush(ch, lv, dir, text, bytes, src) { __aiLogCalls.push({ ch: ch, dir: dir, src: src, text: text }); }',
      'function outputTs() { return ""; }',
      // mcpSerialOp 的 quick* 分支会调这些面板函数。本节只验证"发出去的 op/参数"与"回执形状"，
      // 所以按最小语义打桩；**真实行为**（改真的落到模型上）由下面侧栏那一节用真函数 + 假 DOM 测，
      // 两节各管一半、不重复。
      'function qcmdItemElId(mid, gid, idx, s) { return mid + "-qcmdi-" + gid + "-" + idx + (s ? "-" + s : ""); }',
      'function qcmdLoopRefusal() { return null; }',
      'function qcmdLoopRunning(mid) { return !!(monitors[mid] && monitors[mid].qcmdLoop); }',
      'function qcmdLoopPlan(mid) { return qcmdAllItems(mid).filter(function (x) { return qcmdItemSeq(x.it) > 0; }); }',
      'function qcmdLoopSyncPlan() {}',
      'function stopQcmdLoop(mid) { if (monitors[mid]) monitors[mid].qcmdLoop = false; }',
      'function syncQcmdLoopBtn() {}',
      'function setQcmdLoop(mid, on) { if (monitors[mid]) monitors[mid].qcmdLoop = !!on; return !!on; }',
      'function qcmdItemAt(mid, gid, idx) { var g = qcmdGroupById(mid, gid); return (g && g.items[idx]) || null; }',
      'function qcmdResolveGroup(mid, ref) { var l = qcmdGroups(mid); ' +
        'if (typeof ref === "number") return l[ref] || null; ' +
        'for (var i = 0; i < l.length; i++) if (l[i].name === ref || l[i].id === ref) return l[i]; return null; }',
      'function qcmdResolveItem(mid, index) { var f = qcmdAllItems(mid); return f[index] || null; }',
      'function qcmdApplyItemPatch(mid, gid, idx, p) { var out = []; ' +
        'if (p.value !== undefined) out.push("value"); if (p.seq !== undefined) out.push("seq"); ' +
        'if (p.timeoutMs !== undefined || p.delayMs !== undefined) out.push("timeoutMs"); ' +
        'if (p.expect !== undefined) out.push("expect"); if (p.retry !== undefined) out.push("retry"); ' +
        'if (p.hex !== undefined) out.push("hex"); ' +
        'var it = qcmdItemAt(mid, gid, idx); if (it) { if (p.value !== undefined) it.value = String(p.value); ' +
        'if (p.seq !== undefined) it.seq = parseInt(p.seq, 10) || 0; ' +
        'if (p.timeoutMs !== undefined || p.delayMs !== undefined) it.timeout = parseInt(p.timeoutMs !== undefined ? p.timeoutMs : p.delayMs, 10); ' +
        'if (p.expect !== undefined) it.expect = String(p.expect); if (p.retry !== undefined) it.retry = parseInt(p.retry, 10); ' +
        'if (p.hex !== undefined) it.hex = !!p.hex; } ' +
        'return out; }',
      'function addQcmdItem(mid, gid) { var g = qcmdGroupById(mid, gid); if (g) g.items.push({ label: "", value: "", seq: 0, timeout: 3000, hex: false }); }',
      'function removeQcmdItem(mid, gid, idx) { var g = qcmdGroupById(mid, gid); if (g) g.items.splice(idx, 1); }',
      'function addQcmdGroup(mid) { qcmdGroups(mid).push({ id: qcmdNewGroupId(), name: "循环 " + (qcmdGroups(mid).length + 1), items: [{}] }); }',
      'function removeQcmdGroup(mid, gid) { var l = qcmdGroups(mid); var i = qcmdGroupIndex(mid, gid); if (i >= 0 && l.length > 1) l.splice(i, 1); }',
      'function renameQcmdGroup(mid, gid, name) { var g = qcmdGroupById(mid, gid); if (g) g.name = String(name); }',
      'function setQcmdGroupOn(mid, gid, on) { var g = qcmdGroupById(mid, gid); if (g) g.on = !!on; }',
      'function setQcmdGroupFold(mid, gid, on) { var g = qcmdGroupById(mid, gid); if (g) g.folded = !!on; return true; }',
      'function qcmdMoveGroup(mid, gid, to) { var l = qcmdGroups(mid); var i = qcmdGroupIndex(mid, gid); ' +
        'if (i < 0) return false; l.splice(to, 0, l.splice(i, 1)[0]); return true; }',
      'function scheduleConfigSave() {}', 'function scheduleQcmdFileSave() {}',
    ].join('\n'), sbSer);

    check(JSON.stringify(sbSer.mcpSerialPanes()) === '["main","extra-1"]',
      '分栏列表排除了蓝牙页内嵌的临时监视器', JSON.stringify(sbSer.mcpSerialPanes()));
    check(sbSer.mcpSerialResolvePane(undefined) === 'main', '省略 pane 默认 main');
    check(sbSer.mcpSerialResolvePane('extra-9') === null, '未知分栏返回 null（上层转成"没有这个分栏"）');

    const st = sbSer.mcpSerialOp({ action: 'state', pane: 'main' });
    check(st.ok && st.value.port === 'COM1' && st.value.baud === 115200, '状态读出端口与波特率（数字）',
      JSON.stringify({ port: st.value.port, baud: st.value.baud }));
    check(st.value.isConnected === false && st.value.outputLines === 12 && st.value.historyCount === 2,
      '状态带运行时信息：是否在监控 / 输出行数 / 历史条数');
    check(st.value.autoScroll === true && st.value.lineNum === false, '状态里的开关取自 on class');
    // 选端口前先看这个分栏能选什么 —— serial_list_ports 只列 Windows 的 COM 口，
    // 对 WSL 分栏是误导（usbipd bind 之后 Windows 侧本来就没有那个口）
    check(st.value.portOptions && st.value.portOptions.length === 2
      && st.value.portOptions[0].value === 'COM1' && st.value.portOptions[0].label === 'CH340 (COM1)'
      && st.value.portOptions[0].inUse === false,
      '状态里带出该分栏的 portOptions（与端口下拉读同一份 DOM，不另存状态）',
      JSON.stringify(st.value.portOptions));
    check(JSON.stringify(sbSer.mcpSerialPortOptions('wsl')) === '[]',
      '该分栏还没有端口下拉时回空数组（不抛错）—— 读状态这条链路不该被带崩');
    // 让 AI 知道"收发内容去哪读"：通道名由前端一处定义，serial_get_output 直接读它
    check(st.value.logChannels && st.value.logChannels.rx === 'serial:main:rx'
      && st.value.logChannels.tx === 'serial:main:tx',
      '状态里带出日志通道名（AI 不用猜 serial:<分栏>:rx 怎么拼）',
      JSON.stringify(st.value.logChannels));
    check(!/\(m\.isWsl \? 'wsl:' : 'serial:'\) \+ mid \+ \(type === 'send'/.test(html)
      && /mcpCh = type === 'send' \? chans\.tx : chans\.rx;/.test(html),
      '通道名规则只有一处定义（bufferPush 与 mcpSerialState 共用 mcpSerialLogChannels，不各写一遍）');

    const okPort = sbSer.mcpSerialOp({ action: 'apply', items: [{ name: 'port', value: 'COM3' }] });
    check(okPort.ok && okPort.value && okPort.value.applied[0].ok
      && okPort.value.applied[0].from === 'COM1' && okPort.value.applied[0].to === 'COM3',
      '选端口：写值并回报 from/to', JSON.stringify(okPort));

    const badPort = sbSer.mcpSerialOp({ action: 'apply', items: [{ name: 'port', value: 'COM99' }] });
    check(!badPort.ok && /可选值只有: COM1 \/ COM3/.test(badPort.error),
      '端口给错要**回列真实可选值**（AI 最需要这个）', badPort.error);

    const badBaud = sbSer.mcpSerialOp({ action: 'apply', items: [{ name: 'baud', value: 99999999 }] });
    check(!badBaud.ok && /110\.\.4000000/.test(badBaud.error), '波特率越界被拒', badBaud.error);

    const badField = sbSer.mcpSerialOp({ action: 'apply', items: [{ name: 'nope', value: 1 }] });
    check(!badField.ok && /不认识的字段/.test(badField.error) && /autoScroll/.test(badField.error),
      '未知字段要列出可用字段名', badField.error);

    // 整批是逐项校验的：前面的项可能已经改掉了，只说"失败"会让 AI 以为界面没变
    const partial = sbSer.mcpSerialOp({ action: 'apply', items: [
      { name: 'port', value: 'COM3' },
      { name: 'port', value: 'COM99' },
    ] });
    check(!partial.ok && /可选值只有/.test(partial.error) && /已经生效/.test(partial.error),
      '部分成功要在错误里点名"已生效"的字段（否则 AI 会重复下发或错判当前状态）',
      partial.error);

    // 错误码分流（决定了 AI 下一步该做什么）：
    //   参数取值非法 → invalidParams → 协议级 -32602 → "改参数重试"
    //   界面结构不对/前置状态没满足 → 不带标记 → isError + -32006 → "先做前置操作/检查界面"
    check(badPort.invalidParams === true && badBaud.invalidParams === true && badField.invalidParams === true,
      '取值非法（端口不在下拉里/波特率越界/字段名不认识）带 invalidParams → -32602',
      JSON.stringify([badPort.invalidParams, badBaud.invalidParams, badField.invalidParams]));
    const noBtn = sbSer.mcpSerialOp({ action: 'click', name: 'nope' });
    check(!noBtn.ok && !noBtn.invalidParams && /找不到按钮/.test(noBtn.error),
      '"界面里找不到控件"不是参数问题 → 不带标记（否则会误导 AI 去改参数，而它该做的是检查界面）',
      JSON.stringify(noBtn));

    els['main-btnScroll']._clicks = 0;
    sbSer.mcpSerialOp({ action: 'apply', items: [{ name: 'autoScroll', value: true }] });
    check(els['main-btnScroll']._clicks === 0, '开关本来就是 on → 不重复点击（幂等）');
    sbSer.mcpSerialOp({ action: 'apply', items: [{ name: 'autoScroll', value: false }] });
    check(els['main-btnScroll']._clicks === 1, '开关需要变 → 点一次（走它自己的 onclick）');

    const dis = sbSer.mcpSerialOp({ action: 'click', name: 'send' });
    check(!dis.ok && /不可点/.test(dis.error), '按钮 disabled 时拒绝点击（和用户一样点不动）', dis.error);

    const sendOff = sbSer.mcpSerialOp({ action: 'send', data: 'AT' });
    check(!sendOff.ok && !sendOff.invalidParams,
      '"还没开监控"是前置状态问题 → 不带 invalidParams（-32006，并提示先 serial_open）',
      JSON.stringify(sendOff));
    check(!sendOff.ok && /还没打开监控/.test(sendOff.error), '未开监控时拒绝发数据', sendOff.error);

    monitorMap.main.isConnected = true;
    els['main-btnSend'].disabled = false;
    els['main-btnSend']._clicks = 0;
    const sent = sbSer.mcpSerialOp({ action: 'send', data: 'AT+GMR' });
    check(sent.ok && sent.value.sent === true && els['main-sendInput'].value === 'AT+GMR' && els['main-btnSend']._clicks === 1,
      '发数据：写发送框 + 点发送按钮（与用户操作同一条路）');

    // ★ AI 发送必须**留痕且可辨识**（2026-09 用户要求："AI 发送的数据在日志里要和别的区分开"）。
    // 这条沙箱里 echo 关着 / 输出区没渲染，`bufferPush` 认领不到 → 走 `mcpSerialOp` 的**补记**分支。
    // 补记不是可有可无的：没有它，echo 一关 AI 干了什么在日志里就是一片空白。
    // 而且**只补一条**（认领成功时不该再补，否则同一次发送记两条）。
    check(Array.isArray(sbSer.__aiLogCalls) && sbSer.__aiLogCalls.length === 1
        && sbSer.__aiLogCalls[0].src === 'ai' && sbSer.__aiLogCalls[0].dir === 'tx'
        && sbSer.__aiLogCalls[0].ch === 'serial:main:tx',
      'AI 发送补记一条 tx 日志并标 src=ai（echo 关着也要留痕，且只记一条）',
      JSON.stringify(sbSer.__aiLogCalls));
    // 未开监控那次是**前置失败**，不该补记（否则日志里会出现一条根本没发出去的数据）
    check(sbSer.__aiLogCalls.every(function (c) { return c.text.indexOf('AT+GMR') >= 0; }),
      '前置失败（未开监控）不补记 —— 没发出去的东西不能出现在日志里',
      JSON.stringify(sbSer.__aiLogCalls));
    // 标记必须被清干净，不能留给下一次人工发送
    check(sbSer._mcpAiSend === null, '发送后 `_mcpAiSend` 必须清空（否则下一次人工发送会被误标成 AI）',
      String(sbSer._mcpAiSend));

    // 发送历史：sendHistory 是**新→旧**（send 里 unshift），所以"最近的在前"= 取前 limit 条。
    // ⚠️ 老断言（items[0] === 'AT+GMR'）配着 `slice(-limit).reverse()` 的实现恰好也能通过 ——
    // 假数据两义 + 实现反向，两条错误互相盖住了，所以这条要显式写清 index 0 是最新的那条。
    const hist = sbSer.mcpSerialOp({ action: 'history', limit: 5 });
    check(hist.ok && hist.value.total === 2 && hist.value.items[0] === 'AT'
        && hist.value.items[1] === 'AT+GMR',
      '发送历史最新在前（items[0] 就是最近发的那条）', JSON.stringify(hist.value.items));

    const savedHist = monitorMap.main.sendHistory;
    monitorMap.main.sendHistory = Array.from({ length: 25 }, (_, i) => 'cmd' + (25 - i)); // cmd25 最新
    const histN = sbSer.mcpSerialOp({ action: 'history', limit: 5 });
    check(histN.value.items.length === 5 && histN.value.items[0] === 'cmd25'
        && histN.value.items[4] === 'cmd21',
      '历史多于 limit 时给的是**最近的** limit 条（不是最旧的那几条倒序）',
      JSON.stringify(histN.value.items));
    monitorMap.main.sendHistory = savedHist;

    const ql = sbSer.mcpSerialOp({ action: 'quickList' });
    check(ql.ok && ql.value.items.length === 2 && ql.value.usable === 1, '快速指令：列出全部并标出哪条可用', JSON.stringify(ql.value));
    const qr = sbSer.mcpSerialOp({ action: 'quickRun', index: 1 });
    check(!qr.ok && /还没配内容/.test(qr.error), '执行空内容的快速指令要拒绝', qr.error);
    const qr2 = sbSer.mcpSerialOp({ action: 'quickRun', index: 0 });
    check(qr2.ok && calls.qcmd.length === 1 && calls.qcmd[0][2] === 0, '执行快速指令走 sendQcmdItem（既有函数，带组号）');

    sbSer.mcpSerialOp({ action: 'clear' });
    check(calls.cleared === 1, '清空走 clearLog（那个按钮没有 id，只能调它 onclick 里的函数）');

    const same = sbSer.mcpSerialOp({ action: 'setSendAs', mode: 'text' });
    check(same.ok && same.value.note === '本来就是' && els['main-sendAsText'].textContent === '文本',
      '发送模式本来就是 text → 不点下拉项');
    sbSer.mcpSerialOp({ action: 'setSendAs', mode: 'hex' });
    check(els['main-sendAsDrop']._opts[1]._clicks === 1, '切 HEX：点是真实下拉项（触发它自己的 onclick）');
  }

  // ---------- 快速指令侧栏（监控区最右侧、可折叠、默认折叠） ----------
  {
    // ICONS 是 `const ICONS = {`（不是 var），extractObject 不适用，这里单独切
    const ICON_SRC = (() => {
      const i = html.indexOf('const ICONS = {');
      const end = html.indexOf('\n};', i);
      if (i < 0 || end < 0) throw new Error('ICONS 未找到');
      return html.slice(i, end + 3);
    })();
    function stubEl(id) {
      const cls = new Set();
      const props = {};
      const el = {
        id: id || '', innerHTML: '', className: '', textContent: '', value: '', disabled: false,
        offsetWidth: 0, offsetHeight: 0, clientWidth: 0,
        style: {
          setProperty: (k, v) => { props[k] = v; },
          getPropertyValue: k => props[k] || '',
        },
        dataset: {}, attrs: {}, children: [], title: '',
        // 记下 addEventListener 的回调：快指令每条自己那几个输入框（顺序号/延时/HEX）
        // 只有真触发一次它的处理器，才能证明"改了会进模型"，光看源码正则证明不了
        _handlers: {},
        classList: {
          add: c => cls.add(c),
          remove: c => cls.delete(c),
          contains: c => cls.has(c),
          toggle: (c, on) => {
            const want = on === undefined ? !cls.has(c) : !!on;
            want ? cls.add(c) : cls.delete(c);
            return want;
          },
        },
        addEventListener(t, fn) { (el._handlers[t] = el._handlers[t] || []).push(fn); },
        appendChild(c) { el.children.push(c); },
        // 浏览器里点一下会跑它自己的 click 处理器；假 DOM 也照做（MCP 的点击路径靠它验证）
        click() {
          el._clicks = (el._clicks || 0) + 1;
          ((el._handlers && el._handlers.click) || []).forEach(fn =>
            fn.call(el, { stopPropagation() {}, preventDefault() {} }));
        },
        // dispatchEvent：把事件按 type 送到该元素登记的处理器上（_mcpDispatch 靠它 ——
        // 少了它，MCP 写的值进不了模型，只会改到一个空壳元素的 value 上）
        dispatchEvent(ev) {
          const type = ev && ev.type;
          ((el._handlers && el._handlers[type]) || []).forEach(fn => fn.call(el, ev));
          return true;
        },
        setAttribute(k, v) { el.attrs[k] = v; },
        getAttribute(k) { return el.attrs[k]; },
        querySelector: () => null,
        querySelectorAll: () => [],
      };
      return el;
    }
    const sideById = {};
    const created = [];   // createMonitorPane 用 createElement 造窗格，按顺序留痕（[0] 就是窗格）
    const docListeners = {};   // 拖动用的 document 级监听，登记下来好模拟鼠标事件
    // 触发某个元素上登记过的处理器（this 绑到元素上，和浏览器一致）
    const fire = (el, type, ev) => ((el && el._handlers && el._handlers[type]) || [])
      .forEach(fn => fn.call(el, Object.assign({ stopPropagation() {}, preventDefault() {} }, ev || {})));
    const numConst = name => ((new RegExp('(?:var|const) ' + name + ' = ([0-9*\\s]+);')).exec(html) || [])[1];
    const srcLine = re => { const m = re.exec(html); return m ? m[0] : ''; };
    const sbSide = {
      console,
      // 浏览器里有 Event；沙箱里给个最小实现（_mcpDispatch 会 new Event(type, {bubbles:true})，
      // 没有它 dispatchEvent 那一步在 try/catch 里被吞掉 —— 于是 MCP 写的值进不了模型）
      Event: function Event(type) {
        this.type = type; this.bubbles = true;
        this.stopPropagation = function () {};
        this.preventDefault = function () {};
      },
      document: {
        getElementById: id => (sideById[id] = sideById[id] || stubEl(id)),
        createElement: () => {
          const el = stubEl();
          created.push(el);
          // 浏览器里"设了 id 的元素"用 getElementById 找得到；假 DOM 也得这样，
          // 否则面板里 `getElementById(mid + '-qcmdi-…')` 会拿到一个新建的空壳（断言全废）
          Object.defineProperty(el, 'id', {
            configurable: true,
            get() { return el._id || ''; },
            set(v) { el._id = String(v); sideById[el._id] = el; },
          });
          return el;
        },
        querySelector: () => null,
        querySelectorAll: () => [],
        addEventListener: (t, fn) => { (docListeners[t] = docListeners[t] || []).push(fn); },
        removeEventListener: (t, fn) => {
          if (docListeners[t]) docListeners[t] = docListeners[t].filter(f => f !== fn);
        },
      },
    };
    vm.createContext(sbSide);
    vm.runInContext([
      ICON_SRC,
      'var monitors = {};',
      'var TEXT_BUF_INIT = ' + numConst('TEXT_BUF_INIT') + ';',
      'var TEXT_IDX_INIT = ' + numConst('TEXT_IDX_INIT') + ';',
      'var _terminalBuffers = {};',
      // 宽度上下限与拖动状态：直接从源码取那几行，改动值也会被这些断言看到
      srcLine(/var QCMD_SIDE_DEFAULT[^\n]*/),
      srcLine(/var QCMD_SIDE_MAX_RATIO[^\n]*/),
      srcLine(/var QCMD_SIDE_RESERVE[^\n]*/),
      srcLine(/var _qcmdDrag = null[^\n]*/),
      // 外部文件的上限与写回去抖表同样是模块级 var
      /var QCMD_FILE_MAX_ITEMS[\s\S]*?var QCMD_FILE_MAX_VALUE = \d+;/.exec(html)[0],
      srcLine(/var QCMD_FRONT_UNSUPPORTED[^\n]*/),
      srcLine(/var _qcmdFileSaveTimers[^\n]*/),
      // 每条的发送参数（顺序号/超时/期望/重试/HEX）与循环发送的上下限、开关文案、定时器表
      /var QCMD_SEQ_MAX[\s\S]*?var QCMD_EXPECT_MAX = \d+;/.exec(html)[0],
      srcLine(/var QCMD_LOOP_TITLE_OFF[^\n]*/),
      srcLine(/var QCMD_LOOP_TITLE_ON[^\n]*/),
      /var _qcmdLoopTimers = \{\}[\s\S]*?var _qcmdHsPoll = \{\}[^\n]*/.exec(html)[0],
      /var QCMD_HS_POLL_MS[\s\S]*?var QCMD_LOOP_MIN_GAP_MS = \d+;/.exec(html)[0],
      srcLine(/var QCMD_GROUP_DEFAULT_NAME[^\n]*/),
      // 表头驱动列：别名表是模块级 var，HEX 真值表是一行数组
      extractObject('QCMD_COL_ALIASES'),
      srcLine(/var QCMD_HEX_TRUE[^\n]*/),
      // createMonitorPane 后段会调这几个命令；本次只验证它拼出来的 HTML，命令本身不执行
      'function scheduleConfigSave() {}', 'function showToast() {}', 'function mcpNotifyState() {}', 'function refreshPorts() {}', 'function initTerminalMode() {}',
      ['qcmdSideHtml', 'qcmdColsHtml', 'qcmdColsInnerHtml', 'qcmdSideOpen', 'setQcmdSideOpen', 'toggleQcmdSide',
       'qcmdSideWidth', 'setQcmdSideWidth', 'startQcmdSideDrag', 'onQcmdSideDragMove', 'endQcmdSideDrag',
       'qcmdMdCells', 'qcmdColKey', 'qcmdHeaderMap', 'qcmdIsSeparatorRow', 'qcmdIsStructureRow',
       'qcmdCellInt', 'qcmdCellHex', 'qcmdParamCell', 'qcmdParseText', 'qcmdJoinRow', 'qcmdItemCells', 'qcmdBuildText', 'qcmdBaseName',
       'qcmdApplyParsed', 'qcmdCarryItemPrefs', 'renderQcmdSource', 'qcmdImportFile', 'qcmdReloadFile', 'qcmdUnmountFile',
       'qcmdExportCols', 'qcmdExportPrep', 'qcmdHelpComment', 'qcmdItemHasParams', 'qcmdExportBaseName', 'qcmdExportFile',
       'qcmdCurrentText', 'scheduleQcmdFileSave', 'qcmdFileSaveNow',
       'qcmdFlushPendingFileSaves', 'qcmdFileMountedBy', 'collectConfigForMonitor',
       'qcmdNewGroupId', 'qcmdGroups', 'qcmdGroupById', 'qcmdGroupIndex', 'qcmdAllItems', 'qcmdItemAt',
       'qcmdItemTotal', 'qcmdValueTooLong',
       'qcmdGroupOn', 'setQcmdGroupOn', 'qcmdItemElId', 'qcmdLoopRefusal', 'qcmdResolveGroup',
       'qcmdResolveItem', 'qcmdApplyItemPatch', 'qcmdMoveGroup', 'setQcmdGroupFold',
       'mcpWriteEl', 'mcpKindOf', '_mcpDispatch',
       'makeQcmdItem', 'makeQcmdGroupBand', 'addQcmdItem', 'removeQcmdItem', 'rebuildQcmdList',
       'addQcmdGroup', 'removeQcmdGroup', 'renameQcmdGroup', 'toggleQcmdGroupFold',
       'startQcmdGroupDrag', 'onQcmdGroupDragMove', 'endQcmdGroupDrag', 'qcmdReorderBoxes',
       'qcmdBlockIndexOf', 'qcmdInsertItemBlock', 'qcmdRemoveItemBlock',
       'qcmdGroupBlocksRange', 'qcmdGroupSectionBlocks', 'qcmdRemoveGroupBlocks', 'qcmdMoveGroupBlocks', 'qcmdRenameGroupBlock',
       'qcmdDigits', 'qcmdItemSeq', 'qcmdItemTimeout', 'qcmdItemExpect', 'qcmdItemRetry', 'qcmdItemHex',
       'qcmdItemWaits',
       'qcmdTimeoutColIndex', 'qcmdTimeoutTitle', 'syncQcmdTimeoutMark',
       'qcmdLoopPlan', 'qcmdItemText',
       'qcmdLoopRunning', 'qcmdSideTabTitle', 'syncQcmdLoopBtn', 'stopQcmdLoop', 'qcmdLoopStep', 'setQcmdLoop', 'toggleQcmdLoop', 'qcmdLoopSyncPlan',
       'qcmdSleep', 'qcmdHsStop', 'qcmdLoopSchedule', 'qcmdStepLabel',
       'qcmdVerdictOf', 'qcmdStopReasonOf', 'qcmdWaitVerdict', 'qcmdSendFailed', 'qcmdRunOne',
       // 工作流规则（MCP 的 serial_workflow 走这些真函数）
       'mcpWfElId', 'wfDelayOf', 'mcpWfActionOut', 'mcpWfConds', 'mcpWfActs', 'mcpWfValidate',
       // 跳转（成功/失败跳转的两列 → 状态机的分支与循环）
       'qcmdGotoNorm', 'qcmdItemOkGoto', 'qcmdItemErrGoto', 'qcmdPlanIndexOfSeq', 'qcmdGotoWarnings',
       'genWfId', 'findWfRule', 'addWorkflowRule', 'deleteWorkflowRule', 'renameWorkflowRule',
       'toggleWorkflowEnabled', 'updateWfCondition', 'addWfCondition', 'removeWfCondition',
       'updateWfAction', 'addWfAction', 'removeWfAction', 'toggleWorkflowRun', 'renderWorkflowList', 'renderWfActRow',
       'saveWorkflowConfig',
       // renderWorkflowList 的渲染依赖：图标集、HTML 转义、三个标签/占位符助手
       'escapeHtml', 'wfCondLabel', 'wfCondPlaceholder', 'wfActLabel',
       'createMonitorPane', 'getWslMonitorHtml'].map(extractFunction).join('\n'),
       // 工作流的上限常量（模块级 var，单独注入 —— **不能放进上面那个数组**：那数组会被
       // `.map(extractFunction)` 逐个当函数名去抽）
       /var WF_MAX_RULES[\s\S]*?var WF_MAX_ACTION_DATA = \d+;/.exec(html)[0],
       // 跳转（分支与循环）的常量与取值表：`qcmdGotoNorm` 读它们，少了就在沙箱里 ReferenceError
       /var QCMD_GOTO_MAX[\s\S]*?var QCMD_GOTO_END = \[[^\]]*\];/.exec(html)[0],
       // 快速指令 DSL 入口的总开关：qcmdSideHtml 读它决定「循环发送」露不露出来
       /var QCMD_DSL_UI_ENABLED = (?:true|false);/.exec(html)[0],
       // `mcpSerialOp` 是本节的"真函数入口"（MCP 的 serial_* 都走它）。它体内引用了十来个函数，
       // 但**只有被执行到的分支才会去解析**，所以只补 wf 那条路要用到的几个就够。
       extractVarObject('MCP_SERIAL_WRITE_ACTIONS'),
       extractFunction('mcpPanelOfMid'), extractFunction('mcpSerialPanes'),
       extractFunction('mcpSerialResolvePane'), extractFunction('mcpSerialMissingPaneHint'),
       extractFunction('mcpSerialOp'),
    ].join('\n'), sbSide);
    // 用 try 兜住：真正的 HTML 在函数前段就赋好了，后段的命令不在验证范围
    let paneCreateErr = null;
    try { sbSide.createMonitorPane('main', '监视器', false); } catch (e) { paneCreateErr = e.message; }
    const mainPaneHtml = created.length ? created[0].innerHTML : '';
    // ---- 兼容层：本节断言大量按"扁平列表"写（m.quickCmds[i]），而模型现在是"组" ----
    // 把 main 的 quickCmds 定义成**第 0 组 items 的存取器**，老断言因此继续有效。
    // （index.html 那边不再读写这个老字段 —— 见 qcmdApplyParsed 里"迁移"那段注释）
    Object.defineProperty(sbSide.monitors.main, 'quickCmds', {
      configurable: true,
      get() { const gs = sbSide.monitors.main.quickGroups; return (gs && gs[0] && gs[0].items) || []; },
      set(v) { sbSide.monitors.main.quickGroups = [{ id: 'g0', name: '循环 1', items: v }]; },
    });
    const g0 = () => sbSide.monitors.main.quickGroups[0];
    const g0id = () => g0().id;
    // 一行指令 = 组盒子的第 2 个孩子（第 1 个是抬头）里的第 1 条
    const firstItemEl = () => sideById['main-qcmdList'].children[0].children[2].children[0];

    const sideHtml = sbSide.qcmdSideHtml('main');
    check(sideHtml.includes('id="main-qcmdSide"') && sideHtml.includes('class="qcmd-side"'),
      '侧栏容器 id/类名契约（main-qcmdSide / .qcmd-side）', sideHtml.slice(0, 80));
    // 折叠态只有一根 CSS 画的握把：按钮里不放图标、文字，也不放小三角
    const tabTag = (/<button class="qcmd-side-tab"[\s\S]*?<\/button>/).exec(sideHtml);
    const tabInner = tabTag ? tabTag[0].replace(/^[^>]*>/, '').replace(/<\/button>$/, '') : 'x';
    check(tabTag && tabInner.trim() === '',
      '折叠条里没有任何图标/文字/三角字符（整条只有 CSS 画的那根握把）', JSON.stringify(tabInner));
    check(sideHtml.includes('id="main-btnQcmdSide"') && sideHtml.includes('title="展开快速指令"'),
      '折叠条带 title 提示（无文字时唯一的可发现性来源）');
    // 折叠条的视觉：折叠态=居中细握把；展开态=**一条收窄的贯穿竖色条**（用户定的方向）
    {
      const i = html.indexOf('/* ===== 快速指令分栏');
      const j = html.indexOf('.qcmd-side.open .qcmd-side-body', i);
      const sideCss = i < 0 || j < 0 ? '' : html.slice(i, j + 40);
      check(/\.qcmd-side-tab::before\s*\{[^}]*var\(--link\)/.test(sideCss),
        '握把用主题强调色 --link（默认主题即主题蓝；浅色主题也看得见）');
      check(/\.qcmd-side\s*\{[^}]*border-left:1px solid var\(--split-line\)/.test(sideCss),
        '分栏线用 --split-line（与窗格分隔线、拖拽手柄同一套语义）');
      check(/\.qcmd-side-tab:hover::before\s*\{[^}]*opacity:1/.test(sideCss),
        '悬停：握把点亮（折叠态的可发现性就靠它）');
      // 展开态：贯穿整栏的竖色条，但**收窄到 6px**（14px 整条刷蓝是被否掉的第一版）
      check(/\.qcmd-side-tab\.on::before\s*\{[^}]*top:0[^}]*bottom:0[^}]*height:auto/.test(sideCss),
        '展开态色条**贯穿整高**（不是一颗浮在中间的小珠子）');
      check(/\.qcmd-side-tab\.on::before\s*\{[^}]*left:0[^}]*margin:0/.test(sideCss) &&
            /\.qcmd-side\.open\s*\{[^}]*border-left-width:0/.test(sideCss),
        '色条**顶到面板左缘** + 展开态收掉那条 1px 分栏线：全栏只留一条竖线'
        + '（逐像素量过：两条蓝竖线并排 5px = "看着脏"的根因）');
      check(/\.qcmd-side-tab\.on::before\s*\{[^}]*width:6px/.test(sideCss) &&
            /\.qcmd-side-tab\.on::before\s*\{[^}]*background-color:var\(--btn-p\)/.test(sideCss),
        '色条宽 6px + 主题色（收窄后的"竖色条"：既贯穿整栏，又不是一堵墙）');
      check(!/\.qcmd-side-tab\.on::before\s*\{[^}]*background-image/.test(sideCss),
        '色条上不叠花纹（试过条心画浅色握把：浅色主题下白线压在浅蓝条上像"这根条断了"）');
      check(/\.qcmd-side-tab\.on:hover::before\s*\{[^}]*background-color:var\(--btn-ph\)/.test(sideCss),
        '展开态悬停再亮一档（--btn-p → --btn-ph，与 .btn-send 同一套语义）');
      check(/\.qcmd-side-tab\s*\{[^}]*width:14px/.test(sideCss),
        '折叠条自身仍是 14px —— 那是点击/拖动热区，只收窄视觉、不缩热区');
      check(!/repeating-linear-gradient/.test(sideCss) && !/background-size:1px 100%/.test(sideCss),
        '**没有**贯穿整高的虚线轨（"像沿虚线剪开"，被否掉的第三版）');
      check(!/\.qcmd-side-tab\.on::before\s*\{[^}]*opacity:0/.test(sideCss),
        '展开态不再"默认隐身"（那一版用户也不认）');
      check(/\.qcmd-side-tab\.on\.loop::after\s*\{[^}]*display:none/.test(sideCss),
        '循环指示灯只在折叠态出现（展开时标题行的循环开关本身就亮着，再点一颗就是重复装饰）');
      check(/\.qcmd-side-hd\s*\{[^}]*background:transparent/.test(html) &&
            !/\.qcmd-side-hd\s*\{[^}]*background:var\(--surface-3\)/.test(html),
        '标题行不自带底色（浅一档的色带只能从 x=14 开始，会把标题栏与面板左缘切成两截 —— 用户反馈的"割裂"）');
      check(/\.qcmd-side-src\s*\{[^}]*background:transparent/.test(html),
        '来源行同理：整块面板一个面，只用细线分隔');
      check(/\.qcmd-side\.dragging \.qcmd-side-tab::before\s*\{[^}]*var\(--btn-ph\)/.test(sideCss),
        '拖动调宽时色条再亮一档');
      check(!/accent-green/.test(sideCss),
        '折叠条不用别的语义色（绿/红等），只用主题强调色');
      check(/\.qcmd-side\.open\s*\{[^}]*width:var\(--qcmd-side-w,\s*300px\)/.test(sideCss),
        '展开态宽度走 --qcmd-side-w（缺省 300px：一条六格要放得下）：拖动只改这个变量，不写死内联宽度');
      check(/\.qcmd-side\.dragging\s*\{[^}]*transition:none/.test(sideCss),
        '拖动时去掉宽度过渡（跟手，而不是追着动画跑）');
      check(/\.qcmd-side-tab\s*\{[^}]*cursor:pointer/.test(sideCss) &&
            /\.qcmd-side-tab\.on\s*\{[^}]*cursor:col-resize/.test(sideCss),
        '光标跟着可用性走：折叠态 pointer（点击展开），展开态才是 col-resize（拖宽只在展开后启用）');
      check(/cubic-bezier/.test(sideCss), '展开/收起用缓动曲线，不是生硬的 linear');
      // 蓝色把手与中性灰悬停特异性相同，必须让 .on 写在后面才压得住
      const iOn = sideCss.indexOf('.qcmd-side-tab.on {');
      const iHover = sideCss.indexOf('.qcmd-side-tab:hover {');
      check(iOn >= 0 && iHover >= 0 && iOn > iHover,
        '展开态的把手必须写在 :hover 之后（同特异性靠顺序取胜，写反了悬停会盖掉它）');
      check(!/qcmd-side-tab-arrow/.test(html), '小三角箭头已彻底删除（HTML/CSS/JS 都不再有它）');
    }
    check(sideHtml.includes('id="main-qcmdList"') && sideHtml.includes('id="main-btnQcmdGroupAdd"'),
      '侧栏内含指令列表容器与「＋ 新建循环组」（「＋ 添加」在每组自己的表头行最右）');
    // 列标题行：值有名字才读得成一张表；轨道必须与 .qcmd-item 完全一致，否则列会错位
    {
      check(/qcmd-col-seq[^>]*>顺序</.test(html) && /qcmd-col-val[^>]*>指令</.test(html)
        && /qcmd-col-delay[^>]*>超时/.test(html) && /qcmd-col-hex[^>]*>HEX</.test(html),
      '每组一张表的表头：顺序 / 指令 / 超时(ms) / HEX');
      const itemCols = /\.qcmd-item\s*\{[^}]*grid-template-columns:([^;]+);/.exec(html);
      const colsRow = /\.qcmd-cols\s*\{[^}]*grid-template-columns:([^;]+);/.exec(html);
      check(itemCols && colsRow && itemCols[1].trim() === colsRow[1].trim(),
        '列标题与数据行用同一套 grid 轨道（写歪一个值就会全线错位）',
        (itemCols && itemCols[1]) + ' vs ' + (colsRow && colsRow[1]));
      // 列标题**每组一份**，跟文件里"一组一张表"完全对应（共用一份会夹在组抬头与数据行之间，读起来是断的）
      check(/cols\.id = mid \+ '-qcmdCols-' \+ g\.id/.test(html) && /cols\.innerHTML = qcmdColsInnerHtml\(\)/.test(html),
        '列标题每组一份（rebuildQcmdList 里按组生成，组盒子自带表头）');
      check(/function rebuildQcmdList\(mid\)\s*\{[\s\S]{0,900}cols\.innerHTML = qcmdColsInnerHtml\(\)/.test(html),
        'rebuildQcmdList 每组重建时都补上自己那张表的表头');
      // 面板里所有横向分隔线必须等长：滚动条宽 8px，列表出滚动条时内容区窄 8px，
      // 滚动容器**外面**的标题行/来源行不让出这 8px 就会长出 8px（用户圈出来的那条线）
      check(/\.qcmd-list\s*\{[^}]*scrollbar-gutter:stable/.test(html),
        '列表预留滚动条槽（行宽恒定，不会因为出滚动条而跳 8px）');
      check(/\.qcmd-side-hd\s*\{[^}]*margin-right:8px/.test(html) &&
            /\.qcmd-side-src\s*\{[^}]*margin-right:8px/.test(html),
        '标题行/来源行也让出那 8px 滚动条槽（否则它们的边线比行线长 8px）');
      check(/\.qcmd-side-hd\s*\{[^}]*justify-content:space-between/.test(html),
        '标题行分两端：左=状态（循环发送开关），右=动作（新建循环组/导入/导出）—— 用户要求按钮在右侧');
      check(/\.qcmd-list::\-webkit-scrollbar\s*\{\s*width:8px/.test(html),
        '滚动条宽 8px —— 上面两个 margin-right:8px 就是跟它对账的（改一个必须改另一个）');
      // 左端：分隔线必须从**面板左缘**拉起，而不是折叠条右边 14px 处（用户："左侧没有触及到折叠条"）
      check(/\.qcmd-side\.open \.qcmd-side-tab\s*\{[^}]*position:absolute[^}]*left:0/.test(html),
        '展开态折叠条脱离文档流：面板内容因此拿到整宽，分隔线才能从面板左缘拉起');
      check(/\.qcmd-item\s*\{[^}]*padding:5px 8px 5px 22px/.test(html) &&
            /\.qcmd-cols\s*\{[^}]*padding:3px 8px 5px 22px/.test(html),
        '数据行/列标题同款左边距 22px（= 14 折叠条 + 8 视觉留白）：线满宽、内容让开折叠条');
      check(/\.qcmd-side-tab\s*\{[^}]*z-index:3/.test(html),
        '折叠条在最上层（色条不会被任何内容盖断）');
    }
    check(!/qcmd-dropdown|qcmd-trigger|qcmd-wrap/.test(sideHtml), '侧栏里不出现旧下拉的三个类名');
    // <div> 开闭与嵌套：只数个数抓不到"重复一整块但自身平衡"这类错误（本轮真踩过），
    // 所以按出现顺序做深度扫描 —— 深度不得为负、末尾必须归零。
    // 变量注入的 HTML（closeBtn / ICONS 的 svg）自身平衡、且不含 div，不影响结果。
    function divDepth(src) {
      const re = /<div\b|<\/div>/g;
      let depth = 0, min = 0, m;
      while ((m = re.exec(src))) {
        if (m[0] === '</div>') depth--; else depth++;
        if (depth < min) min = depth;
      }
      return { depth, min };
    }
    {
      const d = divDepth(sideHtml);
      check(d.depth === 0 && d.min === 0, '侧栏 HTML 的 <div> 嵌套闭合正确', JSON.stringify(d));
    }

    check(sbSide.qcmdSideOpen('main') === false, '侧栏默认折叠');
    sbSide.toggleQcmdSide('main');
    check(sbSide.qcmdSideOpen('main') === true, '点标签展开');
    check(sideById['main-btnQcmdSide'].classList.contains('on') &&
          sideById['main-btnQcmdSide'].title === '收起快速指令（左右拖动可调宽）',
      '展开后：折叠条进入蓝色填充态（.on）+ 提示写明「拖动可调宽」', sideById['main-btnQcmdSide'].title);
    sbSide.toggleQcmdSide('main');
    check(sbSide.qcmdSideOpen('main') === false &&
          !sideById['main-btnQcmdSide'].classList.contains('on') &&
          sideById['main-btnQcmdSide'].title === '展开快速指令',
      '再点收起：蓝色填充取消、提示改回「展开」');
    sbSide.setQcmdSideOpen('main', true);
    check(sbSide.qcmdSideOpen('main') === true, 'setQcmdSideOpen(mid, true) 是可编程入口（AI/测试可直接展开）');

    // ---------- 拖折叠条调宽（分栏贴在右边缘：往左拖 = 变宽） ----------
    {
      const side = sideById['main-qcmdSide'];
      const tab = sideById['main-btnQcmdSide'];
      side.offsetWidth = 240;
      side.parentElement = { clientWidth: 900 };     // .mon-body 宽度 → 上限受 MAX 与"留 160px"约束
      check(sbSide.qcmdSideWidth('main') === 300, '分栏缺省宽度 300px', String(sbSide.qcmdSideWidth('main')));
      sbSide.startQcmdSideDrag({ button: 0, clientX: 500, preventDefault() {} }, 'main');
      check(side.classList.contains('dragging') && (docListeners.mousemove || []).length === 1,
        '按下折叠条进入拖动（加 dragging 样式 + 挂 document 监听）');
      (docListeners.mousemove || []).forEach(fn => fn({ clientX: 400 }));      // 往左拖 100px
      check(side.style.getPropertyValue('--qcmd-side-w') === '340px' && sbSide.qcmdSideWidth('main') === 340,
        '往左拖 100px → 240 变 340px（宽度跟手）', side.style.getPropertyValue('--qcmd-side-w'));
      (docListeners.mousemove || []).forEach(fn => fn({ clientX: 9000 }));     // 拖到最右
      check(sbSide.qcmdSideWidth('main') === 300,
        '拖过头：收到下限 **300px = 缺省宽度**（用户要求「最小宽度以当前的宽度为准」；六格再窄就挤成一团）',
        String(sbSide.qcmdSideWidth('main')));
      (docListeners.mousemove || []).forEach(fn => fn({ clientX: -9000 }));    // 拖到最左
      check(sbSide.qcmdSideWidth('main') === 540,
        '上限**跟着窗格走**：900px 窗格 → 最多 540px（60%），不再是写死的 640',
        String(sbSide.qcmdSideWidth('main')));
      side.parentElement = { clientWidth: 2000 };                              // 大窗口
      (docListeners.mousemove || []).forEach(fn => fn({ clientX: -9000 }));
      check(sbSide.qcmdSideWidth('main') === 1200,
        '窗格 2000px → 上限跟着涨到 1200px（固定上限在大窗口上根本拖不开）',
        String(sbSide.qcmdSideWidth('main')));
      side.parentElement = { clientWidth: 500 };                               // 窄窗格
      (docListeners.mousemove || []).forEach(fn => fn({ clientX: -9000 }));
      check(sbSide.qcmdSideWidth('main') === 300,
        '窗格只有 500px 时最多 300px（60%，且给输出区留了 200px）', String(sbSide.qcmdSideWidth('main')));
      check(sbSide.QCMD_SIDE_MAX_RATIO === 0.6 && sbSide.QCMD_SIDE_RESERVE === 160
        && sbSide.QCMD_SIDE_MIN === 300 && sbSide.QCMD_SIDE_DEFAULT === 300,
        '三个口径值都是常量，且**最小宽度 = 缺省宽度**（300px）',
        [sbSide.QCMD_SIDE_MIN, sbSide.QCMD_SIDE_DEFAULT, sbSide.QCMD_SIDE_MAX_RATIO, sbSide.QCMD_SIDE_RESERVE].join(' / '));
      check(/\.qcmd-side\.open\s*\{[^}]*min-width:300px/.test(html)
        && /\.qcmd-side\.open\s*\{[^}]*max-width:min\(60%, calc\(100% - 160px\)\)/.test(html),
        'CSS 的 min-width / max-width 兜底与 JS 同口径（300px / 60% / 160px —— 改一处必须改另一处）');
      (docListeners.mouseup || []).forEach(fn => fn({}));
      check(!side.classList.contains('dragging') &&
            (docListeners.mousemove || []).length === 0 && (docListeners.mouseup || []).length === 0,
        '松手：去掉 dragging 样式并卸掉 document 监听（不泄漏）');
      // 拖完松手浏览器会补一个 click —— 不能把刚调好宽度的分栏又收起来
      sbSide.toggleQcmdSide('main');
      check(sbSide.qcmdSideOpen('main') === true, '刚拖完那一次 click 不算点击（不会顺手收起）');
      // 折叠态按下不进入拖动（那一下的语义是"展开"）
      sbSide.setQcmdSideOpen('main', false);
      sbSide.startQcmdSideDrag({ button: 0, clientX: 100, preventDefault() {} }, 'main');
      check(!side.classList.contains('dragging') && (docListeners.mousemove || []).length === 0,
        '折叠态按下不进入拖动');
      // 再次展开：套回用户调过的宽度（宽度跨折叠/展开保留）
      sbSide.setQcmdSideOpen('main', true);
      check(side.style.getPropertyValue('--qcmd-side-w') === '300px',
        '重新展开仍用用户调过的宽度（窗格还是 500px，钳制后仍是 300px）',
        side.style.getPropertyValue('--qcmd-side-w'));
      check(tab.title.indexOf('拖动可调宽') >= 0, '展开态提示里写明可以拖动调宽', tab.title);
    }

    // 宽度随配置持久化：collectConfig / collectConfigForMonitor / applyMonitorConfig 三处都要接上
    check((html.match(/qcmdSideWidth/g) || []).length >= 4,
      '宽度进了配置链路（采集两处 + 应用一处 + 状态字段）',
      String((html.match(/qcmdSideWidth/g) || []).length));
    check(/if \(mc\.qcmdSideWidth\) setQcmdSideWidth\(mid, mc\.qcmdSideWidth\);/.test(html),
      '恢复配置时套回分栏宽度');

    // 两个生成器都真的跑一遍，直接检查"生成出来的 HTML"（而不是只扫源码文本）
    const wslHtml = sbSide.getWslMonitorHtml('wsl');
    [['createMonitorPane', mainPaneHtml, 'main'], ['getWslMonitorHtml', wslHtml, 'wsl']].forEach(([name, src, mid]) => {
      check(src.length > 1000, name + ' 真的拼出了 HTML',
        src.length + (paneCreateErr ? ' / 后段报错: ' + paneCreateErr : ''));
      // 分栏范围：只占输出区那一行 —— 工具栏 → mon-body(输出 + 侧栏) → 发送栏
      check(src.includes('class="mon-body"') && !/class="pane-body"|class="pane-main"/.test(src),
        name + ' 用 mon-body 把输出区与侧栏包成一行（不再整窗格分栏）');
      {
        const iTb = src.indexOf('class="toolbar-wrap"'), iOut = src.indexOf('class="output"');
        const iSide = src.indexOf('class="qcmd-side"'), iSend = src.indexOf('class="send-bar"');
        check(iTb >= 0 && iTb < iOut && iOut < iSide && iSide < iSend,
          name + ' 顺序为 工具栏 < 输出 < 侧栏 < 发送栏（侧栏不跨越上下两栏）',
          [iTb, iOut, iSide, iSend].join(','));
      }
      check(src.includes('id="' + mid + '-qcmdSide"') && src.includes('id="' + mid + '-qcmdList"'),
        name + ' 挂上了带列表容器的快速指令侧栏');
      check(!/qcmd-wrap|qcmd-dropdown|btnQcmd"/.test(src),
        name + ' 里没有旧下拉、也没有第二个入口（发送栏那个图标已删）');
      // 结构写坏（少一个 </div>、整块粘重）在界面上只表现为错位，很难一眼看出，这里直接卡住
      const d = divDepth(src);
      check(d.depth === 0 && d.min === 0, name + ' 生成的真实 HTML 嵌套闭合正确', JSON.stringify(d));
    });
    check(sideById['main-qcmdList'].children.length === 1
      && sideById['main-qcmdList'].children[0].className === 'qcmd-group'
      && sideById['main-qcmdList'].children[0].children[2].children.length === 1,
      '首次启动：默认 1 组，组里 1 条空指令（用户 2026-09 定的默认）',
      String(sideById['main-qcmdList'].children.length));
    check(!/qcmd-dropdown|qcmd-trigger/.test(html), '整个前端已无旧下拉的类名/引用残留');
    // 组盒子里的顺序：抬头 → **列标题（每组一份）** → 数据行。
    // 共用一份列标题会夹在"组抬头"与"数据行"之间，读起来是断的（用户 2026-09 指出的正是这里）
    {
      const box = sideById['main-qcmdList'].children[0];
      const cls = box.children.map(c => c.className);
      check(cls.length === 3 && cls[0] === 'qcmd-group-hd' && cls[1] === 'qcmd-cols' && cls[2] === 'qcmd-group-items',
        '组盒子里依次是：抬头 → 列标题 → 数据行（跟文件里"一组一张表"同形）', JSON.stringify(cls));
      const hdCls = box.children[0].children.map(c => c.className);
      check(JSON.stringify(hdCls) === JSON.stringify(['qcmd-group-grip', 'qcmd-group-sw on', 'qcmd-group-name',
        'qcmd-group-fold', 'qcmd-group-count', 'qcmd-dep-del']),
        '抬头里依次是：拖动握把（最左） · **参与开关（握把与组名之间）** · 组名(可改) · **折叠（紧挨条数左边）** · 条数 · 删组',
        JSON.stringify(hdCls));
      // 参与循环的滑动开关：在握把与组名之间，默认开（class 带 on），是 role=switch
      const swEl = box.children[0].children[1];
      check(swEl.id === 'main-qcmdSw-' + g0id() && swEl.attrs['role'] === 'switch' && swEl.attrs['aria-checked'] === 'true',
        '参与开关带 id 与 aria（默认开）', swEl.id + ' / ' + JSON.stringify(swEl.attrs));
      check(/\.qcmd-group-sw\s*\{[^}]*width:32px; height:16px[^}]*background:#525a64/.test(html)
        && /\.qcmd-group-sw::after\s*\{[^}]*width:10px; height:10px[^}]*background:#fff/.test(html)
        && /\.qcmd-group-sw\.on\s*\{[^}]*background:var\(--btn-p\)/.test(html)
        && /\.qcmd-group-sw\.on::after\s*\{[^}]*left:19px/.test(html),
        '参与开关：32×16 轨道 + **10px 白圆钮**；关闭态轨道用中性灰（浅色主题下白点才看得见）、开启态填主题色');
      // 两个"参与/展开"的蓝色标识（用户 2026-09 要求）
      check(/\.qcmd-item-seq\.on\s*\{[^}]*background:var\(--btn-p\)[^}]*color:#fff/.test(html),
        '顺序号 > 0 的方框用**蓝底**标识（参与循环；与 HEX 开关的开启态同一套）');
      check(/\.qcmd-group-hd:not\(\.folded\) \.qcmd-group-fold\s*\{[^}]*color:var\(--link\)[^}]*background:/.test(html)
        && /\.qcmd-group\.folded \.qcmd-group-fold::before\s*\{[^}]*rotate\(-45deg\)/.test(html),
        '组**展开**时折叠箭头用蓝底标识；折叠时是灰箭头 + 方向转过去');      check(/\.qcmd-group\.off \.qcmd-group-items/.test(html),
        '关掉的组：内容压暗（一眼看出这组不参与循环）');
      // 「＋ 添加」挂在**本组表头行的最右**（用户 2026-09 要求："应该放在 顺序、指令那一栏最右侧"）
      // 跨"发送/删除"两条轨道 + 右对齐 → 正好落在数据行那两个图标的上方
      check(box.children[1].children.length === 1
        && box.children[1].children[0].className === 'qcmd-col-add'
        && box.children[1].children[0].id === 'main-qcmdAdd-' + g0id(),
        '每组表头行最右有一个「＋ 添加」（id 带组号，作用于这一组）',
        JSON.stringify(box.children[1].children.map(c => c.className + '#' + c.id)));
      check(/\.qcmd-cols \.qcmd-col-add\s*\{[^}]*grid-column:send-start \/ del-end[^}]*justify-self:end/.test(html),
        '「＋ 添加」跨发送/删除两条轨道并右对齐（表头行最右一格）');
      // 折叠箭头与拖动握把：**CSS 画的**（字形 ▾/⠿ 在 10–12px 下几乎不可见，用户 2026-09 反馈过）
      check(/\.qcmd-group-fold\s*\{[^}]*width:18px[^}]*height:18px/.test(html)
        && /\.qcmd-group-fold::before\s*\{[^}]*border-right:1\.6px solid currentColor[^}]*transform:rotate\(45deg\)/.test(html)
        && /\.qcmd-group\.folded \.qcmd-group-fold::before\s*\{[^}]*rotate\(-45deg\)/.test(html),
        '折叠箭头是 CSS 画的 18px 按钮 + 5×5 折角（展开 ▾ / 折叠 ▸），不是小字号字形');
      const bandSrc = extractFunction('makeQcmdGroupBand') + extractFunction('toggleQcmdGroupFold');
      check(!/fold\.textContent|grip\.textContent/.test(html) && !/[⠿▾▸]/.test(bandSrc),
        '组装抬头的代码不再依赖 ▾/▸/⠿ 字形（箭头与握把都是 CSS 画的）');
      check(/\.qcmd-group-grip\s*\{[^}]*radial-gradient\(currentColor/.test(html)
        && /\.qcmd-group-grip\s*\{[^}]*width:12px[^}]*height:16px/.test(html),
        '拖动握把是 2×3 点阵（radial-gradient 平铺），可发现性不靠一个灰字');      // 折叠必须把**列标题与数据行一起**收掉（只藏数据行的话，表头会孤零零留在那儿 —— 用户 2026-09 实测发现）
      check(/\.qcmd-group\.folded \.qcmd-cols,\s*\r?\n\.qcmd-group\.folded \.qcmd-group-items\s*\{[^}]*display:none/.test(html),
        '折叠一组：列标题与数据行一起隐藏（只留抬头）');
      check(/\.qcmd-group\.folded \.qcmd-group-hd\s*\{[^}]*opacity/.test(html),
        '折叠后的抬头压暗一档（一眼看出这组是折着的）');
      // 真折一次：盒子挂上 folded、箭头旋转由 CSS 决定、标题与数据行都被 CSS 藏掉
      sbSide.toggleQcmdGroupFold('main', g0id());
      check(sbSide.qcmdGroupById('main', g0id()).folded === true, '点折叠箭头：组的 folded 状态翻成 true（CSS 据此连列标题一起藏）');
      sbSide.toggleQcmdGroupFold('main', g0id());
      check(sbSide.qcmdGroupById('main', g0id()).folded === false, '再点一下展开');
      check(box.children[0].children[2].value === '循环 1' && box.children[1].id === 'main-qcmdCols-' + g0id(),
        '组名填进输入框（抬头第 2 个孩子）、列标题 id 带组号（两组时不会撞）',
        box.children[0].children[1].value + ' / ' + box.children[1].id);
      // 「＋ 添加」用主题色（与工具栏那三个动作按钮同一套语义色），不是一个灰字
      check(/\.qcmd-cols \.qcmd-col-add\s*\{[^}]*color:var\(--link\)/.test(html)
        && /\.qcmd-cols \.qcmd-col-add:hover\s*\{[^}]*background:/.test(html),
        '「＋ 添加」用主题强调色（--link），悬停再加一层淡底 —— 与工具栏动作按钮一致');
    }

    // ---------- 标题文字 / 循环发送开关 ----------
    {
      check(!/qcmd-hd-title/.test(html) && !/>快速指令</.test(sideHtml),
        '标题文字「快速指令」已删掉（HTML 与 CSS 都不再有它）');
      check(!/qcmd-item-label/.test(html),
        '名称输入框（.qcmd-item-label）已彻底删除：HTML / CSS / 主题覆盖里都没有残留');
      const iLoop = sideHtml.indexOf('id="main-btnQcmdLoop"');
      const iAdd = sideHtml.indexOf('main-btnQcmdGroupAdd');
      check(iLoop >= 0 && iAdd > iLoop, '「循环发送」开关在动作按钮左侧（组抬头里各自带「＋ 添加」）', [iLoop, iAdd].join(','));
      check(/onclick="toggleQcmdLoop\('main'\)"/.test(sideHtml) && sideHtml.indexOf('循环发送</button>') > 0,
        '开关点一下走 toggleQcmdLoop（点一次开、再点一次关）');
      check(/title="循环发送已关闭/.test(sideHtml), '开关初态是「关闭」（文案与 QCMD_LOOP_TITLE_OFF 一致）');
      check(/\.qcmd-dh-loop\.on\s*\{[^}]*background:var\(--btn-p\)/.test(html),
        '开启态填主题色（循环发送是持续有副作用的状态，必须一眼看出来）');
      check(/\.qcmd-side-tab\.loop::after\s*\{[^}]*var\(--link\)/.test(html) && /animation:blink/.test(html),
        '折叠条在循环发送时也有可见信号（同主题色 + 一闪一闪的小点，不引入新的语义色）');
    }

    // ---------- 每条指令自己那一行：顺序号 · 内容 · 延时 · HEX · 发送 · 删除 ----------
    {
      const first = firstItemEl();
      const cls = first.children.map(c => c.className);
      check(JSON.stringify(cls) === JSON.stringify([
        'qcmd-item-seq', 'qcmd-item-val', 'qcmd-item-delay', 'qcmd-item-hex', 'qcmd-item-send', 'qcmd-item-del',
      ]), '每条的排列固定为：顺序号 · 内容 · 超时 · HEX · 发送 · 删除', JSON.stringify(cls));
      const [seqInp, valInp, delayInp, hexBtn] = first.children;
      check(seqInp.value === '0' && !seqInp.classList.contains('on'),
        '顺序号默认 0 且不高亮（0 = 不参与循环发送）', seqInp.value);
      check(delayInp.value === '3000', '超时默认 3000ms（这一格的含义是"最多等多久"）', delayInp.value);
      check(hexBtn.textContent === 'HEX' && !hexBtn.classList.contains('on'), 'HEX 使能默认关闭');
      check(seqInp.id === 'main-qcmdi-' + g0id() + '-0-seq' && delayInp.id === 'main-qcmdi-' + g0id() + '-0-delay'
        && hexBtn.id === 'main-qcmdi-' + g0id() + '-0-hex',
        '三个新控件都带 id（MCP 控件注册表按 id 枚举，少了 AI 就摸不到）');
      check(/grid-template-areas:'seq val delay hex send del'/.test(html),
        'CSS 的九宫格区域与上面的排列一一对应（列名对不上就会错位）');
      check(/\.qcmd-item\s*\{[^}]*grid-template-columns:24px minmax\(0,1fr\) 48px 34px 20px 20px/.test(html),
        '六列**全是固定宽**：内容列 minmax(0,1fr) 是唯一会缩的列。'
        + 'HEX 那列早先用 auto —— auto 是每个 grid 各按自己内容算的，表头里是文字、行里是按钮，'
        + '两边列边界都不一样，标题自然对不上格');
      // 表头现在是"每组一份"，由 qcmdColsHtml 现场拼 → 断言就跑那个函数（源码里是跨行拼接的）
      const colsHtmlOne = sbSide.qcmdColsHtml('main', 'g0');
      check(/qcmd-col-delay[^>]*>超时\s*<span class="qcmd-col-unit">\(ms\)<\/span>/.test(colsHtmlOne)
        && /id="main-qcmdCols-g0"/.test(colsHtmlOne)
        && /\.qcmd-cols \.qcmd-col-unit\s*\{[^}]*font-size:9px/.test(html),
        '超时列名带单位 `(ms)`，单位缩一号（次要信息，也让 48px 的列宽放得下）；表头 id 带组号',
        colsHtmlOne);
      check(/\.qcmd-item-hex\s*\{[^}]*width:100%/.test(html),
        'HEX 按钮撑满 34px 轨道（列标题的 HEX 照这条轨道居中，两者才重合）');
      check(/\.qcmd-cols \.qcmd-col-val\s*\{[^}]*padding-left:5px/.test(html) &&
            /\.qcmd-cols \.qcmd-col-delay\s*\{[^}]*padding-right:3px/.test(html),
        '表头单元格的盒模型照抄输入框（左/右内边距 5px / 3px）—— 字才真的对着格');
      // ---- 观感（日本排版那一套：面只留两个、数字右揃え、右缘一条线） ----
      check(/\.qcmd-item-delay\s*\{[^}]*text-align:right/.test(html) &&
            /\.qcmd-item-delay\s*\{[^}]*font-variant-numeric:tabular-nums/.test(html),
        '延时是右对齐的等宽数字（1000 / 500 / 80 的个位对齐成一条竖线）');
      check(/\.qcmd-item-seq\s*\{[^}]*font-variant-numeric:tabular-nums/.test(html) &&
            /\.qcmd-item-val\s*\{[^}]*font-variant-numeric:tabular-nums/.test(html),
        '顺序号与指令内容也用等宽数字口径');
      check(/\.qcmd-item-seq\s*\{[^}]*background:var\(--input-bg\)/.test(html),
        '顺序号的方框留着（用户点名要的顺序标识，底色常驻）');
      check(/\.qcmd-item-delay\s*\{[^}]*background:transparent/.test(html) &&
            /\.qcmd-item-delay:hover\s*\{[^}]*background:var\(--input-bg\)/.test(html) &&
            /\.qcmd-item-delay:focus\s*\{[^}]*background:var\(--input-bg\)/.test(html),
        '延时平时没有面，hover/focus 才浮出面（一行里少一个框就安静一档）');
      check(/\.qcmd-item\s*\{[^}]*border-bottom:1px solid rgba\(60,60,60,\.3\)/.test(html),
        '行分隔线压淡（.5 → .3），不再抢内容');
      check(/\.qcmd-item-send\s*\{[^}]*width:20px/.test(html) && /\.qcmd-item-del\s*\{[^}]*width:20px/.test(html),
        '发送与删除同宽（两个图标成了一对，不再一大一小）');
      check(/\.qcmd-side-hd\s*\{[^}]*padding:6px 8px/.test(html) &&
            /\.qcmd-side-src\s*\{[^}]*padding:3px 8px/.test(html),
        '标题行/来源行与数据行同为 8px 边距：右缘连成一条竖线');

      // 行为：真触发一次处理器，证明"改了会进模型"
      const m = sbSide.monitors.main;
      fire(seqInp, 'input');
      check(seqInp.value === '0' && !seqInp.classList.contains('on'), '顺序号 0 时输入处理器不改动它');
      seqInp.value = 'a01b2';
      fire(seqInp, 'input');
      check(seqInp.value === '12' && m.quickCmds[0].seq === 12 && seqInp.classList.contains('on'),
        '顺序号只收数字（去前导零），>0 时点亮并写进模型', seqInp.value + '/' + m.quickCmds[0].seq);
      seqInp.value = '';
      fire(seqInp, 'input');
      check(m.quickCmds[0].seq === 0 && !seqInp.classList.contains('on'), '清空顺序号 = 退出循环发送列表');

      delayInp.value = '2500';
      fire(delayInp, 'input');
      fire(delayInp, 'change');
      check(m.quickCmds[0].timeout === 2500 && delayInp.value === '2500', '超时改动落到模型（毫秒）',
        String(m.quickCmds[0].timeout));
      delayInp.value = '';
      fire(delayInp, 'change');
      check(m.quickCmds[0].timeout === 3000 && delayInp.value === '3000',
        '超时被清空 → 回到缺省 3000（不是 0 = 疯跑，也不是 1000 那种必然误报的短超时）', delayInp.value);
      delayInp.value = '99999999';
      fire(delayInp, 'change');
      check(m.quickCmds[0].timeout === 600000 && delayInp.value === '600000', '超时被夹到上限 10 分钟',
        delayInp.value);
      delayInp.value = '0';
      fire(delayInp, 'change');
      check(m.quickCmds[0].timeout === 0 && delayInp.value === '0',
        '超时填 0 = 这条不等回话（连续 HEX 帧用），不被当成非法值弹回缺省', delayInp.value);

      fire(hexBtn, 'click');
      check(m.quickCmds[0].hex === true && hexBtn.classList.contains('on'), '点一下 HEX：本条按 HEX 发送');
      fire(hexBtn, 'click');
      check(m.quickCmds[0].hex === false && !hexBtn.classList.contains('on'), '再点一下关闭');
      // 格式只看本条自己的开关：sendQcmdItem 里不许再出现主发送栏的 sendAsText
      const sqSrc = extractFunction('sendQcmdItem');
      check(sqSrc.indexOf('sendAsText') < 0 && /qcmdItemHex\(qcmdItemAt\(/.test(sqSrc),
        '快速指令的格式由**本条自己的 HEX 开关**决定，不再看主发送栏的文本/HEX', sqSrc);
    }

    // ---------- 循环组：新建 / 改名 / 拖动排序 / 链式计划 ----------
    {
      const gToasts = [];
      sbSide.showToast = msg => gToasts.push(String(msg));
      const before = sbSide.monitors.main.quickGroups.length;
      sbSide.addQcmdGroup('main');
      let gs = sbSide.monitors.main.quickGroups;
      check(gs.length === before + 1 && gs[gs.length - 1].items.length === 1,
        '「＋ 新建循环组」追加到最下面 + 默认带 1 条空指令（用户 2026-09 的要求）',
        JSON.stringify(gs.map(g => g.name + ':' + g.items.length)));
      check(gs[1].name === '循环 2', '新组默认名按序号走（可改）', gs[1].name);
      sbSide.renameQcmdGroup('main', gs[1].id, '初始化');
      check(sbSide.qcmdGroupById('main', gs[1].id).name === '初始化', '组名可重命名');
      // 至少留一组：删到只剩一组时拒绝
      const keepToast = gToasts.length;
      sbSide.removeQcmdGroup('main', gs[0].id);
      gs = sbSide.monitors.main.quickGroups;
      check(gs.length === 1 && gs[0].name === '初始化', '删组：删掉那一组（连同它的指令）', JSON.stringify(gs.map(g => g.name)));
      gToasts.length = keepToast;
      sbSide.removeQcmdGroup('main', gs[0].id);
      check(sbSide.monitors.main.quickGroups.length === 1 && /至少要留一组/.test(gToasts.join('|')),
        '最后一组删不掉，并说明原因（面板不能没有组）', gToasts.join('|'));
      // 链式计划：组从上到下 → 组内按顺序号（组内 0 的不参与）
      sbSide.monitors.main.quickGroups = [
        { id: 'gA', name: '第一组', items: [{ value: 'A1', seq: 2 }, { value: 'A2', seq: 0 }, { value: 'A3', seq: 1 }] },
        { id: 'gB', name: '第二组', items: [{ value: 'B1', seq: 1 }, { value: 'B2', seq: 2 }] },
      ];
      const plan = sbSide.qcmdLoopPlan('main');
      check(JSON.stringify(plan.map(s => s.gi + ':' + s.ii)) === '["0:2","0:0","1:0","1:1"]',
        '循环计划 = **组从上到下** → 组内按顺序号从小到大（那个 0 的不参与）',
        JSON.stringify(plan.map(s => s.gi + ':' + s.ii)));
      // 参与开关：关掉的组**整组不进循环计划**（顺序号原样留着，只是不发了）
      sbSide.setQcmdGroupOn('main', 'gA', false);
      check(sbSide.qcmdGroupOn(sbSide.qcmdGroupById('main', 'gA')) === false, '点开关：这一组标记为"不参与"');
      check(JSON.stringify(sbSide.qcmdLoopPlan('main').map(s => s.gi)) === '[1,1]',
        '关掉的组整组跳过 —— 计划里只剩第二组的两条',
        JSON.stringify(sbSide.qcmdLoopPlan('main').map(s => s.gi)));
      const cfgOn = sbSide.collectConfigForMonitor('main');
      check(cfgOn.quickGroups[0].on === false && cfgOn.quickGroups[1].on === true,
        '参与开关进配置（组级开关跟 folded 一样存 config.json —— 用户文件里没有这一列）',
        JSON.stringify(cfgOn.quickGroups.map(g => g.on)));
      sbSide.setQcmdGroupOn('main', 'gA', true);
      check(sbSide.qcmdLoopPlan('main').length === 4, '再点回来：整条链又完整了');      // 拖动排序：指针越过邻组中线 → 两组换位（组序就是循环顺序）
      const list = sideById['main-qcmdList'];
      // rebuild 之后才拿得到新组盒子的抬头；这里先手动重建一次
      sbSide.rebuildQcmdList('main');
      const boxA = list.children[0], boxB = list.children[1];
      const bandA = boxA.children[0], bandB = boxB.children[0];
      bandA.getBoundingClientRect = () => ({ top: 0, height: 30, bottom: 30 });
      bandB.getBoundingClientRect = () => ({ top: 30, height: 30, bottom: 60 });
      sideById['main-qcmdG-gA'] = bandA;          // 假 DOM 不会按 id 自动登记 createElement 出来的元素
      sideById['main-qcmdG-gB'] = bandB;
      sbSide.startQcmdGroupDrag({ button: 0, clientY: 40, preventDefault() {} }, 'main', 'gA');
      check(bandA.classList.contains('dragging'), '按住握把：这一组高亮（一眼看出在搬哪一组）');
      (docListeners.mousemove || []).forEach(fn => fn({ clientY: 55 }));   // 指针进到第二组下半区
      check(sbSide.monitors.main.quickGroups[0].id === 'gB' && sbSide.monitors.main.quickGroups[1].id === 'gA',
        '拖过邻组中线 → 两组换位（**拖动决定的顺序就是循环顺序**）',
        JSON.stringify(sbSide.monitors.main.quickGroups.map(g => g.id)));
      check(JSON.stringify(sbSide.qcmdLoopPlan('main').map(s => s.gi)) === '[0,0,1,1]',
        '换位后循环计划跟着变（先走新的第一组）',
        JSON.stringify(sbSide.qcmdLoopPlan('main').map(s => s.gi)));
      // 换位时**只挪节点 + FLIP 动画**，绝不 rebuildQcmdList（重建会整块替换 DOM：
      // 既没有过渡动画 —— 用户 2026-09 反馈"拖动的时候怎么没有动画" —— 又把正在拖的元素换掉）
      check(/function qcmdReorderBoxes\(mid, reorder\)/.test(html)
        && /translateY\(' \+ dy \+ 'px\)/.test(html)
        && /transition = 'transform \.18s ease'/.test(html)
        && /requestAnimationFrame/.test(html),
        '拖动换位走 FLIP：先记位置 → 重排 → 用 transform 抵掉位移 → 下一帧放开过渡（有滑动动画）');
      check(!/if \(target < 0 \|\| target === gi\) return;[\s\S]{0,600}rebuildQcmdList\(mid\)/.test(html),
        '拖动过程中不再 rebuildQcmdList（重建 = 没有动画 + 丢焦点/监听）');
      check(/\.qcmd-group\.dragging\s*\{[^}]*box-shadow/.test(html),
        '正在搬的那一组浮一档（拖动中有明确的"拿起来了"反馈）');      sbSide.endQcmdGroupDrag();
      check((docListeners.mousemove || []).length === 0 && (docListeners.mouseup || []).length === 0,
        '松手：卸掉 document 监听（不泄漏）');
      // 配置持久化：组（含组名/折叠/条目）都进 config.json
      const cfg = sbSide.collectConfigForMonitor('main');
      check(cfg && Array.isArray(cfg.quickGroups) && cfg.quickGroups.length === 2
        && cfg.quickGroups[0].name === '第二组' && cfg.quickGroups[0].items.length === 2,
        '组进了配置（组名 + 组序 + 每组的条目）', JSON.stringify((cfg && cfg.quickGroups || []).map(g => g.name)));
    }

    // ---------- MCP 侧要复用的那几个帮手（quick* 动作全走它们，别另写一套） ----------
    {
      sbSide.monitors.main.isConnected = true;   // 上面的循环用例把它设成过 false，这里复位
      // 组引用：序号 / 组名 / 组 id 都认；认不出来返回 null（**不猜** —— 猜错就是删错组）
      check(sbSide.qcmdResolveGroup('main', 0).id === sbSide.monitors.main.quickGroups[0].id,
        'qcmdResolveGroup：认组序号');
      check(sbSide.qcmdResolveGroup('main', '第二组').id === 'gB', 'qcmdResolveGroup：认组名');
      check(sbSide.qcmdResolveGroup('main', 'gB').id === 'gB', 'qcmdResolveGroup：认组 id');
      check(sbSide.qcmdResolveGroup('main', 99) === null && sbSide.qcmdResolveGroup('main', '不存在') === null
        && sbSide.qcmdResolveGroup('main', undefined) === null,
        'qcmdResolveGroup：越界/认不出来一律 null（不猜）');
      // 摊平下标 → 条目
      check(sbSide.qcmdResolveItem('main', 0).gid === 'gB' && sbSide.qcmdResolveItem('main', 9) === null,
        'qcmdResolveItem：按摊平下标取条目，越界 null');
      // 改一条：走 mcpWriteEl（写真实输入框 + 派发 input/change）→ 模型、配置文件一起更新
      sbSide.monitors.main.quickGroups = [{ id: 'gA', name: '第一组',
        items: [{ label: '', value: 'AT', seq: 0, timeout: 3000, hex: false }] }];
      sbSide.rebuildQcmdList('main');
      const applied = sbSide.qcmdApplyItemPatch('main', 'gA', 0,
        { value: 'AT+GMR', seq: 3, timeoutMs: 500, expect: 'WIFI GOT IP|OK', retry: 2, hex: true });
      const patched = sbSide.monitors.main.quickGroups[0].items[0];
      check(JSON.stringify(applied) === '["value","seq","timeoutMs","expect","retry","hex"]',
        'qcmdApplyItemPatch：返回真正改动的字段名', JSON.stringify(applied));
      check(patched.value === 'AT+GMR' && patched.seq === 3 && patched.timeout === 500
        && patched.expect === 'WIFI GOT IP|OK' && patched.retry === 2 && patched.hex === true,
        '改动落到模型（值/顺序号/超时/期望/重试/HEX 六项）', JSON.stringify(patched));
      check(sideById['main-qcmdi-gA-0-val'].value === 'AT+GMR'
        && sideById['main-qcmdi-gA-0-seq'].value === '3'
        && sideById['main-qcmdi-gA-0-delay'].value === '500'
        // 描边跟随 DSL 开关：开着才为"文件里另有条件"描边；关着就不该指路去一个收掉的入口
        && sideById['main-qcmdi-gA-0-delay'].classList.contains('has-extra') === !!sbSide.QCMD_DSL_UI_ENABLED
        && sideById['main-qcmdi-gA-0-hex'].classList.contains('on'),
        '四格控件都跟着变了（超时格的"另有文件级条件"描边跟随 DSL 开关）');
      if (sbSide.QCMD_DSL_UI_ENABLED) {
        check(sideById['main-qcmdi-gA-0-delay'].title.indexOf('期望 = WIFI GOT IP|OK') >= 0
          && sideById['main-qcmdi-gA-0-delay'].title.indexOf('重试 = 2') >= 0,
          '超时格悬停说明里写清"本条另有 期望/重试"（面板没有它们的入口，不能静默）',
          sideById['main-qcmdi-gA-0-delay'].title);
      } else {
        // DSL 入口收掉之后，超时格只剩"间隔"一种含义：再提 期望/重试/跳转 就是给用户指路去空气
        check(sideById['main-qcmdi-gA-0-delay'].title.indexOf('期望') < 0
          && sideById['main-qcmdi-gA-0-delay'].title.indexOf('重试') < 0
          && sideById['main-qcmdi-gA-0-delay'].title.indexOf('跳转') < 0,
          'DSL 关闭时超时格不再提 期望/重试/跳转',
          sideById['main-qcmdi-gA-0-delay'].title);
      }
      // 历史拼写：delayMs 仍然认（那一项的语义已变成超时，但改名会让按旧写法调用的人静默失效）
      const appliedLegacy = sbSide.qcmdApplyItemPatch('main', 'gA', 0, { delayMs: 8000 });
      check(JSON.stringify(appliedLegacy) === '["timeoutMs"]' && patched.timeout === 8000,
        '旧拼写 delayMs 仍然认，值按「超时」解读', JSON.stringify(patched));
      check(sbSide.qcmdApplyItemPatch('main', 'gA', 0, {}).length === 0,
        '没给字段时什么都不动（返回空数组，MCP 据此报 invalidParams）');
      // 组开关 / 折叠 / 移动（MCP 的 quickGroup 用的就是这几个）
      sbSide.setQcmdGroupFold('main', 'gA', true);
      check(sbSide.qcmdGroupById('main', 'gA').folded === true, 'setQcmdGroupFold(mid, gid, true) 折起来');
      sbSide.setQcmdGroupFold('main', 'gA', false);
      check(sbSide.qcmdGroupById('main', 'gA').folded === false, 'setQcmdGroupFold(mid, gid, false) 展开');
      sbSide.monitors.main.quickGroups = [
        { id: 'g1', name: '一', items: [{}] }, { id: 'g2', name: '二', items: [{}] },
        { id: 'g3', name: '三', items: [{}] }];
      sbSide.rebuildQcmdList('main');
      sbSide.qcmdMoveGroup('main', 'g3', 0);
      check(JSON.stringify(sbSide.monitors.main.quickGroups.map(g => g.id)) === '["g3","g1","g2"]',
        'qcmdMoveGroup：把第三组挪到最前（拖动与 MCP 共用这一条路）',
        JSON.stringify(sbSide.monitors.main.quickGroups.map(g => g.id)));
      check(sbSide.qcmdMoveGroup('main', 'g2', 1) === true && sbSide.monitors.main.quickGroups[1].id === 'g2',
        '挪到自己当前位置 = 无操作但仍返回 true');
      // 循环开关的前置检查（面板开关与 MCP 共用一份文案）
      sbSide.monitors.main.quickGroups = [{ id: 'gA', name: '第一组', items: [{ label: '', value: 'AT', seq: 0 }] }];
      sbSide.rebuildQcmdList('main');
      check(/没有顺序号大于 0 的指令/.test(sbSide.qcmdLoopRefusal('main') || ''),
        'qcmdLoopRefusal：没有任何 >0 的顺序号时给出原因', String(sbSide.qcmdLoopRefusal('main')));
      sbSide.monitors.main.quickGroups[0].items[0].seq = 1;
      check(sbSide.qcmdLoopRefusal('main') === null, '有条目可发时不再拒绝');
      sbSide.monitors.main.isConnected = false;
      check(/还没打开监控/.test(sbSide.qcmdLoopRefusal('main') || ''),
        '未连接时先报"还没打开监控"（与面板那颗开关同一句话）', String(sbSide.qcmdLoopRefusal('main')));
      sbSide.monitors.main.isConnected = true;
    }
    // ---------- 辅助读法（脏配置不许把循环带崩） ----------
    {
      check(sbSide.qcmdItemSeq({}) === 0 && sbSide.qcmdItemSeq({ seq: -5 }) === 0 && sbSide.qcmdItemSeq({ seq: '7' }) === 7,
        '顺序号读法：缺省/负数 = 0，字符串也认');
      check(sbSide.qcmdItemSeq({ seq: 999999 }) === 9999, '顺序号越界夹到上限');
      check(sbSide.qcmdItemTimeout({}) === 3000 && sbSide.qcmdItemTimeout({ timeout: 0 }) === 0
        && sbSide.qcmdItemTimeout({ timeout: 99999999 }) === 600000 && sbSide.qcmdItemTimeout({ timeout: 'abc' }) === 3000,
        '超时读法：缺省 3000 / 0 合法（= 这条不等响应）/ 超限夹住 / 非数字回缺省');
      check(sbSide.qcmdItemTimeout({ delay: 1000 }) === 1000
        && sbSide.qcmdItemTimeout({ timeout: 500, delay: 1000 }) === 500,
        '旧字段 delay 仍按「超时」读回来（老配置/老文件不丢值），新字段 timeout 优先');
      check(sbSide.qcmdItemExpect({}) === '' && sbSide.qcmdItemExpect({ expect: '  OK  ' }) === 'OK'
        && sbSide.qcmdItemExpect({ expect: new Array(200).join('x') }).length === 64,
        '期望读法：缺省空 / 去掉首尾空白 / 超长截到 64');
      check(sbSide.qcmdItemRetry({}) === 3 && sbSide.qcmdItemRetry({ retry: 0 }) === 0
        && sbSide.qcmdItemRetry({ retry: 99 }) === 10 && sbSide.qcmdItemRetry({ retry: 'x' }) === 3,
        '重试读法：缺省 3 / 0 = 不重发 / 超限夹到 10 / 非数字回缺省');
      // ★ 等回话的判据：**超时 > 0 且「期望」非空**（2026-10 用户报的 bug —— 没写期望却仍按
      //   内置 OK 判定，设备不回 OK 的指令全被判超时，整条链停在第一条上："只能发送一次"）
      checkDsl(sbSide.qcmdItemWaits({ timeout: 3000, expect: 'OK' }) === true
        && sbSide.qcmdItemWaits({ timeout: 3000 }) === false            // 没写期望 → 不等
        && sbSide.qcmdItemWaits({}) === false                           // 缺省超时 3000，仍不等
        && sbSide.qcmdItemWaits({ timeout: 0, expect: 'OK' }) === false // 超时 0 → 不等
        && sbSide.qcmdItemWaits({ timeout: 'abc', expect: 'OK' }) === true,
        '★ 等回话 ⇔ 超时 > 0 且「期望」非空（缺任何一头都不等）',
        JSON.stringify([[3000, 'OK'], [3000, ''], ['缺省', ''], [0, 'OK']]
          .map(p => p[0] + '/' + p[1] + '=' + sbSide.qcmdItemWaits({ timeout: p[0], expect: p[1] }))));
      // 这一条**只由一个判据说了算**：runOne 里不许再出现"只看超时"的老写法
      const runOneSrc = extractFunction('qcmdRunOne');
      check(/if \(!qcmdItemWaits\(it\)\)/.test(runOneSrc) && !/if \(!timeoutMs\)/.test(runOneSrc),
        '★ qcmdRunOne 用 qcmdItemWaits 分流（不再"只看超时"），不等回话的那一支不 arm',
        runOneSrc.slice(0, 120));
      // ★ 节奏由「超时」说了算：**不许**把不等回话的条目写死成固定间隔（20ms 只是"填 0"的兜底）
      check(/qcmdSleep\(timeoutMs > 0 \? timeoutMs : QCMD_LOOP_MIN_GAP_MS\)/.test(runOneSrc),
        '★ 不等回话时用这条自己的「超时」当间隔（0 才落回 QCMD_LOOP_MIN_GAP_MS 兜底）');
      check(/qcmd_hs_arm/.test(runOneSrc) && /qcmdWaitVerdict/.test(runOneSrc),
        '等回话的那一支仍然是 arm → send → 轮询（判定还是 Rust 那一份）');
      // ★ 不等回话的条目**一句提示都不给**（用户 2026-10 的两条要求，先后删掉了逐条那行
      //   "第 … 条已发出（…隔 3000ms…）"和开循环时那行"本次循环有 N 条没写「期望」"）
      check(!/qcmdLogFire|qcmdFireLogFlush|qcmdLoopNoWaitCount/.test(html),
        '★ 那两套"提示"连同它们的机器都删干净了（流水日志合并 / 不等回话计数），不留死代码',
        /qcmdLogFire|qcmdLoopNoWaitCount/.test(html) ? '还有残留' : '');
      // ★★ 循环发送在监视窗口里**一行都不写**（用户 2026-10 逐轮收紧的最终口径：
      //   "直接发送，不做任何提示" → "都需要删除"）：`qcmdLog` 已**整个删掉**，任何一处调用
      //   回来都会被这里抓住（等回话流水 / busy / 重发 / 跳转 / 收尾 / 跳过 全在内）。
      check(!/qcmdLog\(mid/.test(html),
        '★ 循环发送一行日志都不写：`qcmdLog` 已整个删掉（调用回来就 fail）',
        (html.match(/qcmdLog\(mid[^\n]*/g) || []).join(' | ') || '(一处都没有)');
      check(!/qcmdLog/.test(extractFunction('setQcmdLoop')),
        '★ `setQcmdLoop` 里一句日志都不写（开循环就是"直接发"，不提示）',
        extractFunction('setQcmdLoop').match(/qcmdLog[^\n]*/) || '');
      // 配了却不会生效的等待参数（重试 / 跳转 / 期望）要在导入时被数出来 → 提示一次
      const dw = sbSide.qcmdParseText([
        '| 顺序号 | 指令 | 超时(ms) | 期望 | 重试 |',
        '|---|---|---|---|---|',
        '| 1 | AT | 3000 |  | 3 |',        // 有重试、没期望 → 配了不生效
        '| 2 | AT+X | 3000 | OK | 3 |',     // 正常：等回话
        '| 3 | AT+Y | 0 | OK | 3 |',        // 超时 0 → 期望也白配
      ].join('\r\n'));
      checkDsl(dw.deadWaitCount === 2,
        '★ "配了却不生效"的等待参数被计数（导入时提示一次，不做静默 no-op）',
        String(dw.deadWaitCount));
      // 跳转（分支与循环）：取值归一化 —— '' = 下一条 / 'end' = 结束 / '数字' = 顺序号
      check(sbSide.qcmdGotoNorm('') === '' && sbSide.qcmdGotoNorm('下一条') === ''
        && sbSide.qcmdGotoNorm('next') === '' && sbSide.qcmdGotoNorm('-') === '',
        '跳转：留空 / 下一条 / next / - 都算"顺序走"（缺省）');
      check(sbSide.qcmdGotoNorm('结束') === 'end' && sbSide.qcmdGotoNorm('end') === 'end'
        && sbSide.qcmdGotoNorm('STOP') === 'end',
        '跳转：结束 / end / stop 都算"收尾"');
      check(sbSide.qcmdGotoNorm('7') === '7' && sbSide.qcmdGotoNorm(' 12 ') === '12'
        && sbSide.qcmdGotoNorm('0') === '' && sbSide.qcmdGotoNorm('99999') === '',
        '跳转：数字按顺序号认（0 与超界回落到"下一条"）',
        sbSide.qcmdGotoNorm('7') + '/' + sbSide.qcmdGotoNorm('0') + '/' + sbSide.qcmdGotoNorm('99999'));
      check(sbSide.qcmdGotoNorm('随便写的') === '' && sbSide.qcmdItemOkGoto({ okgoto: 'end' }) === 'end'
        && sbSide.qcmdItemErrGoto({ errgoto: '3' }) === '3',
        '跳转：认不出来的按"下一条"处理（导入时会提示一次，不静默改语义）');
      // 两列的表头驱动读入 + 原样写回
      const gp = sbSide.qcmdParseText([
        '| 顺序号 | 指令 | 成功跳转 | 失败跳转 |',
        '|---|---|---|---|',
        '| 1 | AT | 3 | end |',
        '| 2 | AT+X |  | 1 |',
      ].join('\r\n'));
      check(gp.items[0].okgoto === '3' && gp.items[0].errgoto === 'end'
        && sbSide.qcmdItemOkGoto(gp.items[0]) === '3' && gp.items[1].errgoto === '1'
        && gp.items[1].okgoto === undefined,
        '跳转两列按表头声明读进模型（没写的列不塞值）', JSON.stringify(gp.items));
      check(gp.gotoCount === 2, 'gotoCount 统计到两列都有人写（导入提示用）', String(gp.gotoCount));
      const gpOut = sbSide.qcmdBuildText(gp.blocks, 'md');
      check(/\| 1 \| AT \| 3 \| end \|/.test(gpOut) && /\| 2 \| AT\+X \|  \| 1 \|/.test(gpOut),
        '跳转两列原样写回（留空的格子还是空）', gpOut);
      const gpBad = sbSide.qcmdParseText('| 顺序号 | 指令 | 成功跳转 |\r\n|---|---|---|\r\n| 1 | AT | 乱写 |');
      check(gpBad.gotoUnknown === 1 && sbSide.qcmdItemOkGoto(gpBad.items[0]) === '',
        '认不出来的跳转值：计入 gotoUnknown（提示用），模型里落成"下一条"', JSON.stringify(gpBad.gotoUnknown));
      // 目标不存在时必须能被指出来（导入时提示、运行时降级）
      const gpWarnSetup = sbSide.monitors.main;
      sbSide.monitors['t-goto'] = { quickGroups: [{ id: 'gA', name: 'g', items: [
        { label: '', value: 'AT', seq: 1, okgoto: '9' }, { label: '', value: 'B', seq: 2 }] }] };
      const w = sbSide.qcmdGotoWarnings('t-goto');
      check(w.length === 1 && /顺序号 1/.test(w[0]) && /成功跳转=9/.test(w[0]),
        '跳转目标指向不存在的顺序号 → 能列出来（导入时提示、运行时按降级走）', JSON.stringify(w));
      delete sbSide.monitors['t-goto'];
      // 终止结论与文案（Rust 侧状态 → 前端结论；两个纯函数，异步状态机也走它们）
      check(sbSide.qcmdVerdictOf('ok') === 'ok' && sbSide.qcmdVerdictOf('err') === 'err'
        && sbSide.qcmdVerdictOf('timeout') === 'timeout' && sbSide.qcmdVerdictOf('idle') === 'stopped',
        '状态映射：ok / err / timeout 原样，idle（被 stop 掉）算 stopped');
      check(sbSide.qcmdVerdictOf('waiting') === '' && sbSide.qcmdVerdictOf('busy') === ''
        && sbSide.qcmdVerdictOf(undefined) === '',
        'busy / waiting / 认不出来的一律返回空 = 继续等（busy 绝不当作结论）');
      check(/超时终止/.test(sbSide.qcmdStopReasonOf('timeout', '「1. 初始化」顺序号 1 AT+RST', 3000, 3))
        && /3000ms/.test(sbSide.qcmdStopReasonOf('timeout', '「1. 初始化」顺序号 1 AT+RST', 3000, 3)),
        '超时终止文案里写明"哪一条 + 等了多久"', sbSide.qcmdStopReasonOf('timeout', 'X', 3000, 3));
      check(/连续 4 次收到 ERROR/.test(sbSide.qcmdStopReasonOf('err-exhausted', 'X', 3000, 3)),
        'ERROR 用尽的文案里写清重发次数（上限 + 1 次尝试）', sbSide.qcmdStopReasonOf('err-exhausted', 'X', 3000, 3));
      // ---- 循环的「停止说明」只弹窗、不进监视窗口（用户 2026-10："这种停止信息不要出现在监视窗口"）----
      // 起因：「[快速指令] 监控已断开，循环发送已停止」这类是**程序自己的状态**，混进输出区会被当成设备数据，
      // 而且经 `bufferPush` 还会灌进 MCP 日志中心。停止原因一律走 `stopQcmdLoop` 的弹窗。
      {
        const stopSrc = extractFunction('stopQcmdLoop');
        check(stopSrc && stopSrc.indexOf('qcmdLog') < 0 && /showToast\(reason/.test(stopSrc),
          '★ stopQcmdLoop 的停止说明只弹窗，不写监视窗口',
          stopSrc ? '(qcmdLog: ' + (stopSrc.indexOf('qcmdLog') >= 0) + ')' : '(没抽到 stopQcmdLoop)');
        // 那几种"自愈停止"的原因（掉线 / 发送失败 / 整轮空转 / 跳转死循环 / ERROR 用尽 / 超时）都不许再进日志
        const stopLogs = html.match(
          /qcmdLog\([^)]*'[^']*(?:循环发送已停止|循环已停止|已按终止处理|跳转次数超过上限|超时终止|错误终止)/g) || [];
        check(stopLogs.length === 0,
          '★ 自愈停止的几种原因都不许写进监视窗口（改由弹窗提示）',
          stopLogs.join(' | ') || '(一条都没有)');
      }
      check(sbSide.qcmdItemHex({}) === false && sbSide.qcmdItemHex({ hex: 1 }) === true, 'HEX 读法：非真值一律当关');
      check(sbSide.qcmdDigits('a01b2', 4) === '12' && sbSide.qcmdDigits('000') === '0' && sbSide.qcmdDigits(null) === '',
        '输入框只留数字（并去掉多余前导零，全 0 收敛成一个 0）');
    }

    // ---------- 循环发送：一条链 —— 组从上到下，组内按顺序号，发完一条等它自己的延时 ----------
    {
      const sent = [];
      const sentGroups = [];
      const loopToasts = [];
      const loopTimers = {};
      let loopTimerSeq = 0;
      sbSide.showToast = msg => loopToasts.push(String(msg));
      // stopQcmdLoop 会 invoke('qcmd_hs_stop') 收尾；沙箱给个最小桩（本段不验证它，异步段会验证）
      sbSide.invoke = () => ({ catch() {} });
      sbSideRef = sbSide;   // 沙箱在块作用域里，文件末尾那段异步断言要隔着作用域用它
      // 组模型：发一条 = (mid, gid, 组内下标)。记 gid 是为了能证明"按组的上下顺序走"
      sbSide.sendQcmdItem = (mid, gid, idx) => { sent.push(idx); sentGroups.push(gid); return Promise.resolve('ok'); };
      sbSide.setTimeout = (fn, ms) => { const id = ++loopTimerSeq; loopTimers[id] = { fn, ms }; return id; };
      sbSide.clearTimeout = id => { delete loopTimers[id]; };
      // 等回话那一拍的轮询 interval：本段只验证"开关状态/清理"，假的就够了（真行为在末尾异步段）
      const loopIntervals = {};
      sbSide.setInterval = (fn, ms) => { const id = ++loopTimerSeq; loopIntervals[id] = { fn, ms }; return id; };
      sbSide.clearInterval = id => { delete loopIntervals[id]; };
      const pendingCount = () => Object.keys(loopTimers).length;
      const runNextTimer = () => {
        const id = Object.keys(loopTimers)[0];
        if (id === undefined) return null;
        const t = loopTimers[id];
        delete loopTimers[id];
        t.fn();
        return t.ms;
      };
      const m = sbSide.monitors.main;

      m.quickCmds = [
        { label: '', value: 'AT+A', seq: 3 },
        { label: '', value: 'AT+B', seq: 0 },
        { label: '', value: 'AT+C', seq: 1 },
        { label: '', value: 'AT+D', seq: 2, timeout: 500 },
      ];
      check(JSON.stringify(sbSide.qcmdLoopPlan('main').map(s => s.ii)) === '[2,3,0]',
        '计划 = 顺序号 > 0 的条目，按顺序号从小到大（顺序号 0 的不进列表）',
        JSON.stringify(sbSide.qcmdLoopPlan('main').map(s => s.ii)));

      // 前置条件不满足 → 当场拒绝，且开关留在关闭态
      m.isConnected = false;
      check(sbSide.toggleQcmdLoop('main') === false && !sbSide.qcmdLoopRunning('main')
        && /还没打开监控/.test(loopToasts[0] || ''),
        '没开监控时拒绝开循环发送，并说明原因', loopToasts.join('|'));
      m.isConnected = true;
      m.quickCmds.forEach(q => { q.seq = 0; });
      loopToasts.length = 0;
      check(sbSide.toggleQcmdLoop('main') === false && /顺序号大于 0/.test(loopToasts[0] || ''),
        '一条顺序号 > 0 的都没有时拒绝开启（不是"开着但什么都不发"）', loopToasts.join('|'));
      check(pendingCount() === 0, '被拒绝时不留定时器');

      // 打开/关闭的**开关状态**（发送时序是异步的：arm → send → 等回话，
      // 所以"发了哪几条、什么时候重发"由文件末尾那段真状态机断言负责）
      m.quickCmds[2].seq = 1; m.quickCmds[3].seq = 2; m.quickCmds[0].seq = 3;
      loopToasts.length = 0;
      check(sbSide.toggleQcmdLoop('main') === true && sbSide.qcmdLoopRunning('main'), '点一下打开循环发送');
      check(sideById['main-btnQcmdLoop'].classList.contains('on')
        && sideById['main-btnQcmdLoop'].title === sbSide.QCMD_LOOP_TITLE_ON,
        '开启后开关填色，提示改成「进行中：点击停止」');
      check(sideById['main-btnQcmdSide'].classList.contains('loop')
        && sideById['main-btnQcmdSide'].title.indexOf('循环发送进行中') >= 0,
        '折叠条也挂上运行标记与提示（分栏折起来时循环不会停，得有可见信号）',
        sideById['main-btnQcmdSide'].title);
      check(sbSide._qcmdLoopBusy['main'] === true,
        '打开后立刻进入"发出去等回话"的状态（重入闸落下：一次只跑一条）');

      // 用户主动关：定时器 / 轮询 interval / 重入闸一起收干净
      sbSide._qcmdLoopTimers['main'] = 111;
      sbSide._qcmdHsPoll['main'] = 222;
      check(sbSide.toggleQcmdLoop('main') === false && !sbSide.qcmdLoopRunning('main'), '再点一下关闭');
      check(!sbSide._qcmdLoopTimers['main'] && !sbSide._qcmdHsPoll['main'] && !sbSide._qcmdLoopBusy['main'],
        '关闭时把定时器、轮询 interval、重入闸一起收干净（不留悬挂状态）');
      check(!sideById['main-btnQcmdLoop'].classList.contains('on')
        && sideById['main-btnQcmdLoop'].title === sbSide.QCMD_LOOP_TITLE_OFF,
        '关闭后开关恢复常态，提示改回「已关闭」');
      check(!sideById['main-btnQcmdSide'].classList.contains('loop')
        && sideById['main-btnQcmdSide'].title.indexOf('循环发送进行中') < 0,
        '停止后折叠条标记与提示都清掉', sideById['main-btnQcmdSide'].title);

      // 掉线自愈 / "跑到一半列表里再没有可发条目" 都要先真的发一条才看得到，
      // 所以放到文件末尾那段真状态机断言里（那一段用真 Promise，能 await 到结果）。
      m.isConnected = true;

      // 从文件重载：发送参数按"指令内容"带回来（外部文件里没有这几列）
      m.quickCmds = [{ label: '', value: 'AT+GMR', seq: 2, timeout: 250, hex: true }, { label: '', value: 'AT+RST' }];
      const parsed = sbSide.qcmdParseText('| AT+GMR |\r\n| AT+RST |\r\n| AT+NEW |');
      sbSide.qcmdCarryItemPrefs('main', parsed.items);
      check(parsed.items[0].seq === 2 && parsed.items[0].timeout === 250 && parsed.items[0].hex === true,
        '重载时按指令内容带回顺序号/超时/HEX（这几项只存在 config.json，不污染用户文件）',
        JSON.stringify(parsed.items[0]));
      check(parsed.items[1].seq === undefined && parsed.items[1].hex === undefined,
        '没配过的条目保持干净（不写脏字段进模型）');
      check(parsed.items[2].seq === undefined, '文件里新出现的指令没有历史设置，回到默认');

      // 反过来：这三项绝不能混进写回用户文件的内容里（文件里只有名称/指令 + 原本的额外列）
      m.quickCmds = [{ label: '查版本', value: 'AT+GMR', seq: 2, timeout: 250, hex: true }];
      m._qcmdBlocks = null;
      const fileText = sbSide.qcmdCurrentText('main');
      check(fileText.indexOf('250') < 0 && fileText.indexOf('hex') < 0 && fileText.indexOf('| 2 |') < 0,
        '顺序号/超时/HEX 不会写进用户的指令文件（改文件格式会毁掉手写的备注列）', fileText);

      // 收尾：恢复成"默认 5 条"，后面的导入/写回断言依赖它
      m.quickCmds = [];
      for (let i = 0; i < 5; i++) m.quickCmds.push({ label: '', value: '', seq: 0, timeout: 3000, hex: false });
      m._qcmdBlocks = null;
      m.isConnected = false;
    }

  // ---------- 快速指令外部文件：导入 / 导出 / 写回（文件即存储） ----------
  {
    // 复用上面的沙箱（同一个 monitors / DOM / 函数实例），把缺的东西补齐。
    // invoke 用"同步 thenable"替身：真 Promise 的微任务会让断言跑在回调之前，测不到结果。
    const invokeCalls = [];
    let invokeHandler = () => null;
    const okThen = v => ({ then: f => okThen(f ? f(v) : v), catch: () => okThen(v) });
    const errThen = e => ({ then: () => errThen(e), catch: f => { f(e); return okThen(undefined); } });
    const toasts = [];
    const timers = {};
    let timerSeq = 0;
    sbSide.invoke = (cmd, args) => {
      invokeCalls.push({ cmd: cmd, args: args });
      const r = invokeHandler(cmd, args);
      return (r && r.__err) ? errThen(r.__err) : okThen(r);
    };
    sbSide.showToast = (msg, type) => { toasts.push({ msg: String(msg), type: type }); };
    sbSide.setTimeout = fn => { const id = ++timerSeq; timers[id] = fn; return id; };
    sbSide.clearTimeout = id => { delete timers[id]; };
    const runTimers = () => Object.keys(timers).forEach(id => { const fn = timers[id]; delete timers[id]; fn(); });
    const pendingTimers = () => Object.keys(timers).length;
    const lastInvoke = cmd => {
      for (let i = invokeCalls.length - 1; i >= 0; i--) if (invokeCalls[i].cmd === cmd) return invokeCalls[i];
      return null;
    };

    // ---- 解析：Markdown 表格（注释/空行/表头/分隔行都要原样留着） ----
    const mdText = [
      '# Ai-WB2 出厂检查（固件 2.3.1）',
      '',
      '| 名称 | 指令 |',
      '|---|---|',
      '| 查版本 | AT+GMR |',
      '| 连接 AP | AT+CWJAP="ssid","pass" |',
      '',
      '# 只发指令的一列写法',
      '| AT+RST |',
    ].join('\r\n');
    const md = sbSide.qcmdParseText(mdText);
    check(md.style === 'md', 'Markdown 表格识别为 md 载体', md.style);
    check(md.items.length === 3 && md.items[0].label === '查版本' && md.items[0].value === 'AT+GMR',
      '表格行解析成 名称/指令', JSON.stringify(md.items[0]));
    check(md.items[1].value === 'AT+CWJAP="ssid","pass"',
      '⚠️ 逗号不当分隔符：AT+CWJAP="ssid","pass" 保持完整一条', md.items[1].value);
    check(md.items[2].label === 'AT+RST' && md.items[2].value === 'AT+RST',
      '只有一列时名称取指令本身', JSON.stringify(md.items[2]));
    check(md.skipped.length === 0, '正常文件不该有跳过行', JSON.stringify(md.skipped));
    check(sbSide.qcmdBuildText(md.blocks, md.style) === mdText,
      '往返保真：build(parse(x)) === x（注释/空行/表头/分隔行都在原位）');
    const md2 = sbSide.qcmdParseText('| 重启 | AT+RST | 备注甲 |\r\n| 竖线 | A\\|B |');
    const md2Items = md2.blocks.filter(b => b.kind === 'item');
    check(md2Items[0].cells[2] === '备注甲' && sbSide.qcmdBuildText(md2.blocks, 'md').indexOf('备注甲') >= 0,
      '第三个列（备注等额外列）原样保留并写回');
    check(md2.items[1].value === 'A|B' && sbSide.qcmdBuildText(md2.blocks, 'md').indexOf('A\\|B') >= 0,
      '单元格内的竖线按 Markdown 规范转义（读回来是 A|B）');
    check(sbSide.qcmdBuildText(md2.blocks, 'md').indexOf('| AT+RST | AT+RST |') < 0,
      '原本只写了一列的行不会被写回时复制成两列');

    // ---- 表头驱动：顺序号 / 延时 / HEX 三列（**表头写了列名才认**，绝不按列号硬塞） ----
    {
      const pText = [
        '| 名称 | 指令 | 备注 | 顺序号 | 延时(ms) | HEX |',
        '|---|---|---|---|---|---|',
        '| 查版本 | AT+GMR | 甲的备注 | 2 | 500 | hex |',
        '| 重启 | AT+RST | 乙 | 1 |  | 0 |',
      ].join('\r\n');
      const p = sbSide.qcmdParseText(pText);
      check(p.cols && p.cols.seq === 3 && p.cols.delay === 4 && p.cols.hex === 5,
        '表头认出了三列（顺序号 / 延时(ms) → 按超时读 / HEX）', JSON.stringify(p.cols));
      check(p.cols.timeout === undefined && p.legacyTimeoutCol === true,
        '★旧列名「延时」按「超时」解读，并记下一笔（导入时要提示一次 —— 不做静默语义变更）',
        JSON.stringify({ timeout: p.cols.timeout, legacy: p.legacyTimeoutCol }));
      check(p.items[0].seq === 2 && p.items[0].timeout === 500 && p.items[0].hex === true,
        '第一行三项都读进模型（500 = 这一条最多等 500ms）', JSON.stringify(p.items[0]));
      check(p.items[1].seq === 1 && sbSide.qcmdItemTimeout(p.items[1]) === 3000 && p.items[1].hex === false,
        '超时格留空 → 有效值缺省 3000；HEX 写 0 → 关', JSON.stringify(p.items[1]));
      check(p.items[1].timeout === undefined,
        '留空的格子**不往模型里塞值**（写回时那一格还是空的，不硬写 3000 进用户的表）',
        String(p.items[1].timeout));
      check(p.items[0].value === 'AT+GMR' && p.items[1].value === 'AT+RST', '指令列照旧');
      check(sbSide.qcmdBuildText(p.blocks, 'md') === pText, '三列表格往返保真（备注列也在原位）');
      // 改参数 → 写回只动对应那几格，备注一字不动
      p.items[0].seq = 7; p.items[0].hex = false; p.items[1].timeout = 250;
      const pOut = sbSide.qcmdBuildText(p.blocks, 'md');
      check(/\| 查版本 \| AT\+GMR \| 甲的备注 \| 7 \| 500 \| false \|/.test(pOut),
        '写回按列原位更新（顺序号 7、HEX→false），备注列一字不动', pOut.split('\r\n')[2]);
      check(/\| 重启 \| AT\+RST \| 乙 \| 1 \| 250 \| 0 \|/.test(pOut),
        '超时改 250 只动那一格；没碰的 HEX 格保持用户写的 `0`（不被规范化成 text）',
        pOut.split('\r\n')[3]);
      // 列名别名
      const alias = sbSide.qcmdParseText('| 指令 | 序号 | 延迟 | 十六进制 |\r\n| AT+GMR | 3 | 800 | 是 |');
      check(alias.cols && alias.cols.value === 0 && alias.cols.seq === 1 && alias.cols.delay === 2 && alias.cols.hex === 3,
        '列名别名（序号/延迟/十六进制）也认', JSON.stringify(alias.cols));
      check(alias.items[0].seq === 3 && alias.items[0].timeout === 800 && alias.items[0].hex === true
        && alias.items[0].label === 'AT+GMR',
        '别名表头下的值照读（旧名「延迟」同样按超时读）；没有名称列时名称取指令本身', JSON.stringify(alias.items[0]));
      // 危险列名：`编号`/`no` 这种很可能是用户自己的 ID 列 —— 认错就会把 A1 改写成 0
      const risky = sbSide.qcmdParseText('| 指令 | 编号 |\r\n| AT+GMR | A1 |');
      check(risky.items.length === 1 && risky.items[0].seq === undefined && risky.items[0].hex === undefined,
        '「编号」不当顺序号认（认错会把 A1 改写成 0）', JSON.stringify(risky.items));
      check(/^\| AT\+GMR \| A1 \|$/m.test(sbSide.qcmdBuildText(risky.blocks, 'md')),
        '那一列（用户的 ID/备注）原样保留', sbSide.qcmdBuildText(risky.blocks, 'md'));
      // 写回**不擅自补列**：表头没写这三列，写回就一字不多
      const noParam = sbSide.qcmdParseText('| 名称 | 指令 |\r\n| 查版本 | AT+GMR |');
      noParam.items[0].seq = 3; noParam.items[0].hex = true; noParam.items[0].timeout = 50;
      check(sbSide.qcmdBuildText(noParam.blocks, 'md') === '| 名称 | 指令 |\r\n| 查版本 | AT+GMR |',
        '挂载文件表头没这三列 → 写回绝不擅自加列（用户的表结构由用户定）',
        sbSide.qcmdBuildText(noParam.blocks, 'md'));
      // 新增条目：沿用表头声明的列（不然写回会把表格撑歪）
      const parsedIns = sbSide.qcmdParseText('| 指令 | 顺序号 | 延时(ms) | HEX |\r\n|---|---|---|---|\r\n| AT+GMR | 1 | 500 | hex |');
      sbSide.monitors['t-x'] = { _qcmdBlocks: parsedIns.blocks, _qcmdCols: parsedIns.cols, quickCmds: [] };
      sbSide.qcmdInsertItemBlock('t-x', 0, { label: '', value: 'AT+NEW' });   // 组键 0 = 文件里第一张表
      const insOut = sbSide.qcmdBuildText(sbSide.monitors['t-x']._qcmdBlocks, 'md');
      check(/\| AT\+NEW \| 0 \| 3000 \| false \|/.test(insOut),
        '新条目按表头的列补齐（0 / 3000 / false），表格不会被撑歪', insOut.split('\r\n').pop());
      delete sbSide.monitors['t-x'];
    }

    // ---- 导出：**一组一张表**（自包含快照；导出→导入不丢循环配置） ----
    {
      const items = [
        { label: '', value: 'AT+GMR', seq: 2, timeout: 500, hex: true },
        { label: '', value: 'AT+RST', seq: 1 },
      ];
      const groups = [{ name: '循环 1', items: items }];
      // 走**真实导出路径**（withHelp=true）：导出物开头有一段注释形式的说明与案例。
      const prep = sbSide.qcmdExportPrep(groups, 'md', true);
      const txt = sbSide.qcmdBuildText(prep.blocks, prep.style);
      const txtLines = txt.split('\r\n');
      check(txt.indexOf('# 【表格案例】') >= 0 && txt.indexOf('# 【DSL 案例】') >= 0
        && txt.indexOf('# 【HEX 案例】') >= 0,
        '导出物自带**注释形式**的案例（表格 / DSL / HEX）—— 打开这份文件就等于拿到一份语法说明，'
        + '不必再去翻 doc/QUICK_CMDS.md');
      // 用户 2026-09 问过"DSL 没有判断功能吗？" —— 说明光在表格里带上那两列不够：
      // 得有**一段专门讲判断与分支**的案例，并且把"期望是整行相等"这个坑点明。
      check(txt.indexOf('# 【判断与分支案例】') >= 0
        && /整行完全相等/.test(txt) && /string_contains/.test(txt),
        '★ 导出物专门讲了**判断与分支**（期望=条件、成功/失败跳转=分支出口），并点明"整行相等"这个坑',
        '判断段存在: ' + (txt.indexOf('# 【判断与分支案例】') >= 0));
      check(txtLines[0].charAt(0) === '#',
        '说明整段都以 `#` 开头（解析端只认"单个 # = 注释"，`##` 及以上才是组抬头）', txtLines[0]);
      // 抬头与表头要**跳过注释段**再找
      const headAt = txtLines.findIndex((l) => /^## 循环 1$/.test(l));
      check(headAt >= 0
        && /^\| 顺序号 \| 指令 \| 超时\(ms\) \| HEX \| 期望 \| 重试 \| 成功跳转 \| 失败跳转 \|$/.test(txtLines[headAt + 1]),
        '注释段之后才是"一组一段"：`## 组名` 抬头 + 这张表的表头（自包含：超时/期望/重试/跳转都在）',
        txtLines.slice(Math.max(0, headAt - 1), headAt + 1).join(' / '));
      check(/\| 2 \| AT\+GMR \| 500 \| true \|/.test(txt) && /\| 1 \| AT\+RST \| 3000 \| false \|/.test(txt),
        '每一行都是真值（超时缺省写全 3000 / HEX 缺省 false；HEX 是布尔字面 true/false）', txt);
      // 导出的**默认文件名按监视器区分**：WSL 分栏/额外分栏/蓝牙内嵌各有自己的一份列表，
      // 一律叫 quick-cmds.md 的话，"连点两次导出、都存到同一目录"就会第二次盖掉第一次；
      // 而导出是**直接写文件**（不走写回的哈希冲突检测），盖到别人挂载的文件上就是当场换内容。
      check(sbSide.qcmdExportBaseName('main') === 'quick-cmds'
        && sbSide.qcmdExportBaseName('wsl') === 'quick-cmds-wsl'
        && sbSide.qcmdExportBaseName('wsl-2') === 'quick-cmds-wsl-2'
        && sbSide.qcmdExportBaseName('extra-1') === 'quick-cmds-extra-1'
        && sbSide.qcmdExportBaseName('ble-mon') === 'quick-cmds-ble-mon',
        '导出的默认名按监视器区分（main 保持老名字 quick-cmds）',
        ['main', 'wsl', 'wsl-2', 'extra-1', 'ble-mon'].map(x => sbSide.qcmdExportBaseName(x)).join(','));
      check(sbSide.qcmdExportBaseName(null) === 'quick-cmds' && sbSide.qcmdExportBaseName('') === 'quick-cmds',
        'mid 缺失时回落到老名字（不许出现 `quick-cmds-.md` 这种怪文件名）',
        String(sbSide.qcmdExportBaseName(null)) + '/' + String(sbSide.qcmdExportBaseName('')));
      check(sbSide.qcmdExportBaseName('a/b:c') === 'quick-cmds-a-b-c',
        'mid 里的非法字符换成 -（文件名安全）', sbSide.qcmdExportBaseName('a/b:c'));
      // ★ 反向纪律：说明段**只进导出物**。`qcmdCurrentText` 是"把当前列表拼成文本去**写回用户
      // 挂载的文件**"那条路 —— 它要是也带上几十行说明，就是往用户的表里塞垃圾。
      const curSrc = extractFunction('qcmdCurrentText');
      check(/qcmdExportPrep\(groups, style\)/.test(curSrc) && !/withHelp/.test(curSrc),
        '★ 写回路径（qcmdCurrentText）**不给** withHelp —— 说明段只进导出物，不进用户挂载的文件',
        curSrc.indexOf('withHelp') >= 0 ? '它带上了 withHelp' : '');
      const exSrc = extractFunction('qcmdExportFile');
      check(/qcmdExportBaseName\(mid\) \+ '\.'/.test(exSrc) && /qcmdFileMountedBy\(res\.path, mid\)/.test(exSrc),
        '导出走监视器专属默认名，且导出后检查"是不是盖了别人挂载的文件"（盖上就说清）');
      const back = sbSide.qcmdParseText(txt);
      check(back.items.length === 2 && back.items[0].seq === 2 && back.items[0].timeout === 500 && back.items[0].hex === true
        && back.items[1].seq === 1 && back.items[1].timeout === 3000 && back.items[1].hex === false,
        '导出的文件回读 = 原样（导出→导入往返，循环配置不丢）', JSON.stringify(back.items));
      check(back.groups.length === 1 && back.groups[0].name === '循环 1',
        '回读时 `## 抬头` 认成组名（文件里的表 = 面板里的组）', JSON.stringify(back.groups.map(g => g.name)));
      check(back.cols && back.cols.seq !== undefined && back.cols.timeout !== undefined && back.cols.hex !== undefined,
        '回读时三列都被认出来（不用再靠"按内容带回来"兜）', JSON.stringify(back.cols));
      // 导出的副本**不带「名称」列**：面板里没有名称入口，文件就该与面板一一对应
      // （用户 2026-09 报的"指令文件的内容没有和前端对应上"：文件里冒出一列 指令4/5/6/7，
      //  面板上根本没有这一栏）。挂载文件自己的名称列由**写回**路径保留，不受影响
      const withLabel = sbSide.qcmdBuildText(
        sbSide.qcmdExportPrep([{ name: '循环 1', items: [{ label: '查版本', value: 'AT+GMR', seq: 1 }] }], 'md').blocks, 'md');
      check(/^\| 顺序号 \| 指令 \| 超时\(ms\) \| HEX \| 期望 \| 重试 \| 成功跳转 \| 失败跳转 \|$/.test(withLabel.split('\r\n')[1]),
        '即使条目里还留着名称（从老文件读进来的），导出也不带名称列',
        withLabel.split('\r\n')[1]);
      check(!/查版本/.test(withLabel), '那个名称不会出现在导出物里');
      // 行数必须与面板对得上：**空条目也占一行**（用户报的正是"面板 7 行、文件只有 4 行"）
      const blankItems = [{ label: '指令1', value: '' }, { label: '', value: '' }, { label: '', value: 'AT+RST' }];
      const blankTxt = sbSide.qcmdBuildText(
        sbSide.qcmdExportPrep([{ name: '循环 1', items: blankItems }], 'md').blocks, 'md');
      check(blankTxt.split('\r\n').length === 3 + 3,
        '导出的行数 = 抬头 + 表头 + 分隔行 + **每条一行**（空条目也占一行，不跳）',
        String(blankTxt.split('\r\n').length));
      check(/^\| 0 \|  \| 3000 \| false \|/m.test(blankTxt),
        '空条目的那一行写全缺省值（0 / 3000 / false），回来还是"一条"', blankTxt);
      // 导出→导入：连空条目一起原样回来（否则又是"对不上"）
      const backBlank = sbSide.qcmdParseText(blankTxt);
      check(backBlank.items.length === 3 && backBlank.items[1].value === '' && backBlank.items[1].seq === 0,
        '导出→导入：条数不变（参数格有值的空条目行不会被丢掉）',
        JSON.stringify(backBlank.items.map(i => i.value)));
      const tsv = sbSide.qcmdBuildText(sbSide.qcmdExportPrep(groups, 'tsv').blocks, 'tsv');
      check(/^## 循环 1$/.test(tsv.split('\r\n')[0])
        && /^顺序号\t指令\t超时\(ms\)\tHEX\t期望\t重试\t成功跳转\t失败跳转$/.test(tsv.split('\r\n')[1]),
        'TSV 导出同样带抬头与各列（且没有多余的 Markdown 分隔行）', tsv.split('\r\n').slice(0, 2).join(' / '));
      check(!/\|---/.test(tsv), 'TSV 里不掺 Markdown 分隔行');
      // 多组：两组 → 两张表，中间空一行；回读要认回两个组
      const two = sbSide.qcmdBuildText(sbSide.qcmdExportPrep(
        [{ name: '初始化', items: [{ label: '', value: 'AT' }] },
         { name: '轮询', items: [{ label: '', value: 'AT+CIFSR' }] }], 'md').blocks, 'md');
      check(/## 初始化/.test(two) && /## 轮询/.test(two) && two.indexOf('## 初始化') < two.indexOf('## 轮询'),
        '多组导出：按组的上下顺序写出多张表', two);
      const twoBack = sbSide.qcmdParseText(two);
      check(twoBack.groups.length === 2 && twoBack.groups[0].name === '初始化' && twoBack.groups[1].name === '轮询'
        && twoBack.groups[0].items.length === 1 && twoBack.groups[1].items[0].value === 'AT+CIFSR',
        '多组往返：组序、组名、各组的内容都对得上',
        JSON.stringify(twoBack.groups.map(g => g.name + ':' + g.items.length)));
      // 纯指令行载体：没有非默认参数就保持原样，有参数才升级成表格
      const plainItems = [{ label: '', value: 'AT' }, { label: '', value: 'AT+GMR' }];
      check(sbSide.qcmdItemHasParams(plainItems[0]) === false && sbSide.qcmdItemHasParams(items[0]) === true,
        'qcmdItemHasParams 认得出"有没有非默认参数"');
    }

    // ---- 格式文档：doc/QUICK_CMDS.md 必须把关键规则写清楚（写文档最容易漏的就是这几条） ----
    {
      const docPath = path.join(__dirname, '..', 'doc', 'QUICK_CMDS.md');
      const doc = fs.existsSync(docPath) ? fs.readFileSync(docPath, 'utf8') : '';
      check(doc.length > 2000, 'doc/QUICK_CMDS.md 存在（面向使用者的文件格式说明）', String(doc.length));
      // 别名表：文档里得真的列出认得的列名（否则用户只能猜）
      const aliases = ['顺序号', '超时', 'HEX', 'cmd', 'command', 'timeout', 'delay', 'interval', 'order', 'seq'];
      check(aliases.every(a => doc.indexOf(a) >= 0), '文档列出了认得的列名/别名',
        aliases.filter(a => doc.indexOf(a) < 0).join(',') || '(全都有)');
      // 三件最容易踩的事：不认 ID 列、表头驱动、写回不擅自补列
      check(/编号/.test(doc) && /(不认|不识别|刻意)/.test(doc),
        '文档写明 `编号`/`no`/`num`/`index` 这类列**不认**（认错就丢数据）');
      check(/两个及以上 `#`/.test(doc) && /单个 `#`/.test(doc),
        '文档写明分组规则：≥2 个 `#` 是组抬头、单个 `#` 仍是注释');
      check(/不擅自补列/.test(doc) && /只保存在本机配置里/.test(doc),
        '文档写明"写回不擅自补列、这三项只存本机配置"');
      check(/256 KB/.test(doc) && /500/.test(doc) && /4096/.test(doc),
        '文档写明上限（256 KB / 500 条 / 4096 字符）');
      check(/true/.test(doc) && /false/.test(doc) && /宽容/.test(doc),
        '文档写明 HEX 列读写口径（读宽容、写回 true/false）');
      // 「期望」的匹配语义是最容易误解的一处（用户 2026-09 就是问到判断功能时暴露的）：
      // 它是**整行完全相等**、不是包含 —— 不写清，用户会以为填 `ERROR:5` 能匹配 `+CME ERROR:5`。
      check(/整行完全相等/.test(doc) && /string_contains/.test(doc),
        '★ 文档写明「期望」是**整行完全相等**（不是包含），并指向工作流规则的 `string_contains`');
      // ★ 2026-10 的口径：「期望」同时是"要不要等回话"的开关 —— 面向使用者的文档里必须写清，
      // 否则用户会照着老文档以为"留空 = 只用内置的 OK"，然后困惑于"为什么它不等回话/只发一次"
      check(/「期望」留空 = 不校验回话/.test(doc) && /超时 > 0/.test(doc),
        '★ 文档写明「期望」留空 = 这条不等回话（等回话 ⇔ 期望非空 且 超时 > 0）');
      check(/配了[\s\S]{0,40}不会生效|不会生效[\s\S]{0,40}配了/.test(doc),
        '★ 文档写明"配了却不生效"的等待参数（静默 no-op 比报错更坑）');
      // 导出物是"打开就能看懂的模板"：这条新口径也得写在里面（它同时是最常被打开的那份说明）
      const helpSrc = extractFunction('qcmdHelpComment');
      check(/留空 = 不校验回话/.test(helpSrc) && /没写「期望」= 不校验回话，它就是/.test(helpSrc),
        '★ 导出物的注释说明里也写明"「期望」留空 = 不校验回话，赶「超时」当间隔"');
    }
    // ---- 跨端：AI 只认协议里传过去的那四个通道，工具描述必须把新口径说出来 ----
    {
      const proto = fs.readFileSync(path.join(root, 'src-tauri', 'src', 'mcp', 'protocol.rs'), 'utf8');
      const quickDef = /"name": "serial_quick_cmd"[\s\S]*?"additionalProperties": false/.exec(proto);
      const def = quickDef ? quickDef[0] : '';
      check(/没写成功词的条目不等回应，此时 `timeoutMs` 就是/.test(def),
        '★ MCP 主描述写明"没写成功词 → 不等回应，`timeoutMs` 变成间隔"（AI 看不到 doc/ 下的文档）',
        def.length ? '' : '没抓到 serial_quick_cmd 的定义');
      checkDsl(/留空 = 这条\*\*不等回应\*\*/.test(def),
        '★ `expect` 字段描述写明了"留空 = 这条不等回应"');
      checkDsl(/没写 `expect` 时[\s\S]{0,40}?间隔/.test(def),
        '★ `timeoutMs` 字段描述写明了"没写 expect 时它就是间隔"');
    }
    // ---- YAML / TOML 文件头（front matter）：原样保留，且**不能**被当成指令 ----
    const fmText = [
      '---',
      'title: Ai-WB2 出厂检查',
      'baud: 115200',
      '---',
      '| 名称 | 指令 |',
      '|---|---|',
      '| 查版本 | AT+GMR |',
    ].join('\r\n');
    const fm = sbSide.qcmdParseText(fmText);
    check(fm.items.length === 1 && fm.items[0].value === 'AT+GMR',
      'YAML front matter 不会被误读成指令（曾经会多出 "baud: 115200" 这种假指令）',
      fm.items.length + ' 条: ' + fm.items.map(i => i.value).join(' | '));
    check(fm.frontKeys.join(',') === 'title,baud', '文件头的 key 被读出来（用于"暂不生效"提示）', fm.frontKeys.join(','));
    check(sbSide.qcmdBuildText(fm.blocks, fm.style) === fmText, '文件头往返保真（写回时一字不动）');
    const fmT = sbSide.qcmdParseText('+++\r\ntitle = "x"\r\n+++\r\nAT+GMR');
    check(fmT.items.length === 1 && fmT.items[0].value === 'AT+GMR' && fmT.frontKeys.indexOf('title') >= 0,
      'TOML 风格 +++ 文件头同样支持（key 也认 = 号）', fmT.frontKeys.join(','));
    const fmOpen = sbSide.qcmdParseText('---\r\nAT+GMR');
    check(fmOpen.frontUnclosed === true && fmOpen.items.length === 1 && fmOpen.items[0].value === 'AT+GMR',
      '文件头没收尾时只吃掉第一行（不能把整份文件当头部吞掉）',
      JSON.stringify({ unclosed: fmOpen.frontUnclosed, items: fmOpen.items.length }));

    // ---- 解析：TSV 与纯指令行 ----
    const tsv = sbSide.qcmdParseText('名称\t指令\r\n查版本\tAT+GMR');
    check(tsv.style === 'tsv' && tsv.items.length === 1 && tsv.items[0].label === '查版本',
      'TSV 识别为 tsv 载体（表头行跳过）', tsv.style);
    const linesText = 'AT\r\nAT+GMR\r\n# 注释\r\nAT+RST';
    const lines = sbSide.qcmdParseText(linesText);
    check(lines.style === 'lines' && lines.items.length === 3 && lines.items[1].label === 'AT+GMR',
      '纯指令行识别为 lines 载体，名称取指令本身', lines.style);
    check(sbSide.qcmdBuildText(lines.blocks, 'lines') === linesText, '纯指令行文件往返保真');

    // ---- 上限：条目数、名称、指令长度都要"跳过并说清楚" ----
    const many = [];
    for (let i = 0; i < sbSide.QCMD_FILE_MAX_ITEMS + 3; i++) many.push('AT+' + i);
    const bigParsed = sbSide.qcmdParseText(many.join('\r\n'));
    check(bigParsed.items.length === sbSide.QCMD_FILE_MAX_ITEMS && bigParsed.skipped.length === 3,
      '超过条目上限的部分被跳过并计数（不静默丢弃）',
      bigParsed.items.length + '/' + bigParsed.skipped.length);
    const longParsed = sbSide.qcmdParseText(
      '| ' + 'L'.repeat(sbSide.QCMD_FILE_MAX_LABEL + 10) + ' | ' + 'V'.repeat(sbSide.QCMD_FILE_MAX_VALUE + 10) + ' |');
    check(longParsed.items[0].label.length === sbSide.QCMD_FILE_MAX_LABEL &&
          longParsed.items[0].value.length === sbSide.QCMD_FILE_MAX_VALUE && longParsed.skipped.length === 2,
      '超长名称/指令被截断，并各记一条跳过原因', JSON.stringify(longParsed.skipped));

    // ---- 跨端一致：quick* 的每个 action，Rust 发的 op 名与前端的分支必须一一对上 ----
    // （"后端发了、前端没有"会静默失败，而两边各自测自己那一半时全是绿的）
    {
      const proto = fs.readFileSync(path.join(root, 'src-tauri', 'src', 'mcp', 'protocol.rs'), 'utf8');
      const ops = ['quickList', 'quickRun', 'quickLoop', 'quickAdd', 'quickUpdate', 'quickRemove', 'quickGroup'];
      const missingRust = ops.filter(op => proto.indexOf('"' + op + '"') < 0);
      const missingFe = ops.filter(op => html.indexOf("action === '" + op + "'") < 0);
      check(missingRust.length === 0, 'Rust 侧认得全部 quick* op', missingRust.join(',') || '(全都有)');
      check(missingFe.length === 0, '前端 mcpSerialOp 对每个 quick* op 都有分支', missingFe.join(',') || '(全都有)');
      check(/serial_quick_cmd[\s\S]{0,1200}Some\("add"\)/.test(proto) && /Some\("group"\)/.test(proto),
        'Rust 的 action → op 映射在（add/group/loop/update/remove）');
    }
    // ---- BLE 语义层（MCP 的 ble_* 工具）：前端分支、危险动作、跨端对齐 ----
    {
      const proto = fs.readFileSync(path.join(root, 'src-tauri', 'src', 'mcp', 'protocol.rs'), 'utf8');
      check(/if \(op === 'ble'\) return mcpBleOp\(payload\)/.test(html) && /function mcpBleOp\(payload\)/.test(html),
        'ui_call 的 ble 面板接上了 mcpBleOp（与 serial 同构）');
      for (const a of ['state', 'listDevices', 'startScan', 'stopScan', 'getServices', 'read', 'subscribe',
                      'write', 'connect', 'disconnect',
                      'getOutput', 'refreshRssi']) {
        check(html.indexOf("action === '" + a + "'") >= 0, "mcpBleOp 有 " + a + " 分支");
      }
      // 特征读写/连接都复用面板自己的那条路（DOM 合成事件 + 面板函数），不另写一份
      check(/function bleCharActionBtn\(uuid, prop\)/.test(html)
        && /var findBtn = function\(prop0\) \{ return bleFindCharBtn\(wantUuid, prop0\); \};/.test(html)
        && /var wBtn = bleFindCharBtn\(wUuid, 'write'\);/.test(html),
        '读/订阅/写共用同一个"按 UUID 找面板图标"的辅助函数');
      check(/wBtn\.click\(\);\s*\/\/ 打开写入面板/.test(html)
        && /return sendBleWriteCore\(card\)\.then\(function\(r\)/.test(html),
        'ble_write 点开面板并用同一个 sendBleWriteCore(card) 发送（HEX/行尾/写响应复用卡片那套）');
      // ⚠️ 面板里是多张卡片：用 `#bleWriteValue` 这种 id 只会命中第一张卡片，
      // 于是就变成"AI 让这张发、实际却是那张发出去"，而且两边各自的单测都还是绿的。
      check(/var card = \(typeof bleWriteActiveCard === 'function'\) \? bleWriteActiveCard\(\) : null;/.test(html)
        && /qc\('\.ble-writeAsSel \.send-as-opt/.test(html)
        && /qc\('\.ble-writeLineEnd \.sel-opt/.test(html)
        && /qc\('\.ble-writeValue'\)/.test(html),
        'ble_write 一律在**当前卡片**里做相对查询（不再用全局 id）');
      check(/function sendBleWriteCard\(btnEl\)/.test(html)
        && /function sendBleWrite\(\) \{ return sendBleWriteCore\(null\); \}/.test(html)
        && /function sendBleWriteCore\(card\)/.test(html),
        '写入逻辑抽成 sendBleWriteCore(card)（卡片按钮与 MCP 共用，MCP 拿得到真实成败）');
      check(/var le = \(payload\.lineEnding === undefined\) \? 'none' : String\(payload\.lineEnding\)\.toLowerCase\(\);/.test(html),
        'ble_write 省略 lineEnding 时按 none（协议帧不该被擅自补 CRLF）');
      check(/return connectBleDirect\(cAddr\)\.then\(function \(r\) \{/.test(html)
        && /function connectBleDirect\(addrIn\)/.test(html),
        'ble_connect 对"扫描列表里没有的 MAC"走面板的按地址直连入口');
      check(/return bleDisconnect\(\)\.then\(function \(r\) \{/.test(html),
        'ble_disconnect 复用面板同一条断开路径（bleDisconnect）');
      // 危险动作：Rust 侧的表与二次确认门
      check(/danger_note\(name\)[\s\S]{0,500}E_DEVICE_NOT_READY/.test(proto)
        && /confirm/.test(proto) && /这一步\*\*没有执行\*\*/.test(proto),
        '二次确认门：没带 confirm 就不执行，并回 -32006 说明后果');
      check(/if core\.read_only\(\) && is_write_call[\s\S]{0,700}danger_note\(name\)/.test(proto),
        '只读门在危险门**之前**（只读模式下连确认也不给过）');
      // 跨端：Rust 的 ble_* 工具 ↔ 前端 action
      const pairs = [['ble_get_state', 'state'], ['ble_list_devices', 'listDevices'],
                     ['ble_start_scan', 'startScan'], ['ble_stop_scan', 'stopScan'],
                     ['ble_get_services', 'getServices'], ['ble_read', 'read'], ['ble_subscribe', 'subscribe'],
                     ['ble_write', 'write'], ['ble_connect', 'connect'], ['ble_disconnect', 'disconnect'],
                     ['ble_get_output', 'getOutput'],
                     ['ble_refresh_rssi', 'refreshRssi']];
      const bad = pairs.filter(p => proto.indexOf('"' + p[0] + '"') < 0
        || proto.indexOf('ble_call(core, "' + p[1] + '"') < 0);
      check(bad.length === 0, '每个 ble_* 工具都能映射到前端的 action', JSON.stringify(bad));
      check(/"mcp_danger"/.test(proto) && /pub const WRITE_TOOLS[\s\S]{0,1500}"serial_workflow_run"/.test(proto),
        'mcp_danger 工具在、危险动作也算写（只读模式拦得下）');
      // Rust 侧**必须把参数放进 payload**：`ble_call` 只转 pane，光 require_str 校验不够
      // （batch 4 的 ble_read 就是这么把 char 吞掉的 —— 前端永远收不到）
      check(/ble_call\(core, "read", args, json!\(\{ "char": ch \}\)\)/.test(proto)
        && /ble_call\(core, "subscribe", args, extra\)/.test(proto)
        && /let mut extra = json!\(\{ "char": ch, "data": data \}\)/.test(proto),
        '读/订阅/写的参数真的进了 payload（不是只校验、不转发）');
      check(/MAX_BLE_WRITE_CHARS/.test(proto) && /maxBleWriteChars/.test(proto),
        'ble_write 的单次上限有常量、也进了 mcp_limits（不做无界写入）');

      // ---- mcpBleOp 行为（真 handler + 假 DOM）----
      // AGENTS #11：假前端只证明 Rust 那一半，前端这一半必须用**真实 handler** 跑。
      // 特征行由真实 renderCharRow 产出，onclick/data-modes 原样搬进假 DOM，
      // 于是"渲染格式"与"按 UUID 找按钮"任一端漂移都会被抓出来。
      const syncP = (v) => ({ _v: v, then(f) { return syncP(f ? f(v) : v); }, catch() { return syncP(v); } });
      const settled = (x) => (x && typeof x.then === 'function') ? x._v : x;
      const rowHtml = (() => {
        const sbR = { console, _bleSubs: {}, _bleSelected: '', getSelectedBleDev: () => ({ connected: true }) };
        vm.createContext(sbR);
        vm.runInContext([
          extractObject('BLE_PROP_META'), extractObject('BLE_ICONS'), extractObject('BLE_CHAR_NAMES'),
          extractObject('BLE_DESC_META'),
          extractFunction('shortUuid'), extractFunction('renderCharRow'), extractFunction('renderCharDescriptors'),
        ].join('\n'), sbR);
        return sbR.renderCharRow({ uuid: 'AAAA', name: 'X',
                                   props: ['read', 'write', 'write_without_response', 'notify'] });
      })();
      const defs = [...rowHtml.matchAll(/class="(ble-ch-action[^"]*)"([^>]*?)onclick="bleCharAction\(this,'([^']+)'\)"/g)]
        .map((m) => ({ key: m[3], modes: (/data-modes="([^"]+)"/.exec(m[2]) || [])[1] || '' }));
      check(defs.map(d => d.key).join(',') === 'AAAA::read,AAAA::write,AAAA::notify',
        '特征行的操作图标带 uuid::prop（查找逻辑依赖这个格式）', defs.map(d => d.key).join(','));

      // 假 DOM：按真实渲染产物建按钮，其余控件够跑通写入弹窗那条路即可
      const mkEl = (id, attrs) => {
        const e = {
          id, value: '', textContent: '', style: {}, dataset: {}, disabled: false,
          _attrs: attrs || {}, _cls: {},
          classList: {
            add: (c) => { e._cls[c] = true; },
            remove: (c) => { delete e._cls[c]; },
            toggle: (c, on) => { const v = (on === undefined) ? !e._cls[c] : on; if (v) e._cls[c] = true; else delete e._cls[c]; },
            contains: (c) => !!e._cls[c],
          },
          getAttribute(k) { return (k in e._attrs) ? e._attrs[k] : null; },
          setAttribute(k, v) { e._attrs[k] = v; },
          querySelector() { return null; }, querySelectorAll() { return []; },
          closest() { return null; }, focus() {}, addEventListener() {}, click() { if (e.onclick) e.onclick(); },
        };
        return e;
      };
      // 一个"下拉容器"（.ble-writeModeSel / .ble-writeAsSel / .ble-writeLineEnd）的假 DOM：
      // 要能 querySelector(文案节点) 与 querySelectorAll(选项) —— setBleWriteCardOpt 就靠这两样。
      const mkOptBox = (textSel, optSel, vals) => {
        const box = mkEl('', { 'data-val': vals[0] });
        box._text = mkEl('');
        box._drop = mkEl('');
        box._opts = vals.map((v) => mkEl('', { 'data-val': v }));
        // setSel 会走 `sel.querySelector('.sel-drop')` 再 `drop.querySelectorAll('.sel-opt')`
        box._drop.querySelectorAll = (sel) => (sel === optSel ? box._opts : []);
        box.querySelector = (sel) => (sel === textSel ? box._text
          : ((sel === '.sel-drop' || sel === '.send-as-drop') ? box._drop : null));
        box.querySelectorAll = (sel) => (sel === optSel ? box._opts : []);
        return box;
      };
      // 一张发送卡片的假 DOM。真卡片是 innerHTML 建出来的，这里**不解析 HTML**，
      // 而是按选择器给出持久 stub —— 好让 setBleWriteCardOpt 的读写
      // 真的能互相看见（只比对源码字符串，是测不出"复制卡片时漏了一项配置"这类错的）。
      const mkCard = () => {
        const card = mkEl('');
        const value = mkEl('');
        value._cls['ble-writeValue'] = true;      // bindBleWritePanelKeys 的委托判据
        value.closest = (sel) => (sel === '.ble-writeCard' ? card : null);
        const modeBox = mkOptBox('.send-as-text', '.send-as-opt', ['write', 'write_without_response']);
        const asBox = mkOptBox('.send-as-text', '.send-as-opt', ['text', 'hex']);
        const leBox = mkOptBox('.sel-text', '.sel-opt', ['crlf', 'lf', 'cr', 'none']);
        const modeRow = mkEl('');
        const sendBtn = mkEl('');
        const headEl = mkEl('');
        const targetEl = mkEl('');       // 卡片头里的目标特征文字
        const closeBtn = mkEl('');       // 单独关闭这张卡片
        closeBtn.closest = (sel) => (sel === '.ble-writeCard' ? card : null);
        const resizeEl = mkEl('');       // 卡片**底部边框**（高度拖拽区）
        resizeEl.closest = (sel) => (sel === '.ble-writeCard' ? card : null);
        const repeatMs = mkEl('');       // 连续发送的间隔输入框
        const repeatSwitch = mkEl('');   // 连续发送的滑动开关
        repeatSwitch.closest = (sel) => (sel === '.ble-writeCard' ? card : null);
        card.isConnected = true;         // 真 DOM 里卡片挂在 document 上；假 DOM 显式给真
        // 选项元素要能回溯到所属卡片/容器（setBleWriteMode / setBleWriteAs / setSel 都靠 closest）
        modeBox._opts.forEach((o) => {
          o.closest = (sel) => (sel === '.ble-writeCard' ? card : (sel === '.ble-writeModeSel' ? modeBox : null));
        });
        asBox._opts.forEach((o) => {
          o.closest = (sel) => (sel === '.ble-writeCard' ? card : (sel === '.ble-writeAsSel' ? asBox : null));
        });
        leBox._opts.forEach((o) => {
          // setSel 问的是 `.sel`（通用类），而不是 `.ble-writeLineEnd`
          o.closest = (sel) => (((sel === '.sel' || sel === '.ble-writeLineEnd') ? leBox
                                 : (sel === '.ble-writeCard' ? card : null)));
        });
        card._parts = { value, modeBox, asBox, leBox, modeRow, sendBtn, headEl, targetEl, closeBtn, resizeEl, repeatMs, repeatSwitch };
        card.querySelector = (sel) => {
          if (sel === '.ble-writeValue') return value;
          if (sel === '.ble-writeModeSel') return modeBox;
          if (sel === '.ble-writeAsSel') return asBox;
          if (sel === '.ble-writeLineEnd') return leBox;
          if (sel === '.ble-writeModeRow') return modeRow;
          if (sel === '.ble-writeCard-send') return sendBtn;
          if (sel === '.ble-writeCard-head') return headEl;
          if (sel === '.ble-writeCard-target') return targetEl;
          if (sel === '.ble-writeCard-close') return closeBtn;
          if (sel === '.ble-writeCard-resize') return resizeEl;
          if (sel === '.ble-writeRepeatMs') return repeatMs;
          if (sel === '.ble-writeRepeatSwitch') return repeatSwitch;
          const m = /\[data-val="([^"]+)"\]/.exec(sel);
          if (m) {
            const pool = (sel.indexOf('.sel-opt') >= 0) ? leBox._opts
              : (sel.indexOf('.ble-writeAsSel') >= 0 ? asBox._opts : modeBox._opts);
            return pool.filter((o) => o.getAttribute('data-val') === m[1])[0] || null;
          }
          return null;
        };
        card.querySelectorAll = () => [];
        return card;
      };
      const mkEnv = (opts) => {
        opts = opts || {};
        const calls = [];
        // 卡片列表的假 DOM：appendChild 记账、querySelectorAll 回放、innerHTML='' 清空。
        // ⚠️ `bleWriteActiveCard` 取的是**最后一张**，所以顺序必须真实（不能只记数量）。
        const cardList = mkEl('bleWriteCards');
        cardList._cards = [];
        cardList.appendChild = (c) => { cardList._cards.push(c); };
        cardList.querySelectorAll = (sel) => (sel === '.ble-writeCard' ? cardList._cards.slice() : []);
        Object.defineProperty(cardList, 'innerHTML', {
          get: () => '', set: (v) => { if (v === '') cardList._cards.length = 0; },
        });
        const els = {
          bleWriteTitle: mkEl('bleWriteTitle'),
          // 目标特征位（用户 2026-09 要求「写入特征值」后面跟着特征值）
          bleWriteTarget: mkEl('bleWriteTarget'),
          bleWriteCards: cardList,
          // 面板本体与它的宿主 .ble-right：showBleWritePanel 会同时 toggle 两个类
          // （.show 让面板可见；.write-open 让 .ble-right 声明 min-width:550px 去挤监视器）
          bleWritePanel: mkEl('bleWritePanel'), bleRight: mkEl('bleRight'),
          bleDirectAddr: mkEl('bleDirectAddr'),
          bleDirectBtn: mkEl('bleDirectBtn'),
        };
        const icons = opts.noStaticIcons ? [] : defs.map((d) => {
          const b = mkEl('', { onclick: "bleCharAction(this,'" + d.key + "')", 'data-modes': d.modes });
          b.key = d.key;
          return b;
        });
        const cards = (opts.cards || []).map((addr) => {
          const c = mkEl('', { 'data-addr': addr });
          c.address = addr;
          return c;
        });
        // 服务抬头行：点它（= 用户展开服务）会把该服务的特征图标"渲染"出来 ——
        // 真实面板里特征行就是展开时才进 DOM 的，这里仿真这一点
        const svcRows = [];
        const mkSvcRow = (uuid, lazy) => {
          const r = mkEl('', { 'data-uuid': uuid });
          r.onclick = () => {
            if (r._cls.expanded) return;
            r._cls.expanded = true;
            svcRows.forEach(o => { if (o !== r) { delete o._cls.expanded; o._rendered = false; } });
            if (lazy && !r._rendered) { r._rendered = true; lazy(); }
          };
          svcRows.push(r);
          return r;
        };
        // 可选：一个"还没展开"的服务（它的特征图标只有展开后才进 DOM）
        let svcTree = opts.svcTree || null;
        if (svcTree) {
          mkSvcRow(svcTree.uuid, () => {
            const list = svcTree.chars || [];
            list.forEach((ch) => {
              const modes = ch.props.filter((x) => x === 'write' || x === 'write_without_response');
              ch.props.forEach((p0) => {
                const p = (p0 === 'write_without_response' && modes.indexOf('write') >= 0) ? '' : p0;
                if (!p) return;
                const key = ch.uuid + '::' + (p === 'write_without_response' ? 'write' : p);
                if (icons.some((b) => b.key === key)) return;
                const b = mkEl('', { onclick: "bleCharAction(this,'" + key + "')",
                                     'data-modes': modes.join(',') });
                b.key = key;
                b.onclick = () => sb.bleCharAction(b, b.key);
                icons.push(b);
              });
            });
          });
        }
        const dev = opts.dev || null;
        // 蓝牙页与那颗开关按钮：openBle() 会把 onclick 换成 closeBle，
        // 这里仿真这个开关语义 —— "已经显示时再点一下"会被记成一次 kick
        const pane = mkEl('ble-pane');
        pane.style.display = opts.paneVisible === false ? 'none' : (opts.paneVisible ? 'flex' : 'none');
        const toggleBtn = mkEl('bleToggleBtn');
        let paneToggles = 0, paneKicks = 0;
        toggleBtn.click = () => {
          paneToggles++;
          if (pane.style.display === 'none') pane.style.display = 'flex';
          else { pane.style.display = 'none'; paneKicks++; }
        };
        const docEls = Object.assign({}, els, { 'ble-pane': pane, bleToggleBtn: toggleBtn });
        // 连续发送用 setInterval：假 DOM 把定时器**记下来**（id → {fn, ms}），
        // 好让断言验证"开了几个、间隔多少、停止时清没清"，也能手动跑一轮看是否自愈停止。
        let repeatSeq = 0;
        const repeatTimers = new Map();
        const sb = {
          console, TextEncoder, Promise, Uint8Array, parseInt, isNaN, Error,
          setTimeout: () => 0, clearTimeout() {},
          setInterval: (fn, ms) => { const id = ++repeatSeq; repeatTimers.set(id, { fn: fn, ms: ms }); return id; },
          clearInterval: (id) => { repeatTimers.delete(id); },
          document: {
            getElementById: (id) => docEls[id] || null,
            // 真代码里只拿它建"发送卡片"（addBleWriteCard），所以直接给一个卡片 stub
            // 卡片要能**单独关闭**：`card.remove()` 必须真的从列表里摘掉（记账数组同步减一）
            createElement: () => {
              const c = mkCard();
              c.remove = () => {
                const i = cardList._cards.indexOf(c);
                if (i >= 0) cardList._cards.splice(i, 1);
              };
              return c;
            },
            querySelector: (sel) => {
              const m = /data-val="([^"]+)"/.exec(sel);
              if (!m) return null;
              const pool = sel.indexOf('bleWriteAsDrop') >= 0 ? asOpts
                : (sel.indexOf('bleWriteModeDrop') >= 0 ? modeOpts : leOpts);
              return pool.filter(o => o.getAttribute('data-val') === m[1])[0] || null;
            },
            querySelectorAll: (sel) => (sel === '.ble-ch-action' ? icons
              : (sel === '.ble-dev-card' ? cards
              : (sel === '.ble-svc' ? svcRows : []))),
          },
          invoke: (cmd, a) => { calls.push({ cmd, args: a }); return syncP({}); },
          invokeTimeout: (cmd, a) => { calls.push({ cmd, args: a }); return syncP({}); },
          getSelectedBleDev: () => dev,
          // 面板那颗「开始/停止扫描」按钮的函数（真面板里它按 _bleScanning 分流）
          toggleBleScan: () => { sb._bleScanning = !sb._bleScanning; },
          showToast() {}, logBle() {}, logBleDim() {}, clearBleLog() {}, closeBleWritePanel() {},
          scheduleConfigSave() {}, renderBleDetail() {}, renderBleDeviceList() {}, refreshBleDevices() {
            // 真面板里它去问后端并填 _bleDevices；这里用 opts.scanDevices 仿真"后端扫到了什么"
            if (opts.scanDevices) sb._bleDevices = opts.scanDevices.slice();
            return syncP(null);
          },
          startBleNotifyPoll() {}, startBleRssiPoll() {}, stopBleNotifyPoll() {}, stopBleRssiPoll() {}, refreshBleMtu: () => syncP(0),
          bleOnConnected: () => syncP(null), tryBlePairThenReconnect: () => syncP(true),
          bleFindSvcOfChar: () => null, bleCanShowAsText: () => false, bleFmtBytes: () => '',
          _bleSubs: opts.subs || {}, _bleLog: [], _bleDevices: cards,
          _bleServices: svcTree ? [{ uuid: svcTree.uuid,
                                     characteristics: (svcTree.chars || []).map((ch) => ({ uuid: ch.uuid, properties: ch.props })) }] : [],
          _bleSelected: null, _bleConnAddr: opts.connAddr || null, _bleConnInfo: null,
          // 面板级目标（openBleWritePanel 会重新赋值；addBleWriteCard 读它决定默认写入方式）
          _bleWriteTarget: null,
          _bleConnecting: false, _bleMtu: 0, _bleScanning: false, _bleExtraMon: false, _bleScanSecs: 15,
          BLE_CONNECT_TIMEOUT_MS: Number((/var BLE_CONNECT_TIMEOUT_MS = (\d+);/.exec(html) || [0, 0])[1]),
          BLE_PAIR_TIMEOUT_MS: Number((/var BLE_PAIR_TIMEOUT_MS = (\d+);/.exec(html) || [0, 0])[1]),
        };
        sb.calls = calls; sb.els = els; sb.icons = icons; sb.cards = cards; sb.svcRows = svcRows;
        sb._repeatTimers = repeatTimers;
        sb.pane = pane; sb.paneStats = () => ({ toggles: paneToggles, kicks: paneKicks });
        const names = ['mcpBleOp', 'bleCharActionBtn', 'bleBtnUuid', 'bleDevCardEl', 'bleCharAction',
                       'bleSvcRowEl', 'bleSvcUuidOfChar', 'bleFindCharBtn', 'bleEnsurePaneVisible',
                       'mcpRevealPaneFor', 'bleRefreshDevicesNow', 'mcpBleScanResult',
                       'openBleWritePanel', 'setBleWriteAs', 'setBleWriteMode', 'setSel',
                       // showBleWritePanel 必须一起抽：openBleWritePanel 会调它来展开面板
                       // （它同时挂 .write-open —— 断言 5l 里守的就是那两个类必须一起变）
                       // closeBleWritePanel 也要抽：不抽就落到 sb 上那个空 stub，
                       // "关面板时全停连发"那条断言会变成一个永远为真的假象。
                       'showBleWritePanel', 'closeBleWritePanel',
                       // 多卡片：建卡片 / 克隆 / 定位"当前"卡片 / 写配置 —— MCP 的 ble_write
                       // 与"发送成功后复制一张"都要用（少抽一个就是 ReferenceError 把断言打崩）
                       'bleWriteCardInnerHtml', 'bleWriteCardList', 'bleWriteActiveCard',
                       'bleWriteCardForTarget', 'bleWriteTargetText',
                       'setBleWriteCardOpt', 'addBleWriteCard', 'addBleWriteCardForTarget',
                       'focusBleWriteCard', 'closeBleWriteCard',
                       'clampBleWriteCardH', 'startBleWriteCardResize',
                       // 连续发送：间隔夹取、开/停、锁输入、全停
                       'clampBleRepeatMs', 'bleWriteRepeatMsOf', 'stopBleWriteRepeat',
                       'stopAllBleWriteRepeats', 'toggleBleWriteRepeat', 'setBleWriteCardLocked',
                       'setBleWriteRepeatSwitch',
                       'sendBleWrite', 'sendBleWriteCore', 'sendBleWriteCard',
                       'bleSendBytes', 'bleWriteCardInput',
                       'leEscOf', 'bleBytesToHex', 'hexToBytes', 'parseEscapes', 'shortUuid',
                       // openBleWritePanel 拼目标特征名时会调它
                       'escapeHtml',
                       'bleConnectTo', 'bleDisconnect', 'connectBleDirect', 'bleMacLooksValid',
                       // 读取分支会顺手调它做 CTS 解读（本段读的是非 CTS 特征 'aaaa'，所以不会真发起）
                       'bleCtsLogDecoded'];
        vm.createContext(sb);
        vm.runInContext([
          extractObject('BLE_PROP_META'), extractObject('BLE_ICONS'), extractObject('BLE_CHAR_NAMES'),
          extractObject('BLE_CTS_CHARS'),
          // setBleWriteCardOpt 靠它把 kind 映射到选择器与文案
          extractObject('BLE_WRITE_OPT_KINDS'),
          // 连续发送的间隔常量：clampBleRepeatMs 直接引用它们（不注入就是 ReferenceError）
          /var BLE_REPEAT_MS_DEFAULT = \d+;/.exec(html)[0],
          /var BLE_REPEAT_MS_MIN = \d+;/.exec(html)[0],
          /var BLE_REPEAT_MS_MAX = \d+;/.exec(html)[0],
        ].join('\n'), sb);
        vm.runInContext(names.map(extractFunction).join('\n'), sb);
        icons.forEach((b) => { b.onclick = () => sb.bleCharAction(b, b.key); });
        return sb;
      };
      const connectedDev = { address: 'AA:BB:CC:DD:EE:01', name: 'Ai-WB2', connected: true };

      // read：点的是那颗读图标；char 缺失/没连设备都要说清
      const envR = mkEnv({ dev: connectedDev });
      const rRead = settled(envR.mcpBleOp({ action: 'read', char: 'aaaa' }));
      check(rRead.ok === true && envR.calls.filter(c => c.cmd === 'ble_read').length === 1,
        'ble_read：真的点了那颗读图标（走面板的 ble_read 命令）', JSON.stringify(envR.calls));
      check(rRead.value.uuid === 'AAAA',
        'ble_read 回的是服务树里那个真实 UUID（不是调用方传进来的大小写）', rRead.value.uuid);
      const envR2 = mkEnv({ dev: connectedDev });
      const rBad = envR2.mcpBleOp({ action: 'read' });
      check(rBad.ok === false && rBad.invalidParams === true,
        'ble_read 少 char → invalidParams（对应 -32602，让 AI 改参数重试）', JSON.stringify(rBad));
      const envR3 = mkEnv({ dev: { address: 'AA:BB:CC:DD:EE:01', connected: false } });
      check(envR3.mcpBleOp({ action: 'read', char: 'AAAA' }).ok === false
        && envR3.calls.length === 0, '没连设备时读特征直接说清，不去点（按钮点了也没用）');

      // getOutput 的 seq：必须是**条目自己的稳定编号**（数组下标会因为丢最旧而整体前移，
      // 拿下标当 seq 会让客户端按 sinceSeq 跟进时重复拉几百条 —— 2026-09 审计发现）
      const envO = mkEnv({ dev: connectedDev });
      envO._bleLog = [];
      for (let i = 380; i < 400; i++) envO._bleLog.push({ text: 'line' + i, seq: i });
      const oAll = envO.mcpBleOp({ action: 'getOutput', limit: 5 });
      check(oAll.ok === true && oAll.value.count === 5
        && oAll.value.items[0].seq === 395 && oAll.value.items[4].seq === 399,
        'getOutput 的 seq 是条目自己的编号（不是 0..4 这种切片下标）',
        JSON.stringify(oAll.value.items.map(x => x.seq)));
      const oSince = envO.mcpBleOp({ action: 'getOutput', sinceSeq: 397 });
      check(oSince.value.count === 2 && oSince.value.items[0].seq === 398
        && oSince.value.items[1].seq === 399,
        'sinceSeq 按稳定编号做增量：只要比它新的（不把旧的又发一遍）',
        JSON.stringify(oSince.value.items.map(x => x.seq)));
      const oBoth = envO.mcpBleOp({ action: 'getOutput', sinceSeq: 390, limit: 2 });
      check(oBoth.value.count === 2 && oBoth.value.items[0].seq === 398,
        'limit 与 sinceSeq 同时给：先按 seq 增量、再取最后 limit 条',
        JSON.stringify(oBoth.value.items.map(x => x.seq)));

      // 元数据透传：后端 `attach_cts_decodes` 只看 charUuid（短号）+ hex（长度），
      // 缺这两个字段"自动解读 CTS"这个功能就整个落空（而且两边各自的单测都会是绿的）
      const envMeta = mkEnv({ dev: connectedDev });
      envMeta._bleLog = [
        { text: 't1', seq: 1, ts: 1766000000000, kind: 'rx', hex: 'EA 07 01 02 03 04 05 06 00 00',
          charUuid: '00002a2b-0000-1000-8000-00805f9b34fb' },
        { text: 't2', seq: 2 },   // 无元数据的老条目（比如 [连接中] 那种提示行）
        { text: 't3', seq: 3, kind: 'rx', hex: '01 00',
          descUuid: '00002902-0000-1000-8000-00805f9b34fb' },
      ];
      const oMeta = envMeta.mcpBleOp({ action: 'getOutput' });
      check(oMeta.value.items[0].kind === 'rx' && oMeta.value.items[0].hex === 'EA 07 01 02 03 04 05 06 00 00'
        && oMeta.value.items[0].charUuid === '00002a2b-0000-1000-8000-00805f9b34fb'
        && oMeta.value.items[0].ts === 1766000000000,
        'getOutput 把 kind/hex/charUuid/ts 原样带给 MCP（后端据此自动解读 CTS）',
        JSON.stringify(oMeta.value.items[0]));
      check(oMeta.value.items[1].hex === null && oMeta.value.items[1].charUuid === null
        && oMeta.value.items[1].descUuid === null && oMeta.value.items[1].ts === null,
        '没有元数据的条目给 null 而不是缺键（客户端字段稳定）',
        JSON.stringify(oMeta.value.items[1]));
      check(oMeta.value.items[2].descUuid === '00002902-0000-1000-8000-00805f9b34fb'
        && oMeta.value.items[2].charUuid === null,
        '描述符行只带 descUuid（后端不会拿 CCCD 的 2 字节去解时间）',
        JSON.stringify(oMeta.value.items[2]));

      // 特征图标只在该服务"展开"时才在 DOM 里：没展开过也要能操作（先展开拥有它的服务）
      const lazyTree = { uuid: '0000FFF0-0000-1000-8000-00805F9B34FB',
                         chars: [{ uuid: '0000FFF1-0000-1000-8000-00805F9B34FB',
                                   props: ['read', 'write', 'notify'] }] };
      const envLazy = mkEnv({ dev: connectedDev, noStaticIcons: true, svcTree: lazyTree });
      check(envLazy.icons.length === 0, '（前置）未展开的服务，特征图标确实不在 DOM 里');
      const l1 = settled(envLazy.mcpBleOp({ action: 'read', char: '0000fff1-0000-1000-8000-00805f9b34fb' }));
      check(l1.ok === true && envLazy.calls.filter(c => c.cmd === 'ble_read').length === 1
        && envLazy.svcRows[0]._cls.expanded === true,
        'ble_read：服务没展开时先展开拥有它的服务再点读图标（不误报"特征不支持"）',
        JSON.stringify(envLazy.calls));
      check(l1.value.uuid === '0000FFF1-0000-1000-8000-00805F9B34FB',
        'ble_read：回执里的 uuid 是服务树里那个写法', l1.value.uuid);
      const envLazy2 = mkEnv({ dev: connectedDev, noStaticIcons: true, svcTree: lazyTree });
      const l2 = settled(envLazy2.mcpBleOp({ action: 'write', char: '0000fff1-0000-1000-8000-00805f9b34fb', data: 'AT' }));
      check(l2.ok === true && envLazy2.calls.filter(c => c.cmd === 'ble_write').length === 1
        && envLazy2.calls.filter(c => c.cmd === 'ble_write')[0].args.charUuid === '0000FFF1-0000-1000-8000-00805F9B34FB',
        'ble_write：同理（服务未展开时自动展开，写入用的是服务树里的 UUID）', JSON.stringify(envLazy2.calls));
      const envLazy3 = mkEnv({ dev: connectedDev, noStaticIcons: true, svcTree: lazyTree });
      const l3 = envLazy3.mcpBleOp({ action: 'read', char: '0000ffff-0000-1000-8000-00805f9b34fb' });
      check(l3.ok === false && l3.error.indexOf('服务树里没有这个特征') === 0,
        'ble_read：服务树里真的没有这个特征 → 如实说明（并提示先 ble_get_services）', JSON.stringify(l3));

      // subscribe：状态已就位就不重复点（否则会把用户刚开的订阅关掉）
      const envS = mkEnv({ dev: connectedDev });
      const s1 = settled(envS.mcpBleOp({ action: 'subscribe', char: 'AAAA' }));
      check(s1.value.changed === true && envS.calls.filter(c => c.cmd === 'ble_subscribe').length === 1,
        'ble_subscribe：未订阅时点一次订阅', JSON.stringify(envS.calls));
      check(envS._bleSubs['AAAA::notify'] === true, '订阅状态记进 _bleSubs（与面板图标状态同一份）');
      const s2 = settled(envS.mcpBleOp({ action: 'subscribe', char: 'AAAA' }));
      check(s2.value.changed === false && envS.calls.filter(c => c.cmd === 'ble_subscribe').length === 1,
        'ble_subscribe：已经订阅时**不再点**（changed:false）');
      const s3 = settled(envS.mcpBleOp({ action: 'subscribe', char: 'aaaa', on: false }));
      check(s3.value.changed === true && envS.calls.filter(c => c.cmd === 'ble_unsubscribe').length === 1,
        'ble_subscribe on:false → 走退订（大小写不同的 UUID 也能对上服务树里的键）',
        JSON.stringify(envS.calls));

      // write：展开的是真写入面板，字节按面板那套解析，写方式取特征支持的那种
      const envW = mkEnv({ dev: connectedDev });
      const w1 = settled(envW.mcpBleOp({ action: 'write', char: 'AAAA', data: '01A0FF', format: 'hex' }));
      const wCall = envW.calls.filter(c => c.cmd === 'ble_write')[0];
      check(w1.ok === true && !!wCall && JSON.stringify(wCall.args.data) === '[1,160,255]',
        'ble_write：HEX 内容按面板那套解析成字节（01 A0 FF → [1,160,255]）', JSON.stringify(envW.calls));
      check(wCall.args.charUuid === 'AAAA' && wCall.args.writeType === 'with_response',
        'ble_write：写响应（特征支持两种时的默认）且 uuid 用服务树里的写法', JSON.stringify(wCall.args));
      check(w1.value.hex === '01A0FF' && w1.value.bytes === 3 && envW.els.bleWritePanel._cls.show === true,
        'ble_write：返回真实 hex/字节数，写入面板真的展开了（用户看得见这次写）');
      // ⚠️ 两个类必须一起变：少了 .write-open，窄窗口下 .ble-right 不会去挤监视器
      // （外层 flex:1 的子容器不反映内层最小需求），被压成一条缝的会是设备详情 ——
      // 界面上只是"详情有点窄"，不报错、极难发现。
      check(envW.els.bleRight._cls['write-open'] === true,
        'ble_write：同时挂上 .write-open（面板打开 → 串口监视器让位）');
      // ⚠️ 用户实测报过"点发送后列表里只剩一张卡片"：下面三条把"旧卡片保留 + 末尾新增一张
      // 空白卡"变成**可执行**的检查 —— 只比对源码字符串，是看不出运行期被清掉/覆盖的。
      // ⚠️ 用户 2026-09 纠正："不是发送成功才会新加，而是点击新的发送特征就会新增"。
      // 所以：新增发生在**点「写入」图标**那一刻；发送成功后卡片数**不变**。
      check(envW.els.bleWriteCards._cards.length === 1,
        '发送成功后卡片数**不变**（新增发生在点「写入」图标那一刻）',
        String(envW.els.bleWriteCards._cards.length));
      check(envW.els.bleWriteCards._cards[0]._parts.value.value === '01A0FF',
        '发出去的那张保留原内容（作为一条已发送的指令）',
        String(envW.els.bleWriteCards._cards[0]._parts.value.value));
      // 同一个特征再点一次「写入」→ **不重复加卡片**（否则连点两下图标就多两张空卡片）
      envW.mcpBleOp({ action: 'write', char: 'AAAA', data: '02' });
      check(envW.els.bleWriteCards._cards.length === 1,
        '同一个特征再点一次不重复加卡片',
        String(envW.els.bleWriteCards._cards.length));
      // 按目标各建一张 → 两张卡片（各自绑到自己的特征）；顺便用它验**单独关闭**
      const envAdd = mkEnv({ dev: connectedDev });
      envAdd.addBleWriteCardForTarget({ uuid: 'AAAA', name: '', modes: ['write'], kind: 'char', charUuid: '' });
      envAdd.addBleWriteCardForTarget({ uuid: 'BBBB', name: '', modes: ['write'], kind: 'char', charUuid: '' });
      check(envAdd.els.bleWriteCards._cards.length === 2,
        '两个不同特征各点一次「写入」→ 下方两张卡片',
        String(envAdd.els.bleWriteCards._cards.length));
      check(envAdd.els.bleWriteCards._cards[0]._target.uuid === 'AAAA'
         && envAdd.els.bleWriteCards._cards[1]._target.uuid === 'BBBB',
        '两张卡片分别绑到各自的特征（不是共用面板级目标）');
      // **单独关闭一张卡片**（用户 2026-09 要求）：只删那一张，别的照旧
      envAdd.closeBleWriteCard(envAdd.els.bleWriteCards._cards[0]._parts.closeBtn);
      check(envAdd.els.bleWriteCards._cards.length === 1
         && envAdd.els.bleWriteCards._cards[0]._target.uuid === 'BBBB',
        '单独关闭一张卡片：只删那一张，另一张（含它的目标）照旧',
        String(envAdd.els.bleWriteCards._cards.length));

      // ---- 连续发送：开 ⇄ 停、锁定、以及停止路径 ----
      {
        const envR = mkEnv({ dev: connectedDev });
        envR.addBleWriteCardForTarget({ uuid: 'AAAA', name: '', modes: ['write'], kind: 'char', charUuid: '' });
        const cardR = envR.els.bleWriteCards._cards[0];
        cardR._parts.repeatMs.value = '250';
        envR.toggleBleWriteRepeat(cardR._parts.repeatSwitch);
        check(envR._repeatTimers.size === 1,
          '点「连续发送」→ 建了一个定时器', String(envR._repeatTimers.size));
        check([...envR._repeatTimers.values()][0].ms === 250,
          '间隔取输入框里的值（250ms）', String([...envR._repeatTimers.values()][0].ms));
        check(cardR._parts.repeatSwitch._cls.on === true
           && cardR._parts.repeatSwitch._attrs['aria-checked'] === 'true',
          '开关拨到「开」（.on 类 + aria-checked=true 一起变）');
        // 连发期间锁输入（用户 2026-09 要求）
        check(cardR._parts.value.disabled === true && cardR._parts.repeatMs.disabled === true
           && cardR._parts.sendBtn.disabled === true && cardR._cls.repeating === true,
          '连发期间：正文 / 间隔框 / 发送按钮都锁住，卡片带 .repeating（下拉靠它拦）');
        envR.toggleBleWriteRepeat(cardR._parts.repeatSwitch);          // 再点一次 = 停
        check(envR._repeatTimers.size === 0, '再点一次 → 定时器已清', String(envR._repeatTimers.size));
        check(cardR._parts.value.disabled === false && cardR._cls.repeating !== true
           && cardR._parts.repeatSwitch._cls.on !== true
           && cardR._parts.repeatSwitch._attrs['aria-checked'] === 'false',
          '停止后解锁、开关拨回「关」（不会留"停了但输入框还锁着"或开关还亮着）');
        // 间隔越界 → 夹取（0ms 会变成无限刷）
        cardR._parts.repeatMs.value = '0';
        envR.toggleBleWriteRepeat(cardR._parts.repeatSwitch);
        check([...envR._repeatTimers.values()][0].ms === 20,
          '间隔填 0 → 夹到下限 20ms（不是 0ms 无限刷）',
          String([...envR._repeatTimers.values()][0].ms));
        // ① 单独关掉卡片 → 连发一起停
        envR.closeBleWriteCard(cardR._parts.closeBtn);
        check(envR._repeatTimers.size === 0,
          '① 单独关掉卡片 → 连发一起停（不留对着空气写的定时器）', String(envR._repeatTimers.size));
      }
      {
        // ② 关闭面板 → 所有卡片的连发全停
        const envR2 = mkEnv({ dev: connectedDev });
        envR2.addBleWriteCardForTarget({ uuid: 'AAAA', name: '', modes: ['write'], kind: 'char', charUuid: '' });
        envR2.addBleWriteCardForTarget({ uuid: 'BBBB', name: '', modes: ['write'], kind: 'char', charUuid: '' });
        envR2.toggleBleWriteRepeat(envR2.els.bleWriteCards._cards[0]._parts.repeatSwitch);
        envR2.toggleBleWriteRepeat(envR2.els.bleWriteCards._cards[1]._parts.repeatSwitch);
        check(envR2._repeatTimers.size === 2, '（前置）两张卡片可以各自跑一个连发',
          String(envR2._repeatTimers.size));
        envR2.closeBleWritePanel();
        check(envR2._repeatTimers.size === 0,
          '② 关闭面板 → 所有卡片的连发一起停', String(envR2._repeatTimers.size));
      }
      const envW2 = mkEnv({ dev: connectedDev });
      const w2 = settled(envW2.mcpBleOp({ action: 'write', char: 'AAAA', data: 'AT', writeType: 'write_without_response' }));
      check(envW2.calls.filter(c => c.cmd === 'ble_write')[0].args.writeType === 'without_response'
        && JSON.stringify(envW2.calls.filter(c => c.cmd === 'ble_write')[0].args.data) === '[65,84]',
        'ble_write：文本模式 + 省略 lineEnding → 原样写入（不擅自补 CRLF）', JSON.stringify(envW2.calls));
      check(w2.value.lineEnding === 'none' && w2.value.format === 'text', 'ble_write 回执里说明实际用的格式/行尾');
      const envW3 = mkEnv({ dev: connectedDev });
      const w3 = settled(envW3.mcpBleOp({ action: 'write', char: 'AAAA', data: 'AT', lineEnding: 'crlf' }));
      check(JSON.stringify(envW3.calls.filter(c => c.cmd === 'ble_write')[0].args.data) === '[65,84,13,10]',
        'ble_write：显式 lineEnding=crlf 才补 CRLF', JSON.stringify(envW3.calls));
      const envW4 = mkEnv({ dev: connectedDev });
      const w4 = envW4.mcpBleOp({ action: 'write', char: 'AAAA', data: 'AT', writeType: 'nope' });
      check(w4.ok === false && w4.invalidParams === true && w4.error.indexOf('write / write_without_response') > 0,
        'ble_write：写了特征不支持的写方式 → 报错并列出可选值（不静默换一种写）', JSON.stringify(w4));
      const envW5 = mkEnv({ dev: connectedDev });
      check(envW5.mcpBleOp({ action: 'write', char: 'AAAA', data: 'AT', format: 'base64' }).invalidParams === true,
        'ble_write：format 不合法 → invalidParams');
      // 用面板自己的写入路径，所以写入失败必须如实回失败（不能乐观返回成功）
      const envW6 = mkEnv({ dev: connectedDev });
      envW6.invoke = (cmd, a) => { envW6.calls.push({ cmd, args: a });
                                   return { then() { return this; }, catch(f) { return syncP(f('链路已断开')); } }; };
      const w6 = settled(envW6.mcpBleOp({ action: 'write', char: 'AAAA', data: 'AT' }));
      check(w6.ok === false && String(w6.error).indexOf('链路已断开') >= 0,
        'ble_write：底层写失败 → ok:false（工具层据此给 isError，不谎报成功）', JSON.stringify(w6));

      // connect / disconnect：列表里有卡片就点卡片，没有就按 MAC 直连
      const envC = mkEnv({ cards: ['AA:BB:CC:DD:EE:01'], dev: connectedDev });
      const c1 = settled(envC.mcpBleOp({ action: 'connect', addr: 'aa:bb:cc:dd:ee:01' }));
      check(c1.ok === true && c1.value.via === 'list'
        && envC.calls.filter(c => c.cmd === 'ble_connect')[0].args.address === 'AA:BB:CC:DD:EE:01',
        'ble_connect：列表里有这台 → 点卡片后走 ble_connect', JSON.stringify(envC.calls));
      const envC2 = mkEnv({ cards: [], dev: null });
      const c2 = settled(envC2.mcpBleOp({ action: 'connect', addr: 'aa:bb:cc:dd:ee:02' }));
      check(c2.ok === true && c2.value.via === 'direct'
        && envC2.calls.filter(c => c.cmd === 'ble_connect_direct')[0].args.address === 'AA:BB:CC:DD:EE:02',
        'ble_connect：列表里没有 → 走面板的按 MAC 直连（不依赖广播）', JSON.stringify(envC2.calls));
      const envC3 = mkEnv({ dev: null });
      const c3 = envC3.mcpBleOp({ action: 'connect' });
      check(c3.ok === false && c3.invalidParams === true, 'ble_connect：既没 addr 也没选中设备 → invalidParams');
      const envC4 = mkEnv({ dev: { address: 'AA:BB:CC:DD:EE:01', name: 'Ai-WB2', connected: false } });
      const c4 = settled(envC4.mcpBleOp({ action: 'connect' }));
      check(c4.ok === true && c4.value.via === 'selected'
        && envC4.calls.filter(c => c.cmd === 'ble_connect')[0].args.address === 'AA:BB:CC:DD:EE:01',
        'ble_connect：不给 addr 就用面板选中的那台', JSON.stringify(envC4.calls));
      const envC5 = mkEnv({ dev: connectedDev });   // 选中的那台已经连着
      const c5 = settled(envC5.mcpBleOp({ action: 'connect' }));
      check(c5.ok === true && c5.value.changed === false && envC5.calls.length === 0,
        'ble_connect：选中的设备本来就连着 → 幂等返回，不重复 connect', JSON.stringify(envC5.calls));
      const envD = mkEnv({ dev: connectedDev, connAddr: 'AA:BB:CC:DD:EE:01' });
      const d1 = settled(envD.mcpBleOp({ action: 'disconnect' }));
      check(d1.ok === true && d1.value.changed === true && envD.calls.filter(c => c.cmd === 'ble_disconnect').length === 1,
        'ble_disconnect：复用面板同一条断开路径', JSON.stringify(envD.calls));
      const envD2 = mkEnv({ dev: connectedDev, connAddr: null });
      const d2 = settled(envD2.mcpBleOp({ action: 'disconnect' }));
      check(d2.ok === true && d2.value.changed === false && envD2.calls.length === 0,
        'ble_disconnect：本来就没连 → 幂等返回，不去打后端', JSON.stringify(envD2.calls));

      // 切页：AI 动手时把蓝牙页显示出来（否则用户在界面上什么都看不见）
      const envPane = mkEnv({ dev: connectedDev, paneVisible: false });
      const p1 = settled(envPane.mcpBleOp({ action: 'startScan' }));
      check(p1.ok === true && envPane.pane.style.display === 'flex'
        && envPane.paneStats().toggles === 1 && envPane.paneStats().kicks === 0,
        'AI 动手（扫描）时自动切到蓝牙页（走那颗按钮 = openBle）', JSON.stringify(envPane.paneStats()));
      settled(envPane.mcpBleOp({ action: 'stopScan' }));
      check(envPane.paneStats().toggles === 1 && envPane.paneStats().kicks === 0,
        '蓝牙页已经显示时不再点那颗开关（再点一下会把用户踢回串口页，它是个 toggle）',
        JSON.stringify(envPane.paneStats()));
      const envPane2 = mkEnv({ dev: connectedDev, paneVisible: false });
      envPane2.mcpBleOp({ action: 'state' });
      check(envPane2.paneStats().toggles === 0 && envPane2.pane.style.display === 'none',
        '纯读状态（state）不切页（客户端一 poll 就把用户从别的页面拽走，更烦人）',
        JSON.stringify(envPane2.paneStats()));
      const envPane3 = mkEnv({ dev: connectedDev, connAddr: 'AA:BB:CC:DD:EE:01', paneVisible: false });
      settled(envPane3.mcpBleOp({ action: 'disconnect' }));
      const envPane4 = mkEnv({ dev: connectedDev, paneVisible: false });
      settled(envPane4.mcpBleOp({ action: 'read', char: 'AAAA' }));
      const envPane5 = mkEnv({ dev: connectedDev, paneVisible: true });
      settled(envPane5.mcpBleOp({ action: 'read', char: 'AAAA' }));
      check(envPane3.pane.style.display === 'flex' && envPane4.pane.style.display === 'flex',
        '断开 / 读特征同样会把蓝牙页显示出来（AI 的动作都看得见）');
      check(envPane5.paneStats().toggles === 0 && envPane5.pane.style.display === 'flex',
        '本来就在蓝牙页时一个多余的点都不发（toggles===0）', JSON.stringify(envPane5.paneStats()));

      // ble_list_devices：**先让面板刷新一遍再读**，不吃"2 秒轮询空窗"
      // （用户 2026-09 报的"扫描结果没有返回给 MCP 客户端"就是这个空窗）
      const envLD = mkEnv({ dev: connectedDev,
                            scanDevices: [{ address: 'AA:BB:CC:DD:EE:09', name: 'Ai-WB2', rssi: -60 }] });
      const ld = settled(envLD.mcpBleOp({ action: 'listDevices' }));
      check(ld.ok === true && ld.value.total === 1 && ld.value.devices[0].mac === 'AA:BB:CC:DD:EE:09'
        && ld.value.devices[0].rssi === -60 && ld.value.note === null,
        'ble_list_devices 先刷新再读（面板缓存空、后端有设备时也拿得到）', JSON.stringify(ld.value));
      const ldEmpty = settled(mkEnv({ dev: connectedDev, scanDevices: [] }).mcpBleOp({ action: 'listDevices' }));
      check(ldEmpty.value.total === 0 && /先 ble_start_scan/.test(ldEmpty.value.note)
        && /不广播/.test(ldEmpty.value.note),
        '空列表的 note 说清下一步，并指出"设备不广播时扫描永远搜不到"的出路', ldEmpty.value.note);
      check(/return Promise\.all\(\[/.test(html) && /function bleRefreshDevicesNow\(\)/.test(html),
        'refreshBleDevices 返回 promise（面板自己 fire-and-forget 不受影响）');

      // 通用桥（ui_set / ui_click）也要切页：AI 用 ui_click 点扫描按钮时，
      // 界面上得真的跳到蓝牙页（用户 2026-09 反馈：AI 在操控 BLE，界面却停在串口页）
      check(/mcpRevealPaneFor\(ent\.panel\);[\s\S]{0,240}?if \(!ent\.enabled\(\)\)/.test(html),
        'ui_set / ui_click 先把控件所在的面板显示出来（在可用性判定之前）');
      check(!/if \(op === 'get'\)[\s\S]{0,400}?mcpRevealPaneFor/.test(html)
        && !/if \(op === 'list'\)[\s\S]{0,600}?mcpRevealPaneFor/.test(html),
        '纯读（list/get）不切页：客户端一 poll 就把用户从别的页面拽走，比看不见更烦人');
      {
        const paneEls = {
          paneContainer: { style: { display: 'flex' } },
          'wsl-pane': { style: { display: 'none' } },
          'adb-pane': { style: { display: 'none' } },
          'ble-pane': { style: { display: 'none' } },
        };
        const clicks = { ble: 0, wsl: 0, adb: 0 };
        const btnOf = (p) => ({
          click() {
            clicks[p]++;
            const id = p + '-pane';
            if (paneEls[id].style.display === 'none') {
              paneEls[id].style.display = 'flex'; paneEls.paneContainer.style.display = 'none';
            } else {
              paneEls[id].style.display = 'none'; paneEls.paneContainer.style.display = 'flex';
            }
          },
        });
        const btns = { bleToggleBtn: btnOf('ble'), wslToggleBtn: btnOf('wsl'), adbToggleBtn: btnOf('adb') };
        const sbP = {
          console,
          document: { getElementById: (id) => paneEls[id] || btns[id] || null },
        };
        vm.createContext(sbP);
        vm.runInContext(extractFunction('mcpRevealPaneFor'), sbP);
        check(sbP.mcpRevealPaneFor('ble') === true && paneEls['ble-pane'].style.display === 'flex'
          && clicks.ble === 1, '目标面板藏着 → 点它的入口按钮切过去（与用户点那颗按钮同一条路）');
        check(sbP.mcpRevealPaneFor('ble') === false && clicks.ble === 1,
          '已经在目标面板 → 一个点都不发（那几个按钮都是开关，盲点会把人踢回串口页）',
          JSON.stringify(clicks));
        check(sbP.mcpRevealPaneFor('serial') === true && paneEls.paneContainer.style.display === 'flex'
          && paneEls['ble-pane'].style.display === 'none' && clicks.ble === 2,
          '回串口页 = 点"当前打开那个面板"的按钮（此刻它的 onclick 已是「返回到串口调试器」）');
        check(sbP.mcpRevealPaneFor('wsl') === true && paneEls['wsl-pane'].style.display === 'flex'
          && clicks.wsl === 1 && clicks.adb === 0, 'WSL / ADB 同理（各自那颗入口按钮）');
        check(sbP.mcpRevealPaneFor('global') === false && sbP.mcpRevealPaneFor('dialog') === false
          && sbP.mcpRevealPaneFor('mcp') === false && sbP.mcpRevealPaneFor('') === false,
          'global / 弹窗 / MCP 弹窗里的控件没有"面板"可切 → 原样返回 false（不误点）');
      }
    }
    // ---- 回执那一跳（mcpUiCmdReply）必须能等 Promise ----
    // 真实事故（2026-09）：这一跳原先直接读 `res.ok`，而不少分支返回的是 Promise
    // （连设备 / 读写特征 / 读 RSSI…）→ Promise 上没有 ok → 回执成了
    // ok:false + error:null → 客户端只看到一句没头没尾的"前端执行失败"
    // （真实原因是"设备还没连"，AI 却什么都拿不到）。
    {
      const flush = () => new Promise((r) => setTimeout(r, 0));
      const mkReply = (impl) => {
        const acks = [];
        const sb = { console, Promise, setTimeout, mcpHandleUiCmd: impl };
        vm.createContext(sb);
        vm.runInContext(extractFunction('mcpUiCmdReply'), sb);
        sb.mcpUiCmdReply({ cmdId: 7, op: 'ble', payload: {} }, (a) => acks.push(a));
        return acks;
      };
      const a1 = mkReply(() => ({ ok: true, value: { n: 1 } }));
      await flush();
      check(a1.length === 1 && a1[0].ok === true && a1[0].value.n === 1 && a1[0].cmdId === 7,
        '同步返回的分支：回执原样带上 ok / value / cmdId', JSON.stringify(a1));
      const a2 = mkReply(() => Promise.resolve({ ok: true, value: { prop: 'notify', changed: true } }));
      await flush();
      check(a2.length === 1 && a2[0].ok === true && a2[0].value.changed === true,
        '**返回 Promise 的分支也要回执真实结果**（不 await 就会变成"前端执行失败"）', JSON.stringify(a2));
      const a3 = mkReply(() => Promise.resolve({ ok: false, error: '读 RSSI 失败: 设备未连接' }));
      await flush();
      check(a3.length === 1 && a3[0].ok === false && /设备未连接/.test(a3[0].error),
        '返回 Promise 的失败分支：错误原因要原样带给客户端', JSON.stringify(a3));
      const a4 = mkReply(() => { throw new Error('同步炸了'); });
      await flush();
      check(a4.length === 1 && a4[0].ok === false && /同步炸了/.test(a4[0].error),
        '同步抛异常 → 回执里带原因（不再是一句无信息量的失败）', JSON.stringify(a4));
      const a5 = mkReply(() => Promise.reject(new Error('异步炸了')));
      await flush();
      check(a5.length === 1 && a5[0].ok === false && /异步炸了/.test(a5[0].error),
        'Promise 被拒 → 同样回执原因（绝不让后端干等到 5 秒超时）', JSON.stringify(a5));
      const a6 = mkReply(() => ({ ok: false, invalidParams: true, error: 'char 不能为空' }));
      await flush();
      check(a6.length === 1 && a6[0].invalidParams === true && a6[0].ok === false,
        'notFound / invalidParams 照旧回传（后端靠它们判 -32602）', JSON.stringify(a6));
      const a7 = mkReply(() => ({ ok: false }));
      await flush();
      check(a7.length === 1 && a7[0].ok === false && a7[0].error === null,
        '（边界）前端没给原因时 error 就是 null —— 后端会兜成"前端执行失败"，这是最后一手');
      check(/Promise\.resolve\(res\)\.then\(send, function\(e\)/.test(html)
        && /mcpUiCmdReply\(\(ev && ev\.payload\) \|\| \{\}/.test(html),
        'listener 走同一个 mcpUiCmdReply（生产与单测同一条路）');
    }

    // ---- 通用桥也能读到扫描结果（用户 2026-09："连接器读不到扫描结果列表"）----
    // 设备卡片是动态 div、不在控件注册表里，所以只有通用桥的客户端原先没有任何入口。
    {
      const sbScan = {
        console,
        _bleScanning: true,
        _bleSelected: 'AA:BB:CC:DD:EE:02',
        _bleDevices: [
          { address: 'AA:BB:CC:DD:EE:01', name: 'Ai-WB2', rssi: -55 },
          { address: 'AA:BB:CC:DD:EE:02', name: '', rssi: null },
        ],
      };
      vm.createContext(sbScan);
      vm.runInContext(extractFunction('mcpBleScanResult'), sbScan);
      const r = sbScan.mcpBleScanResult(0);
      check(r.total === 2 && r.returned === 2 && r.scanning === true && r.note === null,
        'mcpBleScanResult：全量给出扫描结果（含 scanning / total）', JSON.stringify(r));
      check(r.devices[0].mac === 'AA:BB:CC:DD:EE:01' && r.devices[0].name === 'Ai-WB2'
        && r.devices[0].rssi === -55,
        '**每台设备都带 MAC / 名称 / RSSI**（不是只给数量）', JSON.stringify(r.devices[0]));
      check(r.devices[0].selected === false && r.devices[1].selected === true,
        'selected 跟着面板当前选中走', JSON.stringify(r.devices.map((d) => d.selected)));
      sbScan._bleDevices = new Array(30).fill(0).map((_, i) => ({ address: 'AA:BB:CC:DD:EE:' + i, rssi: -50 }));
      const rl = sbScan.mcpBleScanResult(10, 0);
      check(rl.total === 30 && rl.returned === 10 && rl.truncated === true && rl.hasMore === true
        && rl.nextOffset === 10,
        'limit=10 时只回前 10 台，并给出 hasMore / nextOffset',
        JSON.stringify({ total: rl.total, returned: rl.returned, next: rl.nextOffset }));
      check(/还有 20 台：用 offset=10/.test(rl.note), 'note 直接给出下一页的 offset', rl.note);
      // 翻页：**offset 真的换页**（用户 2026-09："limit 只能设上限，没有分页/offset"）
      const rp = sbScan.mcpBleScanResult(10, 10);
      check(rp.offset === 10 && rp.returned === 10 && rp.devices[0].mac === 'AA:BB:CC:DD:EE:10'
        && rp.nextOffset === 20,
        'offset=10 真的从第 11 台开始（不是又从头给一遍）', JSON.stringify(rp.devices[0]));
      const rLast = sbScan.mcpBleScanResult(10, 25);
      check(rLast.returned === 5 && rLast.hasMore === false && rLast.nextOffset === null
        && rLast.note === null,
        '最后一页：不足一页、hasMore=false、nextOffset=null',
        JSON.stringify({ returned: rLast.returned, hasMore: rLast.hasMore }));
      // truncated 与 hasMore 必须是**同一个含义**：原来 truncated 算的是"返回条数 < 总数"，
      // offset>0 时最后一页也会是 true —— 同一个响应里"后面没有了"和"这条被截断了"自相矛盾。
      check(rLast.truncated === false && rp.truncated === true,
        'truncated 与 hasMore 同义（最后一页不能又说"还有"又说"被截断"）',
        JSON.stringify({ lastPage: rLast.truncated, page2: rp.truncated }));
      const rOver = sbScan.mcpBleScanResult(10, 999);
      check(rOver.returned === 0 && rOver.total === 30 && /越界/.test(rOver.note),
        'offset 越界时如实说清（不是静默空列表）', rOver.note);
      sbScan._bleDevices = [];
      sbScan._bleScanning = false;
      const re = sbScan.mcpBleScanResult(0, 0);
      check(re.total === 0 && /先开扫描/.test(re.note), '空列表的 note 说清下一步', re.note);
      check(/sec === 'bleDevices'/.test(html)
        && !/scanResult: mcpBleScanResult\(10, 0\)/.test(html)
        && /mcpBleScanResult\(isNaN\(bleLim\) \? 10 : bleLim,/.test(html)
        && /isNaN\(bleOff\) \? 0 : bleOff/.test(html),
        'ui_get_state 的 ble 段：默认仍是精简的前 10 台，但 limit/offset **真的透传**（原来写死 (10,0)）');
      check(/out = mcpBleScanResult\(parseInt\(payload\.limit, 10\), parseInt\(payload\.offset, 10\)\);/.test(html),
        'bleDevices 段同样支持 limit / offset 分页（通用桥也要能一页页翻）');
      // 两个"运行时设备表"区段都要在**报错提示**与**工具 schema**里同时出现：
      // 少一边的表现是静默的 —— 照描述传参，前端回一句"没有这个区段"，两端单测却都是绿的。
      check(/可用：serial \/ wsl \/ ble \/ bleDevices \/ wslDevices \/ theme/.test(html)
        && /"bleDevices"/.test(fs.readFileSync(path.join(root, 'src-tauri', 'src', 'mcp', 'protocol.rs'), 'utf8'))
        && /"wslDevices"/.test(fs.readFileSync(path.join(root, 'src-tauri', 'src', 'mcp', 'protocol.rs'), 'utf8')),
        '区段写错时的报错与工具 schema 里都列出了 bleDevices 与 wslDevices（AI 靠它们发现这两个入口）');
      const protoPaging = fs.readFileSync(path.join(root, 'src-tauri', 'src', 'mcp', 'protocol.rs'), 'utf8');
      check(/"offset": \{ "type": "number"/.test(protoPaging)
        && /extra\["offset"\] = json!\(off\)/.test(protoPaging)
        && /pub const MAX_BLE_DEVICE_PAGE/.test(protoPaging)
        && /lim > MAX_BLE_DEVICE_PAGE/.test(protoPaging),
        'ble_list_devices 的 offset 有 schema、真进了 payload、页大小有上限');
    }

    // ---- ADB 语义层（MCP 的 adb_* 工具）：前端分支、危险表、跨端对齐 + 真实 handler 行为 ----
    // AGENTS #11：假前端（Rust 侧）只证明那一半；前端这一半必须用**真实函数**跑。
    // 这里跑的是真的 `mcpAdbOp` + 真的 `openAdbSession`/`closeAdbSession`（xterm 与 document 用假的），
    // 所以"openShell 到底有没有走面板那条路""PTY id 从哪来"是实测出来的，不是靠读源码猜的。
    {
      const proto = fs.readFileSync(path.join(root, 'src-tauri', 'src', 'mcp', 'protocol.rs'), 'utf8');
      const bridgeSrc = fs.readFileSync(path.join(root, 'src-tauri', 'src', 'mcp', 'bridge.rs'), 'utf8');
      check(/if \(op === 'adb'\) return mcpAdbOp\(payload\)/.test(html) && /function mcpAdbOp\(payload\)/.test(html),
        'ui_call 的 adb 面板接上了 mcpAdbOp（与 serial / ble 同构）');
      for (const a of ['listDevices', 'openShell', 'shellWrite', 'shellResize', 'closeShell']) {
        check(html.indexOf("action === '" + a + "'") >= 0, "mcpAdbOp 有 " + a + " 分支");
      }

      // 跨端：Rust 的 adb_* 界面工具 ↔ 前端 action（"后端发了、前端没分支"会静默失败，
      // 而两边各自测自己那一半时全是绿的）
      const adbPairs = [['adb_list_devices', 'listDevices'], ['adb_open_shell', 'openShell'],
                        ['adb_shell_write', 'shellWrite'], ['adb_shell_resize', 'shellResize'],
                        ['adb_close_shell', 'closeShell']];
      const badAdbPairs = adbPairs.filter(p => proto.indexOf('"' + p[0] + '"') < 0
        || proto.indexOf('adb_call(core, "' + p[1] + '"') < 0);
      check(badAdbPairs.length === 0, '每个 adb_* 界面工具都能映射到前端的 action',
        JSON.stringify(badAdbPairs));
      // 反过来扫"Rust 真会发的每个 adb action"（不靠上面那张手写的表，表会漂）
      const adbActions = [...new Set([...proto.matchAll(/adb_call\(core, "([a-zA-Z]+)"/g)].map(m => m[1]))];
      check(adbActions.length >= 5, '扫到了后端的 ADB 动作（不是空扫）', adbActions.join(','));
      const missingAdb = adbActions.filter(a => html.indexOf("action === '" + a + "'") < 0);
      check(missingAdb.length === 0, '前端实现了后端会发的每个 ADB 动作', missingAdb.join(',') || '(全都有)');

      // adb_shell_read 是**纯后端**：它不该有前端分支（有的话说明偷偷走了界面桥）
      check(/"adb_shell_read" => adb_shell_read\(core, args\)/.test(proto)
        && /fn adb_shell_read\(core: &Arc<McpCore>, args: &Value\)/.test(proto)
        && html.indexOf("action === 'shellRead'") < 0,
        'adb_shell_read 是纯后端工具（读日志中心，不走前端桥）');
      check(/const CHANNEL: &str = "adb:rx";/.test(proto)
        && /loghub::hub\(\)\.tail\(CHANNEL, since, want\)/.test(proto),
        'adb_shell_read 读的是日志中心 adb:rx（与界面终端同一份数据的旁路）');
      // 生产端旁路：PTY 读线程要多推一份，且**原队列照旧推给前端**——
      // 工具层绝不去 drain 那个单消费者队列（AGENTS #6；抢走会让界面丢数据）
      check(/crate::mcp::loghub::hub\(\)\.push\(\s*"adb:rx"/.test(mainRs)
        && /if tx\.send\(buf\[\.\.n\]\.to_vec\(\)\)\.is_err\(\) \{ break; \}/.test(mainRs),
        'ADB 输出在**生产端**（PTY 读线程）旁路进 LogHub，原队列照旧推给前端');
      check(!/session\.output\.try_recv/.test(proto) && !/\.output\.try_recv/.test(proto),
        '工具层绝不去 drain 面板轮询的那个队列（AGENTS #6）');

      // 危险表：只有"在设备上开 shell / 真的执行"这两个要确认
      const dangerSrc = (/pub const DANGER_TOOLS: &\[\(&str, &str\)\] = &\[([\s\S]*?)\n\];/.exec(proto)
        || ['', ''])[1];
      check(/adb_open_shell/.test(dangerSrc) && /adb_shell_write/.test(dangerSrc),
        '危险动作表里有 adb_open_shell / adb_shell_write（在别人的设备上执行 = 撤不回来）');
      const adbNotDanger = ['adb_list_devices', 'adb_shell_read', 'adb_shell_resize', 'adb_close_shell']
        .filter(n => dangerSrc.indexOf('"' + n + '"') >= 0);
      check(adbNotDanger.length === 0,
        'ADB 的读与一般写**不**要求 confirm（要求了会让 Agent 以为普通操作也能"确认了事"）',
        adbNotDanger.join(','));
      const writeToolsSrc = (/pub const WRITE_TOOLS: &\[&str\] = &\[([\s\S]*?)\];/.exec(proto) || ['', ''])[1];
      const missWrite = ['adb_open_shell', 'adb_shell_write', 'adb_shell_resize', 'adb_close_shell']
        .filter(n => writeToolsSrc.indexOf('"' + n + '"') < 0);
      check(missWrite.length === 0, 'ADB 的四个写工具都在 WRITE_TOOLS 里（只读模式拦得下）',
        missWrite.join(','));

      // 上限：常量存在、真的执行、也报给了客户端
      check(/MAX_ADB_WRITE_CHARS/.test(proto)
        && /data\.chars\(\)\.count\(\) > MAX_ADB_WRITE_CHARS/.test(proto)
        && /"maxAdbWriteChars": MAX_ADB_WRITE_CHARS/.test(proto),
        'adb_shell_write 的单次上限有常量、真的执行、也进了 mcp_limits');
      check(/pub const MAX_ADB_COLS: u64 = 1000;/.test(proto) && /pub const MAX_ADB_ROWS: u64 = 1000;/.test(proto)
        && /check_adb_dim\("cols", cols, MAX_ADB_COLS\)/.test(proto)
        && /check_adb_dim\("rows", rows, MAX_ADB_ROWS\)/.test(proto),
        'adb_shell_resize 的 cols/rows 有区间闸门（2~1000，在碰界面之前）');
      // 参数必须**真的进 payload**（只 require_str 校验却忘了放进 extra，前端永远收不到 —— batch 4 踩过）
      check(/adb_call\(core, "shellWrite", json!\(\{ "data": data \}\)\)/.test(proto)
        && /adb_call\(core, "shellResize", json!\(\{ "cols": cols, "rows": rows \}\)\)/.test(proto)
        && /extra\["serial"\] = json!\(s\)/.test(proto),
        'ADB 的参数真的进了 payload（不是只校验、不转发）');

      // 桥超时：前端自己的等待上限必须**小于**桥的超时（与 BLE connect 同一类假失败）
      const feAdbWait = Number((/var ADB_OPEN_WAIT_MS = (\d+);/.exec(html) || [0, 0])[1]);
      const adbDeviceMs = Number((/UI_TIMEOUT_DEVICE_MS: u64 = ([0-9_]+)/.exec(bridgeSrc) || [0, '0'])[1].replace(/_/g, ''));
      check(feAdbWait > 0 && feAdbWait < adbDeviceMs,
        'ADB 开 shell 的前端等待上限小于桥的设备档超时（否则慢一点的成功会变成 -32004 假失败）',
        JSON.stringify({ feAdbWait, adbDeviceMs }));
      check(/fn timeout_for\([\s\S]{0,700}"openShell" => UI_TIMEOUT_DEVICE_MS/.test(bridgeSrc),
        '桥按 action 给 adb.openShell 设备档超时（只定义不调用 = 没改）');

      // ---- mcpAdbOp 行为（真 handler + 假 DOM）----
      // `openAdbSession` 是真函数：它自己建会话元素、调 xterm、invoke('adb_open_shell')，
      // 把 `_adbPtyId` 写进元素 —— 我们只把 xterm / document / invoke 换成假的。
      const mkAdbEnv = (opts) => {
        opts = opts || {};
        const calls = [];
        let now = 0;
        const timers = [];
        // 同步 thenable：让 promise 链在**同一个 tick** 内 settle，测试才能同步读结果。
        // 注意必须真的做"链式传递"（`then` 返回一个**跟着父 promise 走**的子 promise）：
        // 简化成"读一眼当前值"会让 `p.then(f).catch(g)` 在 f 还没回来时就把 undefined 定下来，
        // 于是"等满超时才失败"这条断言永远测不到（第一版就是这么假绿的）。
        function SyncPromise(fn) {
          const self = this;
          self._v = undefined; self._e = undefined; self._has = false; self._waiting = [];
          self._resolve = (v) => {
            if (self._has) return;
            self._has = true; self._v = v; self._drain();
          };
          self._reject = (e) => {
            if (self._has) return;
            self._has = true; self._e = e; self._drain();
          };
          if (fn) {
            try { fn(self._resolve, self._reject); } catch (err) { self._reject(err); }
          }
        }
        SyncPromise.prototype._drain = function() {
          const self = this;
          const waiters = self._waiting;
          self._waiting = [];
          waiters.forEach(function(w) {
            let r;
            if (self._e !== undefined) {
              if (!w.g) { w.child._reject(self._e); return; }
              r = w.g(self._e);
            } else {
              r = w.f ? w.f(self._v) : self._v;
            }
            if (r && typeof r.then === 'function') {
              r.then(function(v) { w.child._resolve(v); }, function(e) { w.child._reject(e); });
            } else {
              w.child._resolve(r);
            }
          });
        };
        SyncPromise.prototype.then = function(f, g) {
          const child = new SyncPromise();
          this._waiting.push({ f: f, g: g, child: child });
          if (this._has) this._drain();
          return child;
        };
        SyncPromise.prototype.catch = function(g) { return this.then(null, g); };
        const resolvedP = (v) => new SyncPromise(function(res) { res(v); });

        const byId = {};
        const mkEl = (id) => {
          const e = {
            id: id || '', style: {}, innerHTML: '', children: [], parentNode: null,
            offsetParent: null, _attrs: {},
            getAttribute(k) { return (k in e._attrs) ? e._attrs[k] : null; },
            setAttribute(k, v) { e._attrs[k] = v; },
            appendChild(c) { e.children.push(c); c.parentNode = e; if (c.id) byId[c.id] = c; return c; },
            removeChild(c) { e.children = e.children.filter(x => x !== c); },
            focus() {}, addEventListener() {},
            querySelector() { return null; },
            querySelectorAll() { return []; },
          };
          if (id) byId[id] = e;
          return e;
        };
        const pane = mkEl('adb-pane');
        pane.style.display = opts.paneVisible ? 'flex' : 'none';
        let paneToggles = 0;
        const area = mkEl('');
        area.querySelector = (sel) => {
          if (sel === '.no-scrollbar') return null;
          return area.children.filter(c => /^adb-session-/.test(c.id))[0] || null;
        };
        area.querySelectorAll = () => area.children.filter(c => /^adb-session-/.test(c.id));
        const toggleBtn = mkEl('adbToggleBtn');
        toggleBtn.click = () => {
          paneToggles++;
          if (pane.style.display === 'none') {
            pane.style.display = 'flex';
            // 真面板第一次打开时才把 #adb-sessionArea 拼进 DOM（openAdb 的 innerHTML）
            byId['adb-sessionArea'] = area;
          } else {
            pane.style.display = 'none';
          }
        };
        if (opts.paneVisible) byId['adb-sessionArea'] = area;

        function FakeTerminal() {
          this.cols = 120; this.rows = 40; this.element = null;
        }
        FakeTerminal.prototype.open = function(box) {
          this.element = { parentElement: box };   // box.offsetParent === null → syncAdbTermSize 直接返回
        };
        FakeTerminal.prototype.writeln = function() {};
        FakeTerminal.prototype.write = function() {};
        FakeTerminal.prototype.focus = function() {};
        FakeTerminal.prototype.dispose = function() {};
        FakeTerminal.prototype.scrollToBottom = function() {};
        FakeTerminal.prototype.onResize = function(cb) { this._resizeCb = cb; };
        FakeTerminal.prototype.onData = function(cb) { this._dataCb = cb; };

        const devices = opts.devices || [];
        const invoke = (cmd, a) => {
          calls.push({ cmd, args: a });
          if (cmd === 'adb_devices') {
            if (opts.devicesFail) return new SyncPromise((res, rej) => rej(opts.devicesFail));
            return resolvedP(devices);
          }
          if (cmd === 'adb_open_shell') {
            if (opts.openFail) return new SyncPromise((res, rej) => rej(opts.openFail));
            if (opts.openNever) return new SyncPromise(() => {});   // 永不 settle：模拟 adb 卡住
            return resolvedP('adb-pty-1');
          }
          if (cmd === 'adb_shell_write' && opts.writeFail) {
            return new SyncPromise((res, rej) => rej(opts.writeFail));
          }
          if (cmd === 'adb_shell_resize' && opts.resizeFail) {
            return new SyncPromise((res, rej) => rej(opts.resizeFail));
          }
          return resolvedP({});
        };

        const sb = {
          console, Promise: SyncPromise, Uint8Array, parseInt, isNaN, Error, Array,
          setTimeout: (cb) => { timers.push(cb); return timers.length; },
          clearTimeout() {},
          setInterval: () => 1, clearInterval() {},
          Date: { now: () => now },
          Terminal: FakeTerminal,
          window: {},              // 没有 ResizeObserver：走不到那条分支
          document: {
            getElementById: (id) => byId[id] || null,
            createElement: () => mkEl(''),
          },
          invoke,
          _adbSessions: 0,
          // 顶层 `var ADB_OPEN_WAIT_MS` 不在被抽取的函数里，得**按源码里的真值**注入
          // （测试里那个"等满上限就超时"的断言依赖它）
          ADB_OPEN_WAIT_MS: Number((/var ADB_OPEN_WAIT_MS = (\d+);/.exec(html) || [0, 0])[1]),
        };
        sb.calls = calls;
        sb.area = area;
        sb.pane = pane;
        sb.paneToggles = () => paneToggles;
        sb.setNow = (v) => { now = v; };
        sb.tickTimers = (advanceMs) => { now += (advanceMs || 0); const cb = timers.shift(); if (cb) cb(); };
        sb.pendingTimers = () => timers.length;
        vm.createContext(sb);
        vm.runInContext([
          'function syncAdbTermSize(el) {',
          '    var t = el && el._adbTerm;',
          '    if (!t) return;',
          '    var box = t.element && t.element.parentElement;',
          '    if (!box || box.offsetParent === null) return;',
          '}',
        ].join('\n'), sb);
        vm.runInContext(['mcpAdbOp', 'adbUtf8Bytes', 'adbSessionEl', 'adbSessionValue',
                         'adbEnsurePaneVisible', 'mcpRevealPaneFor', 'openAdbSession',
                         'closeAdbSession', 'setAdbPollRate'].map(extractFunction).join('\n'), sb);
        return sb;
      };
      const settledAdb = (x) => (x && typeof x.then === 'function') ? x._v : x;
      const twoDevices = [
        { serial: 'emulator-5554', state: 'device', model: 'sdk_gphone64_x86_64', product: 'sdk' },
        { serial: '0123456789ABCDEF', state: 'unauthorized', model: 'Pixel 7', product: 'panther' },
      ];

      // ① listDevices：真去问后端（与面板「刷新」同一个命令），并把状态说清楚
      const envL = mkAdbEnv({ devices: twoDevices });
      const lv = settledAdb(envL.mcpAdbOp({ action: 'listDevices' }));
      check(lv.ok === true && envL.calls.length === 1 && envL.calls[0].cmd === 'adb_devices'
        && lv.value.total === 2 && lv.value.ready === 1
        && lv.value.devices[0].serial === 'emulator-5554'
        && lv.value.devices[0].model === 'sdk_gphone64_x86_64',
        'adb_list_devices：真的去问后端 adb_devices，并区分"几台 / 几台可用"',
        JSON.stringify({ calls: envL.calls, value: lv.value }));
      const envL2 = mkAdbEnv({ devices: [] });
      const lv2 = settledAdb(envL2.mcpAdbOp({ action: 'listDevices' }));
      check(lv2.ok === true && lv2.value.total === 0 && /没有 ADB 设备/.test(lv2.value.note)
        && /允许 USB 调试/.test(lv2.value.note),
        'adb_list_devices：一台都没有时 note 说清下一步（插设备 / 允许 USB 调试）', lv2.value.note);
      const envL3 = mkAdbEnv({ devicesFail: '未找到 adb 可执行文件' });
      const lv3 = settledAdb(envL3.mcpAdbOp({ action: 'listDevices' }));
      check(lv3.ok === false && lv3.invalidParams !== true
        && String(lv3.error).indexOf('未找到 adb 可执行文件') >= 0,
        'adb_list_devices：没有 adb 时如实回 ok:false（不带 invalidParams → 工具层给 -32006"先装/放好 adb"）',
        JSON.stringify(lv3));
      const envL4 = mkAdbEnv({ devices: [twoDevices[1]] });
      const lv4 = settledAdb(envL4.mcpAdbOp({ action: 'listDevices' }));
      check(lv4.ok === true && lv4.value.ready === 0 && /一台都不可用/.test(lv4.value.note),
        'adb_list_devices：有设备但都不 available 时 note 说清（unauthorized 要设备上点允许）', lv4.value.note);

      // ② openShell：走真的 openAdbSession（建会话元素 + xterm + invoke('adb_open_shell')），
      //    并**轮询到 _adbPtyId 真的出现**才回执；顺带把 ADB 页切出来
      const envO = mkAdbEnv({ devices: twoDevices, paneVisible: false });
      const ov = settledAdb(envO.mcpAdbOp({ action: 'openShell', serial: 'emulator-5554' }));
      check(ov.ok === true && ov.value.opened === true && ov.value.serial === 'emulator-5554'
        && ov.value.cols === 120 && ov.value.rows === 40,
        'adb_open_shell：开出来之后才回执（serial/cols/rows 来自真实会话元素）', JSON.stringify(ov));
      check(envO.calls.filter(c => c.cmd === 'adb_open_shell').length === 1
        && envO.calls.filter(c => c.cmd === 'adb_open_shell')[0].args.serial === 'emulator-5554',
        'adb_open_shell：真的调了 adb_open_shell（走 openAdbSession 那条路）', JSON.stringify(envO.calls));
      check(envO.pane.style.display === 'flex' && envO.paneToggles() === 1,
        'adb_open_shell：先把 ADB 页显示出来（用户得看得见；隐藏时 PTY 尺寸也会停在默认值）',
        JSON.stringify({ display: envO.pane.style.display, toggles: envO.paneToggles() }));
      check(!!envO.area.children[0] && envO.area.children[0]._adbPtyId === 'adb-pty-1'
        && envO.area.children[0]._adbSerial === 'emulator-5554',
        'adb_open_shell：会话元素上真有 _adbPtyId（不是"点完就当开好了"）',
        JSON.stringify(envO.area.children.map(c => ({ id: c.id, pty: c._adbPtyId }))));

      // 没给 serial：用第一台 state=device 的设备
      const envO2 = mkAdbEnv({ devices: twoDevices, paneVisible: true });
      const ov2 = settledAdb(envO2.mcpAdbOp({ action: 'openShell' }));
      check(ov2.ok === true && ov2.value.serial === 'emulator-5554'
        && envO2.paneToggles() === 0,
        'adb_open_shell：serial 省略时用第一台可用的；ADB 页已经显示时一个多余的点都不发',
        JSON.stringify({ value: ov2.value, toggles: envO2.paneToggles() }));

      // 没有可用设备 / serial 写错 / adb 卡住：三种失败都要如实、可行动
      const envO3 = mkAdbEnv({ devices: [twoDevices[1]], paneVisible: true });
      const ov3 = settledAdb(envO3.mcpAdbOp({ action: 'openShell' }));
      check(ov3.ok === false && /没有可用的 ADB 设备/.test(ov3.error)
        && envO3.calls.filter(c => c.cmd === 'adb_open_shell').length === 0,
        'adb_open_shell：这台机器没有可用设备时**如实失败且不去开**（不留给用户一个坏终端）',
        JSON.stringify(ov3));
      const envO4 = mkAdbEnv({ devices: twoDevices, paneVisible: true });
      const ov4 = settledAdb(envO4.mcpAdbOp({ action: 'openShell', serial: 'nope' }));
      check(ov4.ok === false && ov4.invalidParams === true
        && String(ov4.error).indexOf('emulator-5554') > 0,
        'adb_open_shell：serial 不存在 → invalidParams（-32602）并列出可选设备', JSON.stringify(ov4));
      const envO5 = mkAdbEnv({ devices: twoDevices, paneVisible: true, openFail: '未找到 adb 可执行文件' });
      const ov5 = settledAdb(envO5.mcpAdbOp({ action: 'openShell' }));
      check(ov5.ok === false && String(ov5.error).indexOf('未找到 adb 可执行文件') >= 0,
        'adb_open_shell：adb_open_shell 失败 → ok:false 且带上真实原因（openAdbSession 把它留在 _adbOpenError）',
        JSON.stringify(ov5));
      const envO6 = mkAdbEnv({ devices: twoDevices, paneVisible: true, openNever: true });
      const p6 = envO6.mcpAdbOp({ action: 'openShell' });
      check(settledAdb(p6) === undefined && envO6.pendingTimers() > 0,
        'adb_open_shell：（前置）adb_open_shell 永不回来时，前端确实在轮询等（而不是立刻当成功）');
      envO6.tickTimers(Number((/var ADB_OPEN_WAIT_MS = (\d+);/.exec(html) || [0, 0])[1]) + 1);
      const ov6 = settledAdb(p6);
      check(ov6 && ov6.ok === false && /秒内没拿到 PTY 会话/.test(ov6.error),
        'adb_open_shell：等满 ADB_OPEN_WAIT_MS 后如实超时失败（不会无限等，也不会假成功）',
        JSON.stringify(ov6));

      // ③ shellWrite：把 data 交给 adb_shell_write，sessionId 必须是**真会话拿到的那一个**
      const envW = mkAdbEnv({ devices: twoDevices, paneVisible: true });
      settledAdb(envW.mcpAdbOp({ action: 'openShell' }));
      const wv = settledAdb(envW.mcpAdbOp({ action: 'shellWrite', data: 'ls -l\n' }));
      const wCall = envW.calls.filter(c => c.cmd === 'adb_shell_write')[0];
      check(wv.ok === true && !!wCall && wCall.args.sessionId === 'adb-pty-1'
        && wCall.args.data === 'ls -l\n' && wv.value.written === true && wv.value.bytes === 6,
        'adb_shell_write：走面板终端同一条命令，data/sessionId 原样交给后端',
        JSON.stringify({ call: wCall, value: wv.value }));
      const envW2 = mkAdbEnv({ devices: twoDevices, paneVisible: true });
      settledAdb(envW2.mcpAdbOp({ action: 'openShell' }));
      const wv2 = settledAdb(envW2.mcpAdbOp({ action: 'shellWrite', data: '中文' }));
      check(wv2.value.bytes === 6, 'adb_shell_write：bytes 是真实 UTF-8 字节数（不是字符数）', wv2.value.bytes);
      const envW3 = mkAdbEnv({ devices: twoDevices, paneVisible: true });
      check(envW3.mcpAdbOp({ action: 'shellWrite', data: 'ls' }).ok === false
        && envW3.mcpAdbOp({ action: 'shellWrite', data: '' }).invalidParams === true,
        'adb_shell_write：没开会话 / data 为空分别如实报（后者是参数问题 → -32602）');
      const envW4 = mkAdbEnv({ devices: twoDevices, paneVisible: true, writeFail: '会话已关闭' });
      settledAdb(envW4.mcpAdbOp({ action: 'openShell' }));
      const wv4 = settledAdb(envW4.mcpAdbOp({ action: 'shellWrite', data: 'ls' }));
      check(wv4.ok === false && String(wv4.error).indexOf('会话已关闭') >= 0,
        'adb_shell_write：底层写失败 → ok:false（不谎报成功）', JSON.stringify(wv4));

      // ④ shellResize / closeShell
      const envR = mkAdbEnv({ devices: twoDevices, paneVisible: true });
      settledAdb(envR.mcpAdbOp({ action: 'openShell' }));
      const rv = settledAdb(envR.mcpAdbOp({ action: 'shellResize', cols: 100, rows: 30 }));
      const rCall = envR.calls.filter(c => c.cmd === 'adb_shell_resize')[0];
      check(rv.ok === true && !!rCall && rCall.args.cols === 100 && rCall.args.rows === 30
        && rCall.args.sessionId === 'adb-pty-1' && /可能随后改回/.test(rv.value.note),
        'adb_shell_resize：真的把 cols/rows 推给后端，并说清"面板同步可能改回去"',
        JSON.stringify({ call: rCall, value: rv.value }));
      const envR2 = mkAdbEnv({ devices: twoDevices, paneVisible: true });
      settledAdb(envR2.mcpAdbOp({ action: 'openShell' }));
      check(envR2.mcpAdbOp({ action: 'shellResize', cols: 0, rows: 30 }).invalidParams === true
        && envR2.mcpAdbOp({ action: 'shellResize', cols: 100, rows: 1 }).invalidParams === true,
        'adb_shell_resize：cols/rows < 2 → invalidParams（与前端文档里 2~1000 的说法一致）');
      const envC = mkAdbEnv({ devices: twoDevices, paneVisible: true });
      settledAdb(envC.mcpAdbOp({ action: 'openShell' }));
      const cv = settledAdb(envC.mcpAdbOp({ action: 'closeShell' }));
      check(cv.ok === true && cv.value.closed === true && cv.value.serial === 'emulator-5554'
        && envC.area.children.length === 0
        && envC.calls.filter(c => c.cmd === 'adb_shell_close').length === 1,
        'adb_close_shell：复用面板的 closeAdbSession（会话元素被移除、PTY 被 kill）',
        JSON.stringify({ value: cv.value, children: envC.area.children.length, calls: envC.calls }));
      const envC2 = mkAdbEnv({ devices: twoDevices, paneVisible: true });
      const cv2 = settledAdb(envC2.mcpAdbOp({ action: 'closeShell' }));
      check(cv2.ok === true && cv2.value.closed === false && /本来就没有/.test(cv2.value.note)
        && envC2.calls.length === 0,
        'adb_close_shell：本来就没开时幂等返回（不是错误，也不去打后端）', JSON.stringify(cv2));
      const envX = mkAdbEnv({ devices: twoDevices, paneVisible: true });
      check(envX.mcpAdbOp({ action: 'nope' }).invalidParams === true,
        'mcpAdbOp：不认识的 action → invalidParams（工具层据此给 -32602）');
    }
    const protoSrc = fs.readFileSync(path.join(root, 'src-tauri', 'src', 'mcp', 'protocol.rs'), 'utf8');
    const usizeOf = name => {
      const m = new RegExp(name + '\\s*:\\s*usize\\s*=\\s*([0-9_]+)').exec(protoSrc);
      return m ? Number(m[1].replace(/_/g, '')) : -1;
    };
    check(sbSide.QCMD_FILE_MAX_ITEMS === usizeOf('MAX_QUICK_CMD_ITEMS') &&
          sbSide.QCMD_FILE_MAX_LABEL === usizeOf('MAX_QUICK_CMD_LABEL_CHARS') &&
          sbSide.QCMD_FILE_MAX_VALUE === usizeOf('MAX_QUICK_CMD_VALUE_CHARS'),
      '前端 QCMD_FILE_* 与 mcp 侧 MAX_QUICK_CMD_* 数值一致（跨端漂移当场红）',
      [sbSide.QCMD_FILE_MAX_ITEMS, sbSide.QCMD_FILE_MAX_LABEL, sbSide.QCMD_FILE_MAX_VALUE].join(','));

    // ---- 指令上限：**写入口**也要把关（2026-09）----
    // 原来这三个上限只有**读入端**在执行（超过 500 条 / 4096 字符时截断或跳过），写入口完全不拦：
    // 内存里越过这条线 → 写回的文件超限 → 重载被截断 → 之后每次写回都用"截断后的模型"整份覆盖
    // 用户的文件 = 不可逆丢数据。所以新增/改名/改内容都要在入口处挡住，并**如实报失败**。
    {
      sbSide.monitors.limitTest = { quickGroups: [{ id: 'lg1', name: '循环 1',
        items: new Array(sbSide.QCMD_FILE_MAX_ITEMS).fill(0)
          .map(() => ({ label: '', value: 'x', seq: 0, timeout: 3000, hex: false })) }] };
      check(sbSide.qcmdItemTotal('limitTest') === sbSide.QCMD_FILE_MAX_ITEMS,
        'qcmdItemTotal 数的是跨组条目总数', sbSide.qcmdItemTotal('limitTest'));
      check(sbSide.addQcmdItem('limitTest', 'lg1') === false,
        '到上限时 addQcmdItem 必须拒绝并返回 false（调用方据此如实报失败）');
      check(sbSide.qcmdItemTotal('limitTest') === sbSide.QCMD_FILE_MAX_ITEMS,
        '被拒绝之后条数不能变（没留下空条目）', sbSide.qcmdItemTotal('limitTest'));
      sbSide.monitors.limitTest.quickGroups[0].items.pop();
      check(sbSide.addQcmdItem('limitTest', 'lg1') === true,
        '少一条之后又能加（上限是"最多 N 条"，不是"到 N 条就永久锁死"）');

      // 排序目标非法时**什么都不做**：`splice(NaN, 0, …)` 会被当成 0，于是"参数写错"
      // 静默变成"把这一组挪到最前面"——最上面那组是循环起点，后果不是纯视觉的。
      sbSide.monitors.mvTest = { quickGroups: [{ id: 'ga', name: 'A', items: [] },
                                              { id: 'gb', name: 'B', items: [] }] };
      const mvBad = sbSide.qcmdMoveGroup('mvTest', 'gb', '不是数字');
      check(mvBad === false && sbSide.monitors.mvTest.quickGroups[0].id === 'ga',
        '排序目标非法时不动列表（原来会把组挪到第 0 位 = 循环起点）',
        JSON.stringify(sbSide.monitors.mvTest.quickGroups.map(g => g.id)));

      check(sbSide.qcmdValueTooLong('A'.repeat(sbSide.QCMD_FILE_MAX_VALUE)) === null,
        '内容正好等于上限要放行（边界不多拦一个字符）');
      const vTooLong = sbSide.qcmdValueTooLong('A'.repeat(sbSide.QCMD_FILE_MAX_VALUE + 1));
      check(!!vTooLong && vTooLong.indexOf(String(sbSide.QCMD_FILE_MAX_VALUE)) > 0,
        '内容超一个字符就报错，且报错里说清上限是多少', vTooLong);

      // 接线：MCP 的两个改列表分支都要用上（满员 → 无 invalidParams → 后端 -32006"先删几条"；
      // 内容超长 → invalidParams → -32602"改参数重试"，两者语义不同，别混）
      check(/if \(addQcmdItem\(mid, gt\.id\) !== true\)/.test(html) && /指令条目已达上限/.test(html),
        'MCP quickAdd 满员时如实报失败（不是假装加上了）');
      check(/var tooLongAdd = qcmdValueTooLong\(payload\.value\);[\s\S]{0,260}?if \(addQcmdItem/.test(html),
        '内容长度先于 addQcmdItem 校验（否则被拒的调用会留下一条空指令）');
      check(/var tooLongUpd = qcmdValueTooLong\(payload\.value\)/.test(html),
        'MCP quickUpdate 同样拦超长内容');
      check(/if \(vNew\.length > QCMD_FILE_MAX_VALUE\) vNew = vNew\.slice\(0, QCMD_FILE_MAX_VALUE\);/.test(html),
        'qcmdApplyItemPatch 里还有一道兜底夹取（以后新加的调用方忘了判也不会把超长值写进内存）');
    }

    // ---- 超时值的跨端一致性（2026-09 补）----
    // 桥等的时间必须**容得下前端自己的最坏路径**：`ble connect` 会依次走到
    // 首连（BLE_CONNECT_TIMEOUT_MS）+ 配对（BLE_PAIR_TIMEOUT_MS，等用户点弹窗）+ 重连。
    // 这条断言存在的原因：桥的 5 秒对着前端的 15s/75s，AI **必然**拿到假失败（-32004），
    // 而两端各自的单测都是绿的 —— 与"回执丢字段"同一类中间地带。
    {
      const bridgeSrc = fs.readFileSync(path.join(root, 'src-tauri', 'src', 'mcp', 'bridge.rs'), 'utf8');
      const rustU64 = (src, name) => {
        const m = new RegExp(name + '\\s*:\\s*u64\\s*=\\s*([0-9_]+)').exec(src);
        return m ? Number(m[1].replace(/_/g, '')) : -1;
      };
      const pick = (re) => { const m = re.exec(html); return m ? Number(m[1]) : -1; };
      const uiMs = rustU64(bridgeSrc, 'UI_TIMEOUT_MS');
      const connectMs = rustU64(bridgeSrc, 'UI_TIMEOUT_CONNECT_MS');
      const deviceMs = rustU64(bridgeSrc, 'UI_TIMEOUT_DEVICE_MS');
      const feConnect = pick(/var BLE_CONNECT_TIMEOUT_MS = (\d+);/);
      const fePair = pick(/var BLE_PAIR_TIMEOUT_MS = (\d+);/);
      check(uiMs === 5000 && feConnect > 0 && fePair > 0 && connectMs >= feConnect + fePair + feConnect,
        '桥的 connect 超时容得下前端的「首连 + 配对 + 重连」最坏路径',
        JSON.stringify({ uiMs, connectMs, feConnect, fePair }));
      check(deviceMs > uiMs && deviceMs <= connectMs,
        '设备动作的超时夹在「界面动作」与「连接」之间（分档，而不是一律放宽）',
        JSON.stringify({ deviceMs, uiMs, connectMs }));
      check(/fn timeout_for\(/.test(bridgeSrc) && /timeout_for\(op, &payload\)/.test(bridgeSrc),
        '桥真的按 op 分档取超时（只定义不调用等于没改）');
    }

    // ---- 导入：走真实 qcmdImportFile ----
    const baseHandler = cmd => {
      if (cmd === 'quick_cmds_pick_file') return { path: 'C:\\cmds\\wb2.md', text: mdText, encoding: 'gbk', hash: 'h1' };
      if (cmd === 'quick_cmds_write_file') return { path: 'C:\\cmds\\wb2.md', hash: 'h2', encoding: 'gbk' };
      if (cmd === 'quick_cmds_read_file') {
        return { path: 'C:\\cmds\\wb2.md', text: mdText + '\r\n# 外部新增注释\r\n| 查 IP | AT+CIFSR |', encoding: 'gbk', hash: 'h3' };
      }
      if (cmd === 'quick_cmds_export_file') return { path: 'C:\\cmds\\out.md', hash: 'h4', encoding: 'utf-8' };
      return null;
    };
    invokeHandler = baseHandler;
    sbSide.qcmdImportFile('main');
    const m = sbSide.monitors['main'];
    check(m.quickCmdsFile === 'C:\\cmds\\wb2.md' && m.quickCmdsFileEnc === 'gbk' && m.quickCmdsFileStyle === 'md',
      '导入后记住 路径/编码/载体（编码沿用读入时的，写回不会把 GBK 变乱码）',
      [m.quickCmdsFile, m.quickCmdsFileEnc, m.quickCmdsFileStyle].join('|'));
    check(m.quickCmds.length === 3 && m.quickCmds[0].label === '查版本', '导入后列表来自文件');
    check(sideById['main-qcmdSrc'].children.length === 3 && sideById['main-qcmdSrc'].style.display === 'flex',
      '来源行显示 文件名 + 重载 + 断开', String(sideById['main-qcmdSrc'].children.length));
    // 来源行是 DOM API 造的，不在 sideById 里 —— 从 created 里按 id 找
    const createdIds = created.map(el => el.id).filter(Boolean);
    check(createdIds.indexOf('main-btnQcmdReload') >= 0 && createdIds.indexOf('main-btnQcmdUnmount') >= 0,
      '重载/断开按钮带 id（MCP 控件注册表按 id 枚举，少了 AI 就点不到）', createdIds.join(','));

    // ---- 核心需求：点「＋ 添加」，新条目必须写进目标文件 ----
    invokeCalls.length = 0;
    // ⚠️ 清掉前面用例留下的写回去抖定时器（本节的交互会触发 addQcmdItem → scheduleQcmdFileSave
    // 的 600ms 去抖，没人跑它就一直躺在队列里）。不清的话下面"只登记一次写回"会把别人的也算进来 ——
    // 数出 2 个而断言本意是"这一次添加登记了几次"（与实现无关的测试自身污染）。
    Object.keys(timers).forEach(id => delete timers[id]);
    sbSide.addQcmdItem('main', g0id());
    check(pendingTimers() === 1, '添加后登记了一次"写回文件"（带 600ms 去抖）', String(pendingTimers()));
    runTimers();
    const w = lastInvoke('quick_cmds_write_file');
    check(!!w && w.args.path === 'C:\\cmds\\wb2.md', '写回的目标就是挂载的那个文件', w && w.args.path);
    // 名称已退出界面 → 刚加的空条目没有名称也没有内容：不许往用户文件里写一行空行
    check(!!w && !/\|\s*\|\s*\|/.test(w.args.text) && w.args.text.indexOf('|  |') < 0,
      '刚添加的空条目不会往用户文件里塞空行（写进去也活不过一次重载）', w && w.args.text);
    check(!!w && w.args.expectHash === 'h1', '写回带上读入时的哈希（供后端做冲突检测）', w && w.args.expectHash);
    check(!!w && w.args.text.indexOf('# Ai-WB2 出厂检查') >= 0,
      '写回保留原文件的注释（不是拿列表重新生成一份）');
    check(m.quickCmdsFileHash === 'h2', '写回成功后更新哈希（下一次写回用新哈希）', m.quickCmdsFileHash);

    // 填上内容之后，这一行才真的落进文件（"文件即存储"对**有内容**的条目依然成立）
    {
      const list = sideById['main-qcmdList'];
      // 列表 → 组盒子 → 组内指令容器（抬头/列标题之后的那个）→ 最后一条 → 内容输入框
      const box = list.children[list.children.length - 1];
      const items = box.children[2];
      const newVal = items.children[items.children.length - 1].children[1];
      newVal.value = 'AT+NEW';
      fire(newVal, 'input');
      runTimers();
      const w2 = lastInvoke('quick_cmds_write_file');
      check(!!w2 && w2.args.text.indexOf('AT+NEW') >= 0,
        '新条目填上内容后立刻写进文件（不是只改内存/配置）', w2 && w2.args.text);
    }

    // ---- 冲突：后端拒绝时只提示，不动列表 ----
    invokeHandler = cmd => (cmd === 'quick_cmds_write_file'
      ? { __err: '冲突：文件已被其它程序修改（请先「重载」再改，或「另存」到新文件）' }
      : baseHandler(cmd));
    toasts.length = 0;
    const beforeCount = m.quickCmds.length;
    sbSide.addQcmdItem('main', g0id());
    runTimers();
    check(toasts.length === 1 && toasts[0].msg.indexOf('冲突') >= 0,
      '写回冲突要提示用户（而不是静默失败）', toasts.length ? toasts[0].msg : '(无提示)');
    check(m.quickCmds.length === beforeCount + 1, '冲突不影响界面里的列表（用户改的东西还在）');
    invokeHandler = baseHandler;

    // ---- 重载：按文件为准，外部新增的行与注释都要进来 ----
    sbSide.qcmdReloadFile('main', true);
    check(m.quickCmds.length === 4 && m.quickCmds[3].value === 'AT+CIFSR', '重载后列表来自文件（含外部新增行）');
    check(sbSide.qcmdCurrentText('main').indexOf('# 外部新增注释') >= 0, '重载后新注释也会被保留');

    // ---- 导出：另存副本（不改当前目标），按挂载载体给扩展名 ----
    invokeCalls.length = 0;
    sbSide.qcmdExportFile('main');
    const ex = lastInvoke('quick_cmds_export_file');
    check(!!ex && /\.md$/.test(ex.args.defaultName) && ex.args.encoding === 'gbk' &&
          ex.args.text.indexOf('AT+CIFSR') >= 0,
      '导出：Markdown 扩展名 + 沿用挂载编码 + 内容是当前列表', ex && ex.args.defaultName);

    // ---- 断开：不再写文件（核心安全阀） ----
    sbSide.qcmdUnmountFile('main');
    check(m.quickCmdsFile === '' && sideById['main-qcmdSrc'].style.display === 'none',
      '断开后清掉路径并隐藏来源行');
    invokeCalls.length = 0;
    sbSide.addQcmdItem('main', g0id());
    check(pendingTimers() === 0 && lastInvoke('quick_cmds_write_file') === null,
      '断开后新增只写配置，不再碰文件');

    // ---- 没成功读过就不许写回（否则会拿内存列表把用户文件重写一遍、丢注释） ----
    m.quickCmdsFile = 'C:\\cmds\\wb2.md';
    m.quickCmdsFileEnc = 'gbk';
    m.quickCmdsFileStyle = 'md';
    m.quickCmdsFileHash = '';
    m.quickCmdsFileVerified = false;      // 模拟"启动时读不到文件、退回配置缓存"
    invokeCalls.length = 0;
    toasts.length = 0;
    sbSide.addQcmdItem('main', g0id());
    runTimers();
    check(lastInvoke('quick_cmds_write_file') === null && toasts.length === 1 &&
          toasts[0].msg.indexOf('还没成功读过') >= 0,
      '文件没成功读过时拒绝写回（没有内容基线，写了就丢注释）',
      toasts.length ? toasts[0].msg : '(无提示)');
    invokeHandler = cmd => (cmd === 'quick_cmds_read_file' ? { __err: '读取失败: 文件不存在' } : baseHandler(cmd));
    const keepCount = m.quickCmds.length;
    toasts.length = 0;
    sbSide.qcmdReloadFile('main', true);
    check(m.quickCmds.length === keepCount && m.quickCmdsFileVerified === false &&
          toasts.length === 1 && toasts[0].msg.indexOf('重载失败') >= 0,
      '重载失败保留现有列表并提示（绝不清空）', toasts.length ? toasts[0].msg : '(无提示)');
    invokeHandler = baseHandler;
    check(/if expect_hash\.is_empty\(\)\s*\{[\s\S]{0,160}拒绝写入/.test(
      fs.readFileSync(path.join(root, 'src-tauri', 'src', 'main.rs'), 'utf8')),
      '后端也拦一道：没有内容基线就拒绝写入（前端漏判也不至于毁用户文件）');

    // ---- 同一个文件不能被两个监视器挂载（否则互相写回打架） ----
    sbSide.monitors['extra-1'] = { quickCmds: [], quickCmdsFile: 'D:\\share\\x.md' };
    check(sbSide.qcmdFileMountedBy('D:\\share\\x.md', 'main') === 'extra-1' &&
          sbSide.qcmdFileMountedBy('D:\\share\\x.md', 'extra-1') === null,
      '挂载冲突检查能定位"另一个监视器"（排除自己）');
    delete sbSide.monitors['extra-1'];

    // ---- 配置链路：三个字段要进采集，且复制配置时必须剔除（否则两个监视器共用一份文件） ----
    const mcfg = sbSide.collectConfigForMonitor('main');
    check(mcfg && 'quickCmdsFile' in mcfg && 'quickCmdsFileEnc' in mcfg && 'quickCmdsFileStyle' in mcfg,
      'collectConfigForMonitor 带上外部文件三字段', Object.keys(mcfg || {}).filter(k => k.indexOf('quickCmdsFile') === 0).join(','));
    check(/delete cfg\.quickCmdsFile;\s*\r?\n\s*delete cfg\.quickCmdsFileEnc;\s*\r?\n\s*delete cfg\.quickCmdsFileStyle;/.test(html),
      'copyMonitorConfig 会剔除外部文件字段（两个监视器不能共用一个文件）');
    check(/if \(mc\.quickCmdsFile && monitors\[mid\]\)/.test(html) &&
          /qcmdReloadFile\(mid, true\)/.test(html),
      'applyMonitorConfig 恢复挂载并按文件重读（读不到就保留配置里的缓存）');
    check(/function qcmdFlushPendingFileSaves\(\)/.test(html) && /qcmdFlushPendingFileSaves\(\);\s*\/\/ 去抖中的/.test(html),
      '关闭窗口前会把去抖中的写回刷掉');

    // ---- 按钮位置：＋新建循环组 / 导入 / 导出 依次排在标题行右侧（「＋添加」在每组抬头里） ----
    const iAdd = sideHtml.indexOf('＋ 新建循环组'), iImp = sideHtml.indexOf('>导入<'), iExp = sideHtml.indexOf('>导出<');
    check(iAdd >= 0 && iImp > iAdd && iExp > iImp,
      '「＋新建循环组 → 导入 → 导出」按顺序排在标题行右侧（「＋添加」在每组表头行最右）', [iAdd, iImp, iExp].join(','));
    check(sideHtml.includes("qcmdImportFile('main')") && sideHtml.includes("qcmdExportFile('main')"),
      '两个按钮各自接到 qcmdImportFile / qcmdExportFile');

    // ---- 文件头里"看起来该生效"的字段要明说暂不生效（静默 no-op 比报错更坑） ----
    toasts.length = 0;
    invokeHandler = cmd => (cmd === 'quick_cmds_pick_file'
      ? { path: 'C:\\cmds\\fm.md', text: fmText, encoding: 'utf-8', hash: 'hf' } : baseHandler(cmd));
    sbSide.qcmdImportFile('main');
    check(toasts.some(t => t.msg.indexOf('baud') >= 0 && t.msg.indexOf('暂不生效') >= 0),
      '文件头里的 baud 明确提示"暂不生效"', toasts.map(t => t.msg).join(' / '));
    toasts.length = 0;
    invokeHandler = cmd => (cmd === 'quick_cmds_pick_file'
      ? { path: 'C:\\cmds\\fm2.md', text: '---\r\ntitle: x\r\nnote: y\r\n---\r\nAT+GMR', encoding: 'utf-8', hash: 'hg' }
      : baseHandler(cmd));
    sbSide.qcmdImportFile('main');
    check(!toasts.some(t => t.msg.indexOf('暂不生效') >= 0),
      '纯描述性文件头（title/note）不瞎提示', toasts.map(t => t.msg).join(' / ') || '(无提示)');
    check(/QCMD_FRONT_UNSUPPORTED/.test(html), '不可解释的 key 清单是常量（改口径只改一处）');
    invokeHandler = baseHandler;

    // ---- 端到端：**真的导出一份文件到磁盘，再把这份文件导入回来** ----
    // （用户要求"通过导出文件验证是否成功"：不能只在内存里 build/parse 自证，得让导出物落盘、回读）
    {
      const exportPath = path.join(os.tmpdir(), 'seahi-qcmd-export-verify.md');
      try { fs.unlinkSync(exportPath); } catch (e) { /* 首次运行没有这个文件 */ }
      m.quickCmds = [
        { label: '', value: 'AT+GMR', seq: 2, timeout: 500, hex: true },
        { label: '', value: '01 02 03 04', seq: 1, timeout: 250, hex: true },
        { label: '', value: 'AT+RST', seq: 0, timeout: 1000, hex: false },
      ];
      m.quickCmdsFileStyle = 'md';
      m.quickCmdsFileEnc = 'utf-8';
      invokeCalls.length = 0;
      toasts.length = 0;
      invokeHandler = (cmd, args) => {
        if (cmd === 'quick_cmds_export_file') {
          fs.writeFileSync(exportPath, args.text, 'utf8');        // ← 真的落盘
          return { path: exportPath };
        }
        return baseHandler(cmd);
      };
      sbSide.qcmdExportFile('main');
      check(fs.existsSync(exportPath), '① 导出真的写了文件', exportPath);
      const onDisk = fs.readFileSync(exportPath, 'utf8');         // ← 从磁盘读回来
      const diskLines = onDisk.split('\r\n');
      // 导出物开头是**注释形式**的说明与案例（用户要求），所以抬头/表头要跳过去再找
      check(onDisk.indexOf('# 【表格案例】') >= 0 && onDisk.indexOf('# 【DSL 案例】') >= 0,
        '① 落盘的导出物自带注释形式的案例（表格 / DSL）—— 打开就是一份语法说明');
      const headAt2 = diskLines.findIndex((l) => /^## 循环 1$/.test(l));
      check(headAt2 >= 0
        && /^\| 顺序号 \| 指令 \| 超时\(ms\) \| HEX \| 期望 \| 重试 \| 成功跳转 \| 失败跳转 \|$/.test(diskLines[headAt2 + 1]),
        '① 注释段之后：`## 组名` 抬头 + 这张表的表头（一组一张表；超时/期望/重试/跳转都写出来）',
        diskLines.slice(0, 2).join(' / '));
      check(/^\|\s*---/.test(diskLines[headAt2 + 2]) && diskLines.length === headAt2 + 6,
        '① 抬头 + 表头 + Markdown 分隔行 + 3 条数据行（前面那段注释不算行）',
        diskLines.length + ' 行 / 第 ' + (headAt2 + 2) + ' 行是 ' + diskLines[headAt2 + 2]);
      check(/\| 2 \| AT\+GMR \| 500 \| true \|/.test(onDisk)
        && /\| 1 \| 01 02 03 04 \| 250 \| true \|/.test(onDisk)
        && /\| 0 \| AT\+RST \| 1000 \| false \|/.test(onDisk),
        '① 每行的三列都是真值（HEX 写成布尔字面 true/false）', onDisk);
      // 手动看一眼导出物长什么样：QCMD_SHOW_EXPORT=1 node .walkthrough/gen_ble_preview.js
      if (process.env.QCMD_SHOW_EXPORT === '1') console.log('--- 导出文件实际内容 ---\n' + onDisk + '\n--- 结束 ---');

      // ② 把磁盘上这份文件当作用户选中的文件导入（走真实的 qcmdImportFile → qcmdParseText）
      invokeHandler = (cmd) => (cmd === 'quick_cmds_pick_file'
        ? { path: exportPath, text: fs.readFileSync(exportPath, 'utf8'), encoding: 'utf-8', hash: 'hx' }
        : baseHandler(cmd));
      sbSide.qcmdImportFile('main');
      // 导入成功必须只报"已加载 N 条"：**成功路径里抛异常会被 catch 变成"导入失败: TypeError..."**
      // —— 2026-09 真踩过（组模型上线后 `monitors[mid].quickCmds` 变成 null，
      // 成功提示里那句 `.length` 直接抛，于是"导入明明成功却报失败"）
      {
        const importToasts = toasts.map(t => String(t.msg));
        // 成功**一条提示都不弹**（用户要求：面板已经显示了列表，再报"已加载"只是噪音）；
        // 但也**绝不能出现「导入失败」** —— 成功路径里抛异常会被 catch 吞成失败，那种问题必须看得见
        check(!importToasts.some(t => /导入失败/.test(t)),
          '② 导入成功后不能出现「导入失败」（成功路径里抛异常会被 catch 吞成失败）',
          importToasts.join(' | '));
        check(!/showToast\('已加载 |showToast\('已重载 /.test(html),
          '成功不再弹提示（导入/重载）；失败提示保留');
        check(!/monitors\[[^\]]+\]\.quickCmds\.length/.test(html),
          '面板里不再从监视器对象上读 `quickCmds.length`（迁移后它是 null，读了就抛 —— 那个 bug 就是这么来的）');
      }
      const back = sbSide.monitors['main'].quickCmds;
      check(back.length === 3, '② 导入回来的条数对得上', String(back.length));
      check(back[0].value === 'AT+GMR' && back[0].seq === 2 && back[0].timeout === 500 && back[0].hex === true,
        '② 第 1 条：指令 + 顺序号 2 + 超时 500 + HEX 开 —— 一项不丢', JSON.stringify(back[0]));
      check(back[1].value === '01 02 03 04' && back[1].seq === 1 && back[1].timeout === 250 && back[1].hex === true,
        '② 第 2 条：含空格的 HEX 串原样，参数也原样', JSON.stringify(back[1]));
      check(back[2].value === 'AT+RST' && back[2].seq === 0 && back[2].timeout === 1000 && back[2].hex === false,
        '② 第 3 条：顺序号 0（不参与循环）+ 超时 1000 + HEX 关', JSON.stringify(back[2]));
      check(sbSide.monitors['main']._qcmdCols && sbSide.monitors['main']._qcmdCols.seq === 0
        && sbSide.monitors['main']._qcmdCols.value === 1,
        '② 导入后列映射还在（顺序号第 0 列、指令第 1 列 —— 导出列序与面板一致）',
        JSON.stringify(sbSide.monitors['main']._qcmdCols));
      // ③ 不改任何东西，直接写回（走真实 qcmdCurrentText）→ 与磁盘上的那份**逐字节一致**
      check(sbSide.qcmdCurrentText('main') === onDisk,
        '③ 挂载后原样写回 = 导出文件逐字节一致（往返保真，不擅自改用户的表）');
      // ④ 改一个参数再写回：只有那一格变
      sbSide.monitors['main'].quickCmds[1].timeout = 800;
      sbSide.monitors['main'].quickCmds[0].hex = false;
      const afterEdit = sbSide.qcmdCurrentText('main');
      check(/\| 2 \| AT\+GMR \| 500 \| false \|/.test(afterEdit) && /\| 1 \| 01 02 03 04 \| 800 \| true \|/.test(afterEdit),
        '④ 改超时/HEX 后写回只有那两格变，其余一字不动', afterEdit);
      try { fs.unlinkSync(exportPath); } catch (e) { /* 清理 */ }
      invokeHandler = baseHandler;
    }
  }
  }   // 外部文件这一段与上面的分栏断言共用同一个沙箱（sbSide 是块内 const）

  // ---------- BLE 页左栏（设备列表）宽度：改窄 + 可拖 ----------
  {
    const sbBle = { console };
    vm.createContext(sbBle);
    vm.runInContext([
      /var BLE_LEFT_DEFAULT = \d+, BLE_LEFT_MIN = \d+;/.exec(html)[0],
      extractFunction('clampBleLeftWidth'),
      extractFunction('applyBleLeftWidth'),
    ].join('\n'), sbBle);
    check(sbBle.BLE_LEFT_DEFAULT === 288 && sbBle.BLE_LEFT_MIN === 240,
      '左栏默认 288px / 下限 240px（原来固定 400px，占默认窗口 38%，详情被挤太窄）',
      sbBle.BLE_LEFT_DEFAULT + '/' + sbBle.BLE_LEFT_MIN);
    check(sbBle.clampBleLeftWidth(288, 100, 200, 1047) === 388, '向右拖 = 变宽', String(sbBle.clampBleLeftWidth(288, 100, 200, 1047)));
    check(sbBle.clampBleLeftWidth(288, 100, -900, 1047) === 240, '拖到最左收到下限 240px', String(sbBle.clampBleLeftWidth(288, 100, -900, 1047)));
    check(sbBle.clampBleLeftWidth(288, 100, 5000, 1200) === 456, '上限 = 视口 38%（1200×0.38=456）', String(sbBle.clampBleLeftWidth(288, 100, 5000, 1200)));
    check(sbBle.clampBleLeftWidth(288, 0, 9999, 400) === 240, '窄视口下上限不会低于下限（Math.min/max 不打架）', String(sbBle.clampBleLeftWidth(288, 0, 9999, 400)));

    // CSS：默认宽度改了、手柄样式在、旧值不留
    check(/\.ble-left \{[^}]*flex:0 0 288px;[^}]*min-width:240px;[^}]*max-width:38%/.test(html),
      '蓝牙页左栏宽度已收窄（288px 起、可拖到视口 38%）');
    check(!/flex:0 0 400px/.test(html), '旧的 400px 固定宽度已不存在');
    check(/\.ble-left-resize \{[^}]*cursor:col-resize/.test(html) &&
          /\.ble-left-resize:hover, \.ble-left-resize\.dragging \{ background:var\(--split-line\)/.test(html),
      '左栏拖拽手柄的样式与既有两个手柄一致（col-resize + --split-line）');
    // 手柄必须是**行容器里的兄弟节点**：左栏是纵向 flex，塞进去会变成一条横线
    check(/class="ble-left-resize" id="ble-leftResize"[\s\S]{0,60}class="ble-right"/.test(html),
      '手柄紧贴在左栏右边（是行容器的兄弟，不是列内子元素）');
    check(/col = handle\.previousElementSibling;/.test(html) &&
          /document\.removeEventListener\('mousemove', onMouseMove\)/.test(html) &&
          /document\.removeEventListener\('mouseup', onMouseUp\)/.test(html),
      '拖动时取左栏、松手卸掉 document 监听（不泄漏）');
    check(/applyBleLeftWidth\(\);\s*\r?\n\s*initBleLeftResize\(\);/.test(html),
      'openBle 里先套宽度再绑手柄');
    check(/leftWidth: s\.leftWidth \|\| BLE_LEFT_DEFAULT/.test(html) &&
          /_bleLeftWidth = \(typeof b\.leftWidth === 'number'/.test(html),
      '宽度进配置链路（采集 + 恢复），重启沿用');

    // MAC 直连输入框的占位符（用户要求改成这九个字）
    check(html.indexOf('placeholder="输入目标设备 MAC 直接连接"') >= 0,
      'MAC 直连输入框占位符已改为「输入目标设备 MAC 直接连接」');
    check(html.indexOf('按 MAC 直连（如 A4:C1:38:11:14:2B）') < 0, '旧的占位符文案已不存在');
  }

  // ---------- 主窗口几何记忆（PR #20）----------
  // 来龙去脉：窗口几何原来由前端存进 config.json（windowWidth/windowHeight），恢复走
  // invoke('set_window_size')，位置与最大化状态全丢。现在改成 Rust 端 window.json 统一管，
  // 并且主窗口在 tauri.conf.json 里 visible:false —— 恢复完几何再由前端 reveal。
  // 这条链路任何一环掉了都是"应用启动了但窗口不出现"，所以从后端一路断言到前端。
  {
    console.log('\n【主窗口几何记忆（PR #20）】');

    // --- 后端：window.json 的读写、事件接线、恢复保护 ---
    const winState = extractRustFn('fn window_state_file()');
    check(/d\.join\("window\.json"\)/.test(winState),
      '窗口状态落在 %APPDATA%\\seahi-serial\\window.json（不放 config.json，避免与用户配置互相覆盖）', winState);
    const loadFn = extractRustFn('fn load_window_state()');
    check(/read_to_string\(f\)[\s\S]{0,60}from_str/.test(loadFn),
      '读 window.json；解析失败当作"没有记录"（不 panic —— 这是启动路径）', loadFn);
    check(/struct SavedWindowState[\s\S]{0,220}maximized: bool/.test(mainRs),
      '保存了最大化状态（只存尺寸会让最大化用户下次起来变成小窗）');
    check(/if maximized \{\s*\r?\n\s*state\.maximized = true;/.test(mainRs) &&
          /state\.maximized = false;[\s\S]{0,80}if !minimized \{/.test(mainRs),
      '最大化时只翻标志、保留最近一次普通几何；最小化时不改写（系统会给 -32000 哨兵坐标）');
    check(/window\.outer_position\(\)/.test(mainRs) && /window\.inner_size\(\)/.test(mainRs),
      '位置存外框坐标、尺寸存内尺寸（存错一个就会每次开关窗口都往右下漂移）');
    check(/if !force && !window\.is_visible\(\)\.unwrap_or\(false\) \{\s*\r?\n\s*return;/.test(mainRs),
      '非强制自动保存只在窗口可见时执行（隐藏期恢复几何的瞬时态不能写盘）');
    check(/prev\.elapsed\(\) < std::time::Duration::from_millis\(400\)/.test(mainRs),
      '拖动/缩放去抖 400ms（不能每帧写盘）');
    /* CloseRequested 里现在先有一道 "只认 main" 的闸（见节点红编辑器窗口那条断言），
       所以 window_auto_save(window, true) 与事件名的距离放宽到 400 字符。 */
    /* 两个 arm 已拆开（Resized 里多了一句"主窗口正在被拖拽"的记录，见 Node-RED 闪烁那条），
       所以这里分别对 Moved / Resized 断言 window_auto_save(window, false)。 */
    check(/tauri::WindowEvent::Resized\(_\) => \{[\s\S]{0,700}window_auto_save\(window, false\)/.test(mainRs) &&
          /tauri::WindowEvent::Moved\(_\) => \{[\s\S]{0,200}window_auto_save\(window, false\)/.test(mainRs) &&
          /tauri::WindowEvent::CloseRequested \{ \.\. \}[\s\S]{0,900}window_auto_save\(window, true\)/.test(mainRs),
      'Moved/Resized 去抖保存，CloseRequested 强制保存最终几何（退出前最后一下也要留住）');
    check(/ow >= 60 && oh >= 40/.test(mainRs) && /fn rect_on_screen/.test(mainRs),
      '恢复位置前先判"至少露出 60×40 可操作区"，否则拔掉外接屏后窗口落在不可见的虚拟屏上');
    check(/if restore_pos && rect_on_screen\(window\.app_handle\(\), state\.x, state\.y, width, height\)/.test(mainRs),
      '位置只有"有 window.json 记录且落在屏内"才恢复');
    check(/fn apply_window_state\(window: &tauri::WebviewWindow\)/.test(mainRs) &&
          /apply_window_state\(&win\);/.test(mainRs),
      'setup 里（设完最小尺寸之后）恢复一次几何');
    check(/fn reveal_main_window\(/.test(mainRs) && /\n\s+reveal_main_window,\r?\n/.test(mainRs),
      'reveal_main_window 命令实现且已注册进 invoke_handler（漏注册 = 窗口永远不显示）');
    check(/fn set_window_size\(/.test(mainRs) && /\n\s+set_window_size,\r?\n/.test(mainRs),
      'set_window_size 命令本身留着（BLE 页仍在用它做最小尺寸兜底）');
    check(/std::thread::sleep\(std::time::Duration::from_millis\(4000\)\)[\s\S]{0,320}w\.is_visible\(\)/.test(mainRs),
      '后端 4 秒兜底：前端没能调 reveal 时也要把窗口显示出来');

    // 迁移兜底：老用户只在 config.json 里有尺寸，读不到 window.json 时别把尺寸重置掉
    check(/fn legacy_window_state_from_config_json/.test(mainRs) &&
          /legacy_window_state_from_config\(\)/.test(mainRs),
      '旧版本 config.json 的 windowWidth/windowHeight 作为迁移兜底（升级后第一次启动不改尺寸）');
    check(/let \(state, restore_pos\) = match load_window_state\(\) \{\s*\r?\n\s*Some\(s\) => \(s, true\),/.test(mainRs),
      'window.json 命中才恢复位置；旧字段没有位置，用 (0,0) 会把窗口顶到左上角');

    // --- 前端：reveal 时机 + 旧恢复路径确实删掉了 ---
    const revealFn = extractFunction('revealMainWindow');
    check(/invoke\('reveal_main_window'\)/.test(revealFn),
      'revealMainWindow() 走 reveal_main_window 命令（不是 window.show —— 权限只开了 core:*）', revealFn);
    const revealCalls = (html.match(/revealMainWindow\(\);/g) || []).length;
    check(revealCalls >= 3,
      '启动成功、初始化异常、以及兜底页三条路径都调 revealMainWindow（少一条 = 那种情况下窗口不出现，'
      + '用户看到"启动了但没窗口"）', '调用点 ' + revealCalls + ' 处');
    check(/function showFatalError\(title, detail\) \{[\s\S]{0,420}revealMainWindow\(\)/.test(html),
      'showFatalError 内部自己兜一道（8 秒看门狗那条路不经过 DOMContentLoaded 的 catch）');
    check(/loadAndApplyConfig\(\);[\s\S]{0,400}?revealMainWindow\(\);/.test(html),
      '配置恢复（含 Rust 端几何恢复）之后才 reveal，避免"先显示再跳变"');
    check(!/cfg\.windowWidth && cfg\.windowHeight/.test(html),
      '前端旧的 set_window_size 恢复已删除（两处都设尺寸就会二次跳变）');
    check(/if \(_cachedWindowSize\) \{\s*\r?\n\s*cfg\.windowWidth = _cachedWindowSize\[0\];/.test(html) &&
          /out = \{ width: snap\.windowWidth, height: snap\.windowHeight \};/.test(html),
      'windowWidth/windowHeight 仍在采集（别删：MCP 的 ui_get_state(window) 读它，迁移兜底也读它）');
  }

  // 上面那个侧栏沙箱活在块作用域里，文件末尾的异步断言隔着作用域够不着它 → 用这个引用带出来
  // （必须是 var 且**不在这里赋初值**：块内赋值发生在前面，末尾再赋 null 会把它盖掉）
  var sbSideRef;

  // ---------- 工作流规则（MCP 的 serial_workflow / serial_workflow_run 走这条真函数路） ----------
  {
    const sbWf = sbSideRef;
    const mWf = sbWf.monitors.main;
    // 持久化不是本节验证的对象（真落盘那条路在 Rust 的 save_workflows）→ 打桩；
    // 切页也是纯界面动作，和"规则改没改对"无关。
    sbWf.saveWorkflowConfig = function () {};
    sbWf.mcpSerialRevealForPane = function () {};

    mWf.workflows = [];
    let r = sbWf.mcpSerialOp({ action: 'wfList', pane: 'main' });
    check(r.ok && r.value.count === 0 && Array.isArray(r.value.rules),
      'wfList：空列表也回 rules=[]', JSON.stringify(r.value));
    check(r.value.limits && r.value.limits.maxRules > 0 && r.value.limits.maxConditions > 0,
      'wfList 把上限一起给出来（AI 不用去猜、也不用撞墙）', JSON.stringify(r.value.limits));

    // 加一条：`running:true` 必须被**强制成 false** —— 启动规则要走 serial_workflow_run（带确认门）
    r = sbWf.mcpSerialOp({ action: 'wfAdd', pane: 'main', name: '自动回 OK', running: true,
      conditions: [{ type: 'string_contains', value: 'PING' }],
      actions: [{ type: 'send_data', data: 'PONG', delayBefore: 300 }] });
    check(r.ok && r.value.running === false,
      'wfAdd 强制 running=false（让规则跑起来必须走带确认门的那条工具）', JSON.stringify(r.value));
    const wfId = r.value.rule;
    const wfRule = mWf.workflows[0];
    check(wfRule.id === wfId && wfRule.name === '自动回 OK' && wfRule.enabled === true
      && wfRule.conditions.length === 1 && wfRule.conditions[0].value === 'PING'
      && wfRule.actions[0].data === 'PONG' && sbWf.wfDelayOf(wfRule.actions[0]) === 300,
      'wfAdd 落到模型（含动作延时 300）', JSON.stringify(wfRule));

    r = sbWf.mcpSerialOp({ action: 'wfList', pane: 'main' });
    check(r.ok && r.value.count === 1 && r.value.rules[0].id === wfId
      && r.value.rules[0].actions[0].delayBefore === 300,
      'wfList 带出规则与动作（延时要看得到 —— 它以前在前端与后端之间是断的）',
      JSON.stringify(r.value.rules[0]));
    check(r.value.rules[0].domIds.name === 'main-wf-' + wfId + '-name'
      && r.value.rules[0].domIds.run === 'main-wf-' + wfId + '-run',
      'wfList 给出稳定 domIds（注册表按 id 认门）', JSON.stringify(r.value.rules[0].domIds));

    // 校验：这几种都必须 invalidParams（Rust 侧同一套口径 → -32602）
    const wfBad = [
      [{ conditions: [] }, '空 conditions'],
      [{ actions: [] }, '空 actions'],
      [{ conditions: [{ type: 'nope', value: 'x' }] }, '不认的条件 type'],
      [{ actions: [{ type: 'nope' }] }, '不认的动作 type'],
      [{ conditions: new Array(9).fill({ type: 'string_contains', value: 'x' }) }, '条件超条数'],
      [{ actions: new Array(9).fill({ type: 'send_data' }) }, '动作超条数'],
      [{ name: 'x'.repeat(65) }, '规则名超长'],
    ];
    for (const [extra, what] of wfBad) {
      const rr = sbWf.mcpSerialOp(Object.assign({ action: 'wfUpdate', pane: 'main', rule: wfId }, extra));
      check(rr.ok === false && rr.invalidParams === true,
        'wfUpdate：' + what + ' → invalidParams（不静默截断）', JSON.stringify(rr));
    }

    r = sbWf.mcpSerialOp({ action: 'wfUpdate', pane: 'main', rule: wfId, name: '改名了', enabled: false });
    check(r.ok && r.value.applied.join() === 'name,enabled' && wfRule.name === '改名了' && wfRule.enabled === false,
      'wfUpdate：改名 + 关启用', JSON.stringify(r.value));
    r = sbWf.mcpSerialOp({ action: 'wfUpdate', pane: 'main', rule: wfId, running: false });
    check(r.ok === false && r.invalidParams === true,
      '本来就停着的规则再传 running=false = "没给要改的字段"', JSON.stringify(r));

    r = sbWf.mcpSerialOp({ action: 'wfRemove', pane: 'main', rule: wfId });
    check(r.ok && r.value.removed === wfId && mWf.workflows.length === 0, 'wfRemove：删掉了', JSON.stringify(r.value));
    r = sbWf.mcpSerialOp({ action: 'wfRemove', pane: 'main', rule: wfId });
    check(r.ok === false && r.invalidParams === true,
      'wfRemove：id 不存在 → invalidParams（绝不静默成功）', JSON.stringify(r));

    // 启停：危险门在 Rust 那侧（serial_workflow_run），这里只钉"真的把 running 切了"
    sbWf.mcpSerialOp({ action: 'wfAdd', pane: 'main', name: 'r2',
      conditions: [{ type: 'string_contains', value: 'A' }], actions: [{ type: 'send_data', data: 'B' }] });
    const wfId2 = mWf.workflows[0].id;
    r = sbWf.mcpSerialOp({ action: 'wfToggle', pane: 'main', rule: wfId2, on: true });
    check(r.ok && r.value.running === true && mWf.workflows[0].running === true,
      'wfToggle on：规则跑起来了', JSON.stringify(r.value));
    r = sbWf.mcpSerialOp({ action: 'wfToggle', pane: 'main', rule: wfId2, on: false });
    check(r.ok && r.value.running === false && mWf.workflows[0].running === false,
      'wfToggle off：停下来了', JSON.stringify(r.value));

    // 控件 id：卡片里那几颗关键控件必须由 mcpWfElId 生成（否则注册表只能给"文档序"路径，
    // AI 在 ui_list 里看到的是一串 input_12/button_7 —— 点错一颗"运行"就是自动往设备发数据）
    const rwSrc = extractFunction('renderWorkflowList');
    check(/mcpWfElId\(mid, rule\.id, 'name'\)/.test(rwSrc)
      && /mcpWfElId\(mid, rule\.id, 'enabled'\)/.test(rwSrc)
      && /mcpWfElId\(mid, rule\.id, 'run'\)/.test(rwSrc)
      && /mcpWfElId\(mid, rule\.id, 'c' \+ ci\)/.test(rwSrc)
      && /mcpWfElId\(mid, rule\.id, 'a' \+ ai\)/.test(rwSrc)
      && /mcpWfElId\(mid, rule\.id, 'ad' \+ ai\)/.test(rwSrc),
      '工作流卡片的关键控件都带稳定 id（规则名/启用/运行/条件值/动作内容/动作延时）');
    check(sbWf.mcpWfElId('main', 'wf_1', 'run') === 'main-wf-wf_1-run'
      && /^(main|extra-\d+|wsl|wsl-x\d+|ble-mon)-(.+)$/.test('main-wf-wf_1-run'),
      'id 走 mcpEntryFor 认得的 `{mid}-{name}` 形状（否则注册表解析不出分栏）',
      sbWf.mcpWfElId('main', 'wf_1', 'run'));
    check(!/delayBefore \|\| 0/.test(html) && sbWf.wfDelayOf({ delayBefore: 250 }) === 250
      && sbWf.wfDelayOf({ delay_before: 250 }) === 250 && sbWf.wfDelayOf({}) === 0,
      '动作延时两种字段名都认（驼峰是既有数据，snake_case 是后端结构体的名字）');

    mWf.workflows = [];
    // ---- 动作行类型切换：重渲染必须落到**它指向的那一行** ----
    // 用户 2026-09 报的真 bug：把「执行动作」从「发送数据」改成「切换信号」、再改回「发送数据」，
    // DTR/RTS 那两栏不消失。根因在 `renderWfActRow`：它按"第几个 .wf-row"数行
    // （`querySelectorAll('.wf-row')[targetIdx + 1]`，注释还写着"rows[0] 是标题行"），
    // 可标题的 class 是 `.wf-section-title`（**不在** .wf-row 里），
    // 而末尾那颗「+ 添加动作」按钮**是** .wf-row → 整体错位一行：
    // 改第 0 个动作，被重渲染的是第 1 个；只有 1 个动作时被换掉的是那颗添加按钮。
    // 真正该刷新的那行从头到尾没被刷新过，`extraInputs` 一直是上一次渲染的残留。
    {
      const rwAct = extractFunction('renderWfActRow');
      // ⚠️ 先**剥掉注释**再查：上面那段注释里为了讲清根因，原样引用了旧写法
      // `querySelectorAll('.wf-row')` —— 不剥的话这条正则会被自己写的注释绊倒
      // （函数源码抽取是连注释一起抽的，这种"注释里提到被禁模式"的假阳性很常见）。
      const rwActCode = rwAct.replace(/\/\*[\s\S]*?\*\//g, '').replace(/\/\/[^\n]*/g, '');
      check(/\[data-wf-act-idx="/.test(rwActCode) && !/querySelectorAll\('\.wf-row'\)/.test(rwActCode),
        'renderWfActRow 用显式标记定位目标行（按"第几个 .wf-row"数一定错位一行）');
      check(/setAttribute\('data-wf-act-idx', ai\)/.test(extractFunction('renderWorkflowList')),
        '全量渲染也给每个动作行打上 data-wf-act-idx（否则行内重渲染找不到它）');

      mWf.workflows = [{
        id: 'wf_switch', name: 'switch', enabled: true, running: false,
        conditions: [{ id: 'c1', type: 'string_contains', value: 'OK' }],
        actions: [
          { type: 'send_data', data: 'AT', encoding: 'text', delayBefore: 0 },
          { type: 'send_data', data: 'AT2', encoding: 'text', delayBefore: 0 },
        ],
      }];
      // 按**真实结构**造两行动作（都带 data-wf-act-idx 标记）。
      // 故意不给 actSection 任何 querySelectorAll —— 定位一旦退回"数第几个 .wf-row"，这里立刻炸。
      const actRows = [0, 1].map(function (i) {
        return { i: i, replaced: null, replaceWith: function (n) { this.replaced = n; } };
      });
      const actSection = {
        querySelector: function (sel) {
          const mt = /^\[data-wf-act-idx="(\d+)"\]$/.exec(sel);
          if (!mt) throw new Error('定位目标行应当用 [data-wf-act-idx=N]，实际查的是: ' + sel);
          return actRows[Number(mt[1])] || null;
        },
      };
      const renderAct = function () {
        actRows[0].replaced = actRows[1].replaced = null;
        sbWf.renderWfActRow(actSection, 'main', 'wf_switch', 0);
        return actRows[0].replaced ? String(actRows[0].replaced.innerHTML) : '';
      };

      const h0 = renderAct();
      check(!!actRows[0].replaced && !actRows[1].replaced,
        '改第 0 个动作 → 重渲染的就是第 0 行（不是第 1 行、更不是那颗添加按钮）',
        'row0=' + !!actRows[0].replaced + ' row1=' + !!actRows[1].replaced);
      check(/name="wf-act-data"/.test(h0) && !/setWfActSig|setWfActLvl/.test(h0),
        'send_data 的行里只有内容输入框，没有 DTR/RTS/电平下拉');
      check(h0.indexOf('id="main-wf-wf_switch-a0"') >= 0,
        '行内重渲染也要带稳定 id（与全量渲染一致；少一个 id，MCP 注册表切完类型就丢了这个控件）',
        h0.slice(0, 160));

      // 切到「切换信号」→ 该行换成 DTR/RTS + 电平两个下拉
      mWf.workflows[0].actions[0] = { type: 'toggle_dtr_rts', signal: 'dtr', level: false, delayBefore: 0 };
      const hSig = renderAct();
      check(/setWfActSig/.test(hSig) && /setWfActLvl/.test(hSig) && !/name="wf-act-data"/.test(hSig),
        '切到「切换信号」后该行出现 DTR/RTS + 电平两个下拉，内容输入框消失');

      // ★ 用户报的那一步：再改回「发送数据」→ DTR/RTS 必须消失
      mWf.workflows[0].actions[0] = { type: 'send_data', data: 'AT', encoding: 'text', delayBefore: 0 };
      const hBack = renderAct();
      check(!/setWfActSig|setWfActLvl/.test(hBack) && /name="wf-act-data"/.test(hBack),
        '★ 改回「发送数据」后 DTR/RTS 选择栏必须消失、内容输入框回来（用户报的那条）',
        hBack.slice(0, 200));
    }

    mWf.workflows = [];
    sbWf.renderWorkflowList('main');
  }

  // ==========================================================================================
  // 循环发送的真状态机（异步）：arm → send → 等回话 → 下一步 / 重发 / 终止
  // ⚠️ 这一段必须用**真 Promise**（同步 thenable 驱动不了 await），所以单独收口、跑完再接汇总
  //    —— 不能让 process.exit 赶在断言之前。
  // ==========================================================================================
  async function runQcmdLoopAsyncTests() {
    const sb = sbSideRef;
    const m = sb.monitors.main;
    const sent = [], toasts = [], logs = [], calls = [], diag = [];
    let script = [], stateDefault = 'waiting', armCount = 0;
    // sendQcmdItem 的"四态"返回值由它驱动（'ok' / 'empty' / 'offline' / 'failed'）——
    // 2026-10 的 WSL 掉线事故就是把"没内容"与"发不出去"混成一个 false 造成的
    let sendResult = 'ok';

    // 一个可编程的"假 Rust"：arm 记一笔、state 按脚本逐次返回（脚本空了就用 stateDefault）
    sb.invoke = (cmd, args) => {
      calls.push({ cmd: cmd, args: args });
      if (cmd === 'qcmd_hs_arm') { armCount++; return Promise.resolve({ ok: true }); }
      if (cmd === 'qcmd_hs_state') {
        const v = script.length ? script.shift() : { state: stateDefault };
        return Promise.resolve({ state: v.state, busy: !!v.busy });
      }
      if (cmd === 'qcmd_hs_stop') return Promise.resolve({ ok: true });
      return Promise.resolve(null);
    };
    sb.invokeTimeout = (cmd, args) => sb.invoke(cmd, args);
    sb.sendQcmdItem = (mid, gid, idx) => {
      sent.push({ idx: idx, gid: gid, armBefore: armCount });
      // 默认整段返回同一个结论；需要"按条目区分"时把 sendResult 设成函数
      return Promise.resolve(typeof sendResult === 'function' ? sendResult(idx) : sendResult);
    };
    sb.appendOutput = (mid, cls, text) => logs.push(String(text));
    sb.showToast = msg => toasts.push(String(msg));
    // 真定时器：同步段把它们换成了假的，这一段要真的能等（轮询 interval 也得是真的，才能 clear 掉）
    sb.setTimeout = setTimeout;
    sb.clearTimeout = clearTimeout;
    sb.setInterval = setInterval;
    sb.clearInterval = clearInterval;

    const waitFor = async (fn, ms) => {
      const t0 = Date.now();
      while (Date.now() - t0 < (ms || 800)) {
        if (fn()) return true;
        await new Promise(r => setTimeout(r, 5));
      }
      return false;
    };
    const setItems = items => {
      const mon = sb.monitors.main;
      mon.quickCmds = [];
      // 就地改组数组（保持引用）：直接换 `mon.quickGroups` 会被 qcmdGroups 的"空则用它重建"分支吃掉
      const gs = sb.qcmdGroups('main');
      gs.length = 0;
      gs.push({ id: 'gA', name: '组', items: items });
      mon._qcmdBlocks = null;
      mon.isConnected = true;    // 同步段收尾时把它设成了 false（那是在模拟"还没打开监控"）
      sb.rebuildQcmdList('main');
      mon.qcmdLoop = false; mon._qcmdLoopPos = 0;
      sent.length = 0; toasts.length = 0; logs.length = 0; calls.length = 0; armCount = 0;
    };

    // ① 正常：发一条 → OK → 下一条
    // ⚠️ 这些用例测的是"等回话"这条路，所以**必须带「期望」**（2026-10 起：没写期望的条目
    // 根本不 arm、改由「超时」当间隔 —— 见 ⑥b）。少了它下面几条会全变成"不等回话"，测的东西就变了。
    setItems([{ label: '', value: 'AT+RST', seq: 1, timeout: 2000, expect: 'OK' },
              { label: '', value: 'AT+GMR', seq: 2, timeout: 2000, expect: 'OK' }]);
    script = [{ state: 'ok' }, { state: 'ok' }];
    sb.setQcmdLoop('main', true);
    checkDsl(await waitFor(() => sent.length >= 2, 1500),
      '真状态机：收到 OK 才发下一条（两条都发出去了）', JSON.stringify(sent.map(x => x.idx)));    checkDsl(JSON.stringify(sent.map(x => x.idx).slice(0, 2)) === '[0,1]',
      '按组内顺序号走（1 → 2）', JSON.stringify(sent.map(x => x.idx)));
    checkDsl(sent.every(x => x.armBefore >= 1),
      '每条都在 arm 之后才 send（"回话归属"的前提：反了就会把回话当上一条的迟到数据）',
      JSON.stringify(sent.map(x => x.armBefore)));
    checkDsl(calls.some(c => c.cmd === 'qcmd_hs_arm' && c.args && c.args.timeoutMs === 2000),
      'arm 带上了本条自己的超时', JSON.stringify(calls.filter(c => c.cmd === 'qcmd_hs_arm').map(c => c.args)));
    check(!logs.some(t => /收到 OK/.test(t)) && !logs.some(t => /条已发出/.test(t)),
      '★ 等回话的流水（已发出 / 收到 OK）也不写监视窗口（用户 2026-10："都需要删除"）',
      logs.join(' | ') || '(一个字都没有)');
    sb.stopQcmdLoop('main');

    // ② ERROR → 重发本条，重试成功就继续跑
    setItems([{ label: '', value: 'AT+CWJAP', seq: 1, timeout: 2000, expect: 'OK', retry: 2 }]);
    script = [{ state: 'err' }, { state: 'err' }, { state: 'ok' }];
    sb.setQcmdLoop('main', true);
    checkDsl(await waitFor(() => sent.length >= 3, 1500),
      'ERROR 后重发本条（重试上限 2 → 一共发 3 次）', JSON.stringify(sent.map(x => x.idx)));
    check(sent.every(x => x.idx === 0), '重发的还是同一条', JSON.stringify(sent.map(x => x.idx)));
    check(!logs.some(t => /重发（第/.test(t)),
      '★ 重发次数也不写监视窗口（行为由上面的 sent 断言钉住）', logs.join(' | ') || '(一个字都没有)');
    check(sb.qcmdLoopRunning('main'), '第 3 次收到 OK → 循环继续跑（没有误终止）');
    sb.stopQcmdLoop('main');

    // ③ ERROR 用尽 → 终止整条链
    setItems([{ label: '', value: 'AT+CWJAP', seq: 1, timeout: 2000, expect: 'OK', retry: 1 }]);
    script = [{ state: 'err' }, { state: 'err' }];
    sb.setQcmdLoop('main', true);
    checkDsl(await waitFor(() => !sb.qcmdLoopRunning('main'), 1500), 'ERROR 重试用尽 → 终止整条链');
    checkDsl(sent.length === 2, '上限 1 → 一共发 2 次（首次 + 1 次重发）', String(sent.length));
    checkDsl(/连续 2 次收到 ERROR/.test(toasts.join(' | ')), '终止原因写清"连续几次 ERROR"', toasts.join(' | '));

    // ④ 等满超时（Rust 一直说"还没结论"）→ 终止整条链
    setItems([{ label: '', value: 'AT+RST', seq: 1, timeout: 60, expect: 'OK' }]);
    script = []; stateDefault = 'waiting';
    sb.setQcmdLoop('main', true);
    checkDsl(await waitFor(() => !sb.qcmdLoopRunning('main'), 3000), '等满超时 → 终止整条链');
    checkDsl(/超时终止/.test(toasts.join(' | ')) && /60ms/.test(toasts.join(' | ')),
      '终止原因写清"哪一条 + 等多久"', toasts.join(' | '));

    // ⑤ busy 只算"继续等"：不算结论、也不重发（脚本永远回 busy，免得它中途收到 OK 又发下一条）
    setItems([{ label: '', value: 'AT+CWJAP', seq: 1, timeout: 2000, expect: 'OK' }]);
    script = []; stateDefault = 'busy';
    sb.setQcmdLoop('main', true);
    checkDsl(await waitFor(() => sent.length >= 1, 800), '（前置）busy 用例：已经发出去这一条');
    await new Promise(r => setTimeout(r, 300));    // 在 busy 上多转几圈（轮询 60ms/次）
    checkDsl(sent.length === 1, 'busy 期间不重发（还是那一条）', JSON.stringify(sent.map(x => x.idx)));
    check(!logs.some(t => /busy|收到 OK|已发出/.test(t)),
      '★ busy 只是"继续等"，也不再写监视窗口', logs.join(' | ') || '(一个字都没有)');
    sb.stopQcmdLoop('main');

    // ⑥ 超时填 0 = 这条不等回话，按 20ms 兜底连发（连续 HEX 帧），且**逐条不写日志**
    setItems([{ label: '', value: '01 02', seq: 1, timeout: 0, hex: true },
              { label: '', value: '03 04', seq: 2, timeout: 0, hex: true }]);
    sb.setQcmdLoop('main', true);
    check(await waitFor(() => sent.length >= 2, 1500),
      '超时填 0 的条目按最小间隔连发，不等回话', JSON.stringify(sent.map(x => x.idx)));
    check(calls.filter(c => c.cmd === 'qcmd_hs_arm').length === 0,
      '填 0 的条目根本不会 arm（不去问"回话了吗"）');
    // ★ 不等回话的条目**一句提示都不给**（用户 2026-10 要求："直接发送，不做任何提示" ——
    //   逐条那行和开循环那行总结都删了）。日志里不该出现任何"已发出"/"本次循环有"。
    check(sent.length >= 2 && !logs.some(t => /条已发出|本次循环有/.test(t)),
      '★ 不等回话的条目只发不说：日志里没有"已发出"、也没有开循环的总结',
      logs.join(' | ') || '(一个字都没有)');
    sb.stopQcmdLoop('main');

    // ⑥b ★ 没写「期望」= 不校验回话，但**节奏仍按这条自己的「超时」**（2026-10 用户报的 bug：
    //     文件里没写期望却仍按内置 OK 判，设备不回 OK 的指令全被判超时 → 整条链停在第一条上，
    //     表现就是"只能发送一次"。第一版修完又把它写死成 20ms 连发 —— 用户当场问
    //     "为什么是固定 20ms？不是通过超时来配置？"）
    setItems([{ label: '', value: '121351564', seq: 1, timeout: 300 },   // 超时 300、但没写期望
              { label: '', value: 'AT+X', seq: 2, timeout: 300 }]);
    script = []; stateDefault = 'waiting';        // 就算假 Rust 永远说"还没结论"
    sb.setQcmdLoop('main', true);
    check(await waitFor(() => sent.length >= 1, 800), '（前置）第一条发出去了');
    check(calls.filter(c => c.cmd === 'qcmd_hs_arm').length === 0,
      '★ 没写期望的条目根本不 arm（不摆 Rust 状态、也不轮询 qcmd_hs_state）');
    check(sb.qcmdLoopRunning('main') && !logs.some(t => /超时终止/.test(t)),
      '★ 不会因为"设备没回 OK"就终止整条链（旧行为：发一次就停）', logs.join(' | '));
    check(sent.length === 1,
      '★ 节奏 = 这条自己的「超时」：不是立刻发下一条（那会被写死成 20ms）',
      JSON.stringify(sent.map(x => x.idx)));
    check(await waitFor(() => sent.length >= 2, 1500), '等满「超时」（300ms）才发下一条');
    check(!logs.some(t => /本次循环有|条已发出/.test(t)),
      '★ 开循环也不提示（"直接发送，不做任何提示"）：日志里一个字都没有',
      logs.join(' | ') || '(一个字都没有)');
    sb.stopQcmdLoop('main');

    // ⑦ 跑着的时候掉线 → 自愈停止（断开路径就是这么调的：updateMonitorUI(false) → stopQcmdLoop）
    setItems([{ label: '', value: 'AT+RST', seq: 1, timeout: 60000, expect: 'OK' }]);
    script = []; stateDefault = 'waiting';
    m.isConnected = true;
    sb.setQcmdLoop('main', true);
    check(await waitFor(() => sent.length >= 1, 800), '（前置）已经发出去一条');
    m.isConnected = false;
    sb.stopQcmdLoop('main', '监控已断开，循环发送已停止');
    check(await waitFor(() => !sb.qcmdLoopRunning('main') && !sb._qcmdLoopBusy['main'], 1000)
      && /已断开/.test(toasts.join(' | ')),
      '掉线时立刻中断"等回话"这一步（**不等它超时** —— 超时可能被用户设成 10 分钟）',
      toasts.join(' | '));
    check(!sb._qcmdHsPoll['main'], '中断后轮询 interval 也收掉了');

    // ⑦b ★★ 发送失败（写设备报 I/O error / 连接已断）→ **必须自愈停止整条链**。
    //   2026-10 用户报的 WSL 事故：WSL 面板在设备被 usbipd detach 后 `isConnected` 仍是 true，
    //   而 `sendQcmdItem` 当时把"没内容"和"发不出去"混成一个 false，于是"写设备失败"被当成
    //   "这条空、跳过"，qcmdLoopStep 立刻重排同一拍 → **0ms 间隔无限刷**
    //   「发送失败: write failed: [Errno 5] Input/output error」+
    //   「第 …条没内容可发，已跳过」，循环永不停止、日志被刷爆，只能手动点停。
    //   ⚠️ 用**三条**的链：旧行为下"跳过"会接着发第 2、3 条（而不是停在 1 条上），
    //   所以 `sent.length === 1` 这条能真正抓住"失败后又重发"。
    setItems([{ label: '', value: '1234567891021211', seq: 1, timeout: 0 },   // 不等回话的条目
              { label: '', value: 'AT+TWO', seq: 2, timeout: 0 },
              { label: '', value: 'AT+THREE', seq: 3, timeout: 0 }]);
    sendResult = 'failed';
    sb.setQcmdLoop('main', true);
    check(await waitFor(() => !sb.qcmdLoopRunning('main'), 1500),
      '★ 发送失败 → 循环**自愈停止**（旧行为：永远不停，0ms 间隔刷屏）');
    check(sent.length === 1, '★ 失败之后不再重发（不是"跳过继续走"）', String(sent.length));
    check(/发送失败/.test(toasts.join(' | ')) && /已停止/.test(toasts.join(' | ')),
      '★ 停止原因写清"发送失败"（自愈停止要给 toast，不能静默）', toasts.join(' | '));
    check(!logs.some(t => /没内容可发/.test(t)),
      '★ 发送失败**不许**说成"没内容可发"（文案说反 = 对用户说谎）', logs.join(' | '));
    check(!sb._qcmdLoopTimers['main'] && !sb._qcmdLoopBusy['main'],
      '★ 自愈停止之后不留还在跑的定时器与重入闸');
    check(m.qcmdLoop === false, '★ 循环标记也清掉（不留"亮着但其实没跑"的僵尸态）');

    // ⑦c 'offline'（监视器已不在连接态）同样要停 —— 这条兜住"状态更新晚了一拍"
    setItems([{ label: '', value: 'AT', seq: 1, timeout: 0 }]);
    sendResult = 'offline';
    sb.setQcmdLoop('main', true);
    check(await waitFor(() => !sb.qcmdLoopRunning('main'), 1500),
      '★ 发送时已不在连接态（offline）→ 同样自愈停止', toasts.join(' | '));
    check(sent.length === 1, '★ offline 也不重发', String(sent.length));

    // ⑦d 整轮都是**空条目** → 熔断停止（`skip` 既不停止也不消耗条目，照样会 0ms 空转刷屏）
    setItems([{ label: '', value: '', seq: 1, timeout: 0 }]);
    sendResult = 'empty';
    sb.setQcmdLoop('main', true);
    check(await waitFor(() => !sb.qcmdLoopRunning('main'), 1500),
      '★ 整轮没有可发送的内容 → 熔断停止（旧行为：0ms 空转刷「没内容可发，已跳过」）');
    check(/没有内容可发/.test(toasts.join(' | ')), '熔断原因写清"没有内容可发"', toasts.join(' | '));
    check(!sb._qcmdLoopTimers['main'], '熔断后不留定时器');

    // ⑦e 只要链上**还有**能发的条目，空条目就只是"跳过"，**不许**误熔断
    setItems([{ label: '', value: '', seq: 1, timeout: 0 },      // 空（桩按条目返回 empty）
              { label: '', value: 'AT+OK', seq: 2, timeout: 0 }]);// 有内容
    sendResult = idx => (idx === 0 ? 'empty' : 'ok');
    sb.setQcmdLoop('main', true);
    check(await waitFor(() => sent.length >= 3, 2000) && sb.qcmdLoopRunning('main'),
      '★ 链上还有能发的条目时不熔断（空条目只是跳过，照旧继续走）',
      JSON.stringify(sent.map(x => x.idx)));
    check(!toasts.some(t => /没有内容可发/.test(t)), '不许误报"整轮空转"', toasts.join(' | '));
    sb.stopQcmdLoop('main');
    sendResult = 'ok';

    // ⑧ 反复停：幂等，不留悬挂状态
    m.isConnected = true;
    sb._qcmdLoopTimers['main'] = 333; sb._qcmdHsPoll['main'] = 444;
    sb.stopQcmdLoop('main');
    check(!sb._qcmdLoopTimers['main'] && !sb._qcmdHsPoll['main'] && !sb._qcmdLoopBusy['main'],
      '再停一次仍然干净（定时器 / 轮询 / 重入闸都不残留）');
    check(!sb.qcmdLoopRunning('main'), '停掉之后不会自己又跑起来');

    // ⑨ 跳转（分支与循环）：成功跳 / 失败跳（超时也算失败）/ 结束 / 目标不存在降级 / 连续跳转上限
    setItems([{ label: '', value: 'A', seq: 1, timeout: 2000, expect: 'OK', okgoto: '3' },
              { label: '', value: 'B', seq: 2, timeout: 2000, expect: 'OK' },
              { label: '', value: 'C', seq: 3, timeout: 2000, expect: 'OK' }]);
    script = [{ state: 'ok' }, { state: 'ok' }];
    sb.setQcmdLoop('main', true);
    checkDsl(await waitFor(() => sent.length >= 2, 1500),
      '成功跳转：第 1 条收到 OK → 跳到顺序号 3', JSON.stringify(sent.map(x => x.idx)));
    checkDsl(sent[1] && sent[1].idx === 2, '中间那条（顺序号 2）被跳过', JSON.stringify(sent.map(x => x.idx)));
    check(!logs.some(t => /跳转到顺序号 3/.test(t)),
      '★ 跳转也不写监视窗口（用户 2026-10："都需要删除"）', logs.join(' | ') || '(一个字都没有)');
    sb.stopQcmdLoop('main');

    setItems([{ label: '', value: 'A', seq: 1, timeout: 60, expect: 'OK', errgoto: '3' },   // 第 1 条必超时
              { label: '', value: 'B', seq: 2, timeout: 2000, expect: 'OK' },
              { label: '', value: 'C', seq: 3, timeout: 2000, expect: 'OK' }]);
    script = []; stateDefault = 'waiting';
    sb.setQcmdLoop('main', true);
    check(await waitFor(() => sent.length >= 2, 3000),
      '失败跳转：**超时也算失败**（配网失败多半是超时而不是 ERROR，只认 ERROR 这功能就没用）',
      JSON.stringify(sent.map(x => x.idx)));
    checkDsl(sent[1] && sent[1].idx === 2, '超时后跳到顺序号 3', JSON.stringify(sent.map(x => x.idx)));
    sb.stopQcmdLoop('main');

    setItems([{ label: '', value: 'A', seq: 1, timeout: 2000, expect: 'OK', okgoto: 'end' }]);
    script = [{ state: 'ok' }];
    sb.setQcmdLoop('main', true);
    checkDsl(await waitFor(() => !sb.qcmdLoopRunning('main'), 1500),
      '「成功跳转 = 结束」→ 正常收尾（循环停下）');
    check(toasts.length === 0, '正常收尾不弹错误 toast（它不是失败）', toasts.join(' | '));
    check(!logs.some(t => /收尾/.test(t)),
      '★ 正常收尾同样不写监视窗口（"成功跳转 = 结束"只熄开关）', logs.join(' | ') || '(一个字都没有)');

    setItems([{ label: '', value: 'A', seq: 1, timeout: 2000, expect: 'OK', okgoto: '9' },   // 没有顺序号 9
              { label: '', value: 'B', seq: 2, timeout: 2000, expect: 'OK' }]);
    script = [{ state: 'ok' }, { state: 'ok' }];
    sb.setQcmdLoop('main', true);
    checkDsl(await waitFor(() => sent.length >= 2, 1500),
      '跳转目标不在计划里 → 降级按「下一条」走（绝不静默乱跳）', JSON.stringify(sent.map(x => x.idx)));
    checkDsl(sent[1] && sent[1].idx === 1, '降级后发的是下一条', JSON.stringify(sent.map(x => x.idx)));
    check(!logs.some(t => /已经不在计划里/.test(t)),
      '★ 降级说明也不写监视窗口（细节留给 console.warn）', logs.join(' | ') || '(一个字都没有)');
    sb.stopQcmdLoop('main');

    // 自己跳自己：**连续**跳转上限必须兜住（这是"只会打转"的语法的唯一护栏）
    setItems([{ label: '', value: 'A', seq: 1, timeout: 0, okgoto: '1' }]);
    sb.setQcmdLoop('main', true);
    check(await waitFor(() => !sb.qcmdLoopRunning('main'), 12000),
      '连续跳转超过上限 → 自愈停止（防死循环）');
    check(/跳转次数超过上限/.test(toasts.join(' | ')), '停止原因写明是跳转上限', toasts.join(' | '));

    // ⑩ ★ 停掉又立刻重开：旧那一拍还在"等间隔"里，醒过来时**不许**删新一轮的重入闸、也不许替它发指令
    //    （2026-10 由 ⑨ 的"失败跳转"用例当场抓出来的真 bug：它把 pos 推进成"下一条"、
    //     终值从 [0,2] 变成 [0,1]。修法是给每一轮一个 `_qcmdLoopRun`，停/开都 +1，跨轮的那一拍直接作废）
    setItems([{ label: '', value: 'A', seq: 1, timeout: 300 }]);       // 旧一轮：发完睡 300ms
    sb.setQcmdLoop('main', true);
    check(await waitFor(() => sent.length === 1, 800), '（前置）旧一轮发了 A，随后它在等自己的间隔');
    sb.stopQcmdLoop('main');
    setItems([{ label: '', value: 'B', seq: 1, timeout: 1500 }]);      // 新一轮：发完睡 1500ms
    sb.setQcmdLoop('main', true);
    check(await waitFor(() => sent.length === 1, 800), '（前置）新一轮发了 B（setItems 会把 sent 清零）');
    await new Promise(r => setTimeout(r, 700));                        // 旧那一拍（t≈300ms）早该醒了
    check(sent.length === 1,
      '★ 旧那一拍醒过来后没有插进来多发一条（"关一下再开"不该多打一拍）',
      JSON.stringify(sent.map(x => x.idx)));
    sb.stopQcmdLoop('main');
  }

  // ---- 设备名来源：广播名 vs 系统/GAP 名（2026-09 用户报"左侧设备名出错了"）----
  // 真相：btleplug 的 winrt 后端在 connect() 成功后拿 Windows 系统名**覆盖** local_name
  // （vendor/btleplug/src/winrtble/peripheral.rs 的 "Query the system-cached device name"，
  // **不是**我们那 4 处补丁之一），而 advertisement_name 仍是广播里的名字。前端两处用了相反的
  // 优先级 → 同一台设备"卡片名"与"广播名"互相矛盾，且名字在连上的瞬间跳变。
  console.log('\n【设备名来源】');
  {
    const vend = fs.readFileSync(
      path.join(root, 'src-tauri', 'vendor', 'btleplug', 'src', 'winrtble', 'peripheral.rs'), 'utf8');
    const vendDev = fs.readFileSync(
      path.join(root, 'src-tauri', 'vendor', 'btleplug', 'src', 'winrtble', 'ble', 'device.rs'), 'utf8');
    check(/Query the system-cached device name/.test(vend)
      && /let mut local_name_guard = self\.shared\.local_name\.write\(\)\.unwrap\(\);/.test(vend)
      && /\*local_name_guard = Some\(name_str\);/.test(vend),
      '上游 winrt 后端确实在 connect() 后用系统名覆盖 local_name（钉住"我们知道原因"）');
    check(/fn name\(&self\)[\s\S]{0,120}?self\.device\.Name\(\)/.test(vendDev),
      '那个名字就是 WinRT 的 BluetoothLEDevice.Name（我们没解析它）→ 它可能是系统缓存/投射的误识别');
    check(/name: j\.advertisement_name \|\| j\.local_name/.test(html),
      '★ 设备名优先用**广播名**：local_name 连上后会被系统名覆盖，用它名字会在连接瞬间跳变');
    check(!/name: j\.local_name \|\| j\.advertisement_name/.test(html),
      '别把优先级写回去（那样"卡片名"与"广播名"两行会互相矛盾）');
    // ★ 用户 2026-09 判定："tSample 是误识别" → 那个系统名**不进界面**（不单列、不当主名）
    check(!/gapName/.test(html) && !/advRow\('系统名'/.test(html),
      '★ 界面不展示那个"系统名"：它不是我们从报文里解出来的，留着会让人以为解析错了');
    check(/name: j\.advertisement_name \|\| j\.local_name \|\| ''/.test(html),
      '只有设备**根本没广播名字**时才拿系统名兜底（否则界面只剩"未知设备"，更没用）');
  }

  // ==================== BLE OTA（固件升级）阶段 0 ====================
  // 阶段 0 = 只选固件 + 只校验 + 只读设备版本，**不写设备**。见 doc/BLE_OTA_EVALUATION.md。
  // 这里守三件事：① 纯函数算得对（版本对照 / 字节数 / 特征定位）；② 阶段 0 里**没有任何写入调用**
  // （半成品固件写入 = 变砖）；③ 前端调的 id 与命令都真实存在（否则按钮点了什么都不发生）。
  console.log('\n【BLE OTA（阶段 0：选固件 + 校验）】');
  {
    // 先剥注释再扫：OTA 文件的注释里**故意**提到了 ble_write（"别偷偷调它"），
    // 不剥掉的话这条断言会被自己的注释绊倒。
    const otaFile = fs.readFileSync(path.join(root, 'src', 'js', '84-ble-ota.js'), 'utf8');
    const otaCode = otaFile
      .replace(/\/\*[\s\S]*?\*\//g, '')
      .replace(/^[ \t]*\/\/.*$/gm, '');

    // ---- ① 入口与弹窗 ----
    // ⚠️ 脚本标签要读**原始骨架**：`html` 是 readFrontendSource() 内联回来的"逻辑单文件"，
    // 里面的 `<script src>` 已经被替换成内联块了，在 html 上正则必然找不到。
    const skeletonSrc = fs.readFileSync(path.join(root, 'src', 'index.html'), 'utf8');
    check(/<script src="js\/84-ble-ota\.js"><\/script>/.test(skeletonSrc),
      '84-ble-ota.js 已通过 <script src> 加载（没挂上 = 整个功能不存在）');
    check((html.match(/id="bleOtaModal"/g) || []).length === 1,
      'OTA 弹窗只有一个（不重复造第二个）');
    check(/function openBleOtaModal\(\)/.test(html) && /onclick="openBleOtaModal\(\)"/.test(html),
      '设备详情页头部有「固件升级」入口（源码里在，**当前被总开关关着**，见下一条）');
    check(/ble-ota-btn[\s\S]{0,400}?\(dev\.connected \? '' : 'disabled '\)/.test(html),
      '「固件升级」按钮未连接时禁用（OTA 只能对已连接的设备发起）');
    // ---- ①.1 整条 OTA **当前是隐藏状态**（用户 2026-09："OTA 的功能先隐藏起来吧"）----
    // ⚠️ 隐藏用开关、不是删代码：阶段 0/1 的引擎与配套都还在，卡住的只是真机协议的 crc16 参数。
    // 这两条同时守住"确实是关的"和"写明了为什么关、以及怎么打开" —— 缺一条就会变成
    // "功能悄悄消失、半年后没人记得它存在过"。
    check(/var BLE_OTA_UI_ENABLED = false;/.test(html),
      '★ OTA 入口总开关当前是 false（界面上看不到「固件升级」按钮）');
    check(/BLE_OTA_TELINK\.md[\s\S]{0,900}?var BLE_OTA_UI_ENABLED = false;/.test(html),
      '★ 关掉的理由写明了（等真机核对泰凌微 OTA 的 crc16 参数，见 doc/BLE_OTA_TELINK.md）');
    check(/typeof BLE_OTA_UI_ENABLED !== 'undefined' && BLE_OTA_UI_ENABLED[\s\S]{0,200}?ble-ota-btn/.test(html),
      '★ 设备详情页那颗按钮**真的被开关控制着**（不是只写了个没人用的变量）');
    check(/if \(!BLE_OTA_UI_ENABLED\) return;/.test(html),
      '★ 关掉时 `openBleOtaModal()` 自己也拒绝打开（只藏按钮的话，一句手动调用就能把流程喊出来）');

    // ---- ② ★ 阶段 0 绝不写设备 ----
    // 这条是本次改动的**核心安全断言**：阶段 0 只允许只读命令。
    const otaCmds = [...new Set([...otaCode.matchAll(/invoke\('([a-zA-Z_]+)'/g)].map((m) => m[1]))];
    const forbidden = otaCmds.filter((t) => /^ble_(write|write_descriptor|subscribe|unsubscribe|disconnect|connect)/.test(t));
    check(otaCmds.length > 0 && forbidden.length === 0,
      '★ 阶段 0 的 OTA 代码只调只读命令（选固件 / 重解析 / 列最近 / 读版本），没有任何写设备或断链的命令',
      '违规：' + forbidden.join(',') + ' 全部：' + otaCmds.join(','));
    check(otaCmds.indexOf('ota_pick_firmware') >= 0 && otaCmds.indexOf('ota_inspect_firmware') >= 0
      && otaCmds.indexOf('ota_list_firmwares') >= 0,
      '选固件走的是 ota_* 三条命令（固件字节从不进 IPC）', otaCmds.join(','));

    // ---- ③ 跨边界：前端调的每个 id / 命令都真实存在 ----
    // 取不到 id 的后果不是报错，而是"按钮点了什么都不发生" —— 这类静默失败最难查。
    const otaIds = [...new Set([...otaCode.matchAll(/getElementById\('([A-Za-z0-9_]+)'\)/g)].map((m) => m[1]))];
    const missingIds = otaIds.filter((id) => !(new RegExp('id="' + id + '"')).test(html));
    check(otaIds.length >= 6 && missingIds.length === 0,
      'OTA 用到的每个元素 id 都在 index.html 里（少一个就是静默失效）', missingIds.join(','));
    const missingCmds = otaCmds.filter((c) => !(new RegExp('fn ' + c + '\\b')).test(mainRs));
    check(missingCmds.length === 0,
      'OTA 调的每个后端命令都在 main.rs 里定义了（少一个就是点了没反应）', missingCmds.join(','));
    check(/ota_pick_firmware,\s*\n\s*ota_inspect_firmware,\s*\n\s*ota_list_firmwares,/.test(mainRs),
      '三条 OTA 命令都注册进了 generate_handler（漏注册 = 运行期 command not found）');
    // 后端那一半：路径白名单与「读前判上限」是安全边界，不是装饰
    check(/fn ota_firmware_allowed\(/.test(mainRs) && /这个路径不是你在文件框里选过的/.test(mainRs),
      '固件路径只认用户在原生框里选过的（否则等于给本机任意进程一个文件读取原语）');
    check(/ota_check_size\(meta\.len\(\)\)\?/.test(mainRs),
      '大小上限在读文件**之前**判（别等读完才发现太大）');

    // ---- ④ 纯函数行为 ----
    const sbOta = { console, TextDecoder };
    vm.createContext(sbOta);
    vm.runInContext([
      extractFunction('shortUuid'),   // bleOtaFindChar 靠它把 uuid 归一化后再比
      extractVar('BLE_OTA_DIS_CHARS'),
      extractFunction('bleOtaFindChar'), extractFunction('bleOtaHasService'),
      extractFunction('bleOtaSvcCharShorts'), extractFunction('bleOtaReadBlockReason'),
      extractFunction('bleOtaFmtSize'), extractFunction('bleOtaDecodeVersion'),
      extractFunction('bleOtaVerdict'), extractFunction('bleOtaFwRows'),
    ].join('\n'), sbOta);

    check(sbOta.BLE_OTA_DIS_CHARS.length === 5
      && sbOta.BLE_OTA_DIS_CHARS.some((d) => d.uuid === '2A26' && d.key === 'firmware'),
      'DIS 版本表里必须有 0x2A26 Firmware Revision String（升级后拿它做验收）');

    check(sbOta.bleOtaFmtSize(512) === '512 B' && sbOta.bleOtaFmtSize(2048) === '2.0 KB'
      && sbOta.bleOtaFmtSize(3 * 1024 * 1024) === '3.00 MB',
      '字节数显示成人话', [512, 2048, 3 * 1024 * 1024].map(sbOta.bleOtaFmtSize).join('|'));
    check(sbOta.bleOtaFmtSize(undefined) === '0 B', '拿不到大小时显示 0 B（不显示 NaN）', sbOta.bleOtaFmtSize(undefined));

    // ★ 真机回归（用户截图：ai-thinker 设备 0x180A 明明在，界面却说「设备未提供 0x180A」）：
    //   根因是拿**完整 128 位字符串硬比**。现在统一走 shortUuid 归一化，三种写法都必须命中。
    const svcTree = [{
      uuid: '0000180a-0000-1000-8000-00805f9b34fb',
      characteristics: [
        { uuid: '00002A26-0000-1000-8000-00805F9B34FB' },   // 大写完整形式
        { uuid: '00002a29-0000-1000-8000-00805f9b34fb' },   // 小写完整形式（btleplug 的写法）
        { uuid: '2A24' },                                    // 短形式（别的后端可能这么给）
      ],
    }];
    check(!!sbOta.bleOtaFindChar(svcTree, '2A26') && !!sbOta.bleOtaFindChar(svcTree, '2A29')
      && !!sbOta.bleOtaFindChar(svcTree, '2A24'),
      '★ uuid 的三种写法（大写完整 / 小写完整 / 短）都能命中（按完整 128 位硬比会误报"没有"）');
    check(sbOta.bleOtaFindChar(svcTree, '2A27') === null,
      '服务树里没有的特征返回 null（不是抛错，也不是编一个出来）');
    check(sbOta.bleOtaFindChar(null, '2A26') === null, '服务树为空时不抛错');
    check(sbOta.bleOtaHasService(svcTree, '180A') === true && sbOta.bleOtaHasService(svcTree, '180F') === false,
      '能判断某个服务在不在（用来把"服务不在"与"服务在但没这个特征"分开说）');
    const onlyPnp = [{ uuid: '0000180a-0000-1000-8000-00805f9b34fb',
                       characteristics: [{ uuid: '00002a50-0000-1000-8000-00805f9b34fb' }] }];
    check(JSON.stringify(sbOta.bleOtaSvcCharShorts(onlyPnp, '180A')) === '["2A50"]',
      '能把服务下实际有哪些特征列出来（用户要知道该往设备侧补什么）',
      JSON.stringify(sbOta.bleOtaSvcCharShorts(onlyPnp, '180A')));

    // 三态必须分清：服务树空 / 没有 180A / 有 180A 但没有版本类特征
    check(sbOta.bleOtaReadBlockReason(svcTree) === null, '有版本类特征 → 不拦（返回 null）');
    check(/没拿到 GATT 服务树/.test(sbOta.bleOtaReadBlockReason([])),
      '服务树为空 → 让用户重连，而不是说设备没有某服务', sbOta.bleOtaReadBlockReason([]));
    check(/设备未提供 0x180A/.test(sbOta.bleOtaReadBlockReason([{ uuid: '0000fff0-0000-1000-8000-00805f9b34fb', characteristics: [] }])),
      '确实没有 180A → 照实说');
    const reason180A = sbOta.bleOtaReadBlockReason(onlyPnp);
    check(/没有版本类特征/.test(reason180A) && /2A50/.test(reason180A),
      '★ 有 180A 但没有版本类特征 → 这么说，并把现有特征列出来（别谎报"设备未提供 0x180A"）', reason180A);

    check(sbOta.bleOtaDecodeVersion([0x31, 0x2E, 0x32, 0x2E, 0x33, 0, 0]) === '1.2.3',
      '版本字段结尾的 NUL 被去掉（设备常在定长字段里补 0）',
      JSON.stringify(sbOta.bleOtaDecodeVersion([0x31, 0x2E, 0x32, 0x2E, 0x33, 0, 0])));
    check(sbOta.bleOtaDecodeVersion([]) === '' && sbOta.bleOtaDecodeVersion(null) === '',
      '空值返回空串（不抛错）');

    check(sbOta.bleOtaVerdict('1.2.3', '1.2.3').level === 'same', '版本一致 → same');
    check(sbOta.bleOtaVerdict('1.2.3', '1.2.4').level === 'diff', '版本不同 → diff');
    check(sbOta.bleOtaVerdict('V1.2', 'v1.2').level === 'same',
      '比较忽略大小写（"V1.2" 与 "v1.2" 是同一个版本）');
    check(sbOta.bleOtaVerdict('', '1.2.3').level === 'unknown'
      && sbOta.bleOtaVerdict('1.2.3', '').level === 'unknown',
      '缺一边 → unknown（读不到就说读不到，不猜）');
    check(!/比设备|设备.*(新|旧)|(新|旧)于/.test(sbOta.bleOtaVerdict('1.2.3', '1.2.4').text),
      '★ 不判断"谁新谁旧"：版本号写法各家不同（1.2.3 / V1.2 / 日期），猜大小必然误报');

    const rowsOk = sbOta.bleOtaFwRows({
      name: 'a.bin', size_text: '1.20 MB', header_kind: 'ai_pack_head', header_size: 169,
      body_size: 1258000, body_md5: 'AB', md5_match: true, header: { chip: 'BL60', head_version: 'V1.0', md5: 'AB' },
      file_sha256: 'DEAD', warnings: [],
    });
    check(rowsOk.some((r) => /一致/.test(r.v)) && rowsOk.some((r) => r.k === '固件体'),
      '有包头时把「MD5 校验结论」与「固件体大小」都说出来（只说"169 B 包头"等于没说）');
    check(rowsOk.every((r) => typeof r.k === 'string' && r.k.length > 0),
      '每一行都有键名（不做"只有值没有名"的行）');
    const rowsBad = sbOta.bleOtaFwRows({
      header_kind: 'ai_pack_head', header_size: 169, md5_match: false,
      header: { chip: 'UNKN' }, warnings: ['包头的 MD5 对不上'], file_sha256: 'X',
    });
    check(rowsBad.some((r) => r.cls === 'bad') && rowsBad.some((r) => r.cls === 'warn'),
      '校验失败标 bad、提醒标 warn（颜色有依据，不是随机上色）');
    check(rowsBad.some((r) => r.v.indexOf('包头的 MD5 对不上') >= 0),
      '后端的 warnings 原样展示出来（不吞掉）');
    const rowsRaw = sbOta.bleOtaFwRows({ header_kind: 'raw', md5_match: null, file_sha256: 'Y', warnings: [] });
    // 用户 2026-09 要求：这一行只写「未识别」—— 括号里那句"按裸固件"是我们的做法，
    // 不是这个字段的值（做法写在"已选固件…"那行日志里）。断言也跟着钉住这个措辞。
    check(rowsRaw.some((r) => r.k === '包头' && r.v === '未识别'),
      '★ 认不出包头时「包头」只写"未识别"（不拖一句做法在后面）',
      JSON.stringify(rowsRaw.filter((r) => r.k === '包头')));
    check(rowsRaw.filter((r) => r.k === '包头').every((r) => r.v.indexOf('裸固件') < 0),
      '「包头」那一行不再出现"裸固件"字样（做法不占字段值的位置）');
    check(rowsRaw.every((r) => r.cls !== 'bad'),
      '裸固件不该被判成"校验失败"（md5_match=null ≠ false）');
    check(sbOta.bleOtaFwRows(null).length === 0, '没选固件时不伪造任何行');

    // ---- ⑤ 目标设备：显示在**标题栏**里（用户 2026-09 要求：放 Title、居中） ----
    check(/<div class="ble-modal-head ble-ota-head">\s*<span class="ble-modal-title">固件升级（OTA）<\/span>\s*<span class="ble-ota-title" id="bleOtaDevLine">/
      .test(html.replace(/\r\n/g, '\n')),
      '标题栏左边是「固件升级（OTA）」、中间是设备名 + MAC（两个都在，别再把标题删掉）');
    check(/\.ble-ota-head \{ display:grid; grid-template-columns:minmax\(0,1fr\) auto minmax\(0,1fr\); align-items:center; \}/.test(html),
      '设备名 + MAC 相对**整个标题栏**居中（grid 左右等宽列；flex + text-align:center 会变成偏右）');
    check(/\.ble-ota-title \{[^}]*min-width:0;/.test(html),
      '设备名长了要显示省略号（min-width:0 少了，grid/flex 子项不会收缩、省略号不生效）');
    check(!/class="ble-ota-dev"/.test(html), '内容区里不再留目标设备那一行（搬走就搬干净）');
    const sbOtaTgt = {
      console, _bleConnAddr: null,
      _bleDevices: [{ address: 'AA:BB:CC:DD:EE:01', name: '模组A' }, { address: 'AA:BB:CC:DD:EE:02', name: '模组B' }],
    };
    vm.createContext(sbOtaTgt);
    vm.runInContext([
      extractFunction('bleOtaTargetParts'), extractFunction('bleOtaTargetText'),
    ].join('\n'), sbOtaTgt);
    check(/未连接设备/.test(sbOtaTgt.bleOtaTargetText()) && sbOtaTgt.bleOtaTargetParts().mac === '',
      '未连接时只有「未连接设备」这句提示、没有 MAC', JSON.stringify(sbOtaTgt.bleOtaTargetParts()));
    sbOtaTgt._bleConnAddr = 'AA:BB:CC:DD:EE:02';
    const tgtText = sbOtaTgt.bleOtaTargetText();
    check(/模组B/.test(tgtText) && !/模组A/.test(tgtText),
      '★ 标题栏显示的是**后端真实已连接**的那台，不是列表里选中的那台（写错设备比不写更糟）', tgtText);
    check(!/目标设备/.test(tgtText) && tgtText.indexOf('AA:BB:CC:DD:EE:02') >= 0,
      '标题栏只给「名称 + MAC」，不带「目标设备」前缀（用户 2026-09 要求删，别加回来）', tgtText);
    // 名称与 MAC **分开给**：界面上要把 MAC 单独上灰色（用户 2026-09：MAC 当提示信息用）
    const tgtParts = sbOtaTgt.bleOtaTargetParts();
    check(tgtParts.name === '模组B' && tgtParts.mac === 'AA:BB:CC:DD:EE:02',
      '名称与 MAC 是分开的两个字段（合在一起就没法只给 MAC 上灰色）', JSON.stringify(tgtParts));
    check(/<span class="ble-ota-devname" id="bleOtaDevName"><\/span><span class="ble-ota-mac" id="bleOtaDevMac"><\/span>/.test(html),
      '标题栏里是两个 span（名称 / MAC），不是一整段文本');
    check(/\.ble-ota-mac \{[^}]*color:var\(--text-d\)/.test(html),
      '★ MAC 用灰色（--text-d）当提示用，不跟名称抢注意力');
    check(/\.ble-ota-devname \{[^}]*color:var\(--text\)/.test(html),
      '设备名仍是正常前景色（别整行都灰了）');
    check(/\.ble-ota-mac \{[^}]*flex:0 0 auto/.test(html) && /\.ble-ota-devname \{[^}]*min-width:0/.test(html),
      '长设备名可省略、MAC 永远完整（MAC 是"我在写哪台设备"的凭据）');
    check(/bleOtaSyncTarget\(\)/.test(extractFunction('bleOnConnected'))
      && /bleOtaSyncTarget\(\)/.test(extractFunction('onBleLinkLost')),
      '连接与断开两条出口都刷新 OTA 弹窗（切设备/掉线后不能还写着上一台）');
    check(/变砖风险/.test(html) && /勿断开设备/.test(html),
      '弹窗里写明了变砖风险与"过程中勿断开设备"');
    check(/function bleOtaStartBlockReason\(/.test(html) && /先选择固件/.test(html)
      && /协议档里还没填「写入特征 UUID」/.test(html),
      '★「开始升级」不是死按钮：逐条说清为什么还不能开始（纯函数给原因），而不是毫无反应');
    // ---- ⑥ 风险提示：**内容区最前面 + 单行**（用户 2026-09 要求）----
    // 这句话是弹窗里最该先看到的，压在底部等于没写；单行是刻意的 —— 超了会折行、再超只能截断，
    // 而安全提示被截断比折行更糟。
    const riskSrc = (html.match(/<div class="ble-ota-risk">([\s\S]*?)<\/div>/) || [, ''])[1];
    const riskLines = riskSrc.split(/<br\s*\/?>/).map((s) => s.replace(/\s+/g, '')).filter(Boolean);
    check(riskLines.length === 1 && riskLines[0].length <= 42,
      '★ 变砖风险**单行**、≤42 字（放最前面、一行说完）',
      JSON.stringify(riskLines));
    check(/<div class="ble-modal-body ble-ota-body">[\s\S]*?<div class="ble-ota-risk">[\s\S]*?<div class="ble-ota-sec">/
      .test(html.replace(/\r\n/g, '\n')),
      '★ 风险提示在内容区**最前面**（排在第一个区块之前）——压在底部等于没写');
    // 用户 2026-09 要求删掉常驻说明（"阶段 0 · 只做选择与校验，不会写入设备"）：
    // 弹窗里只留"有结果才提示"的动态区，别再有常驻文案堆在上面。
    check(!/bleOtaStageNote/.test(html),
      '常驻说明函数已删干净（别又冒出一句常驻文案）');

    // ---- ⑦ 布局：读取版本进标题栏 / 删设备版本区 / 下方换成进度+日志（用户 2026-09 要求）----
    check(/<button class="ble-modal-btn ble-ota-verbtn" id="bleOtaVerBtn"/.test(html)
      && /\.ble-ota-verbtn \{ justify-self:end;/.test(html),
      '★「读取版本」在标题栏**最右**（grid 第三列 + justify-self:end）');
    check(!/id="bleOtaDevInfo"/.test(html) && !/id="bleOtaVerdict"/.test(html),
      '★ 内容区的「设备版本」显示区已删（读数与失败原因改走日志窗口）');
    check(/id="bleOtaBar"/.test(html) && /id="bleOtaStage"/.test(html)
      && /\.ble-ota-track \{/.test(html) && /\.ble-ota-bar \{/.test(html),
      '内容区有「更新进度」（轨道 + 填充条 + 阶段文字）—— 阶段 1 接上传输后只填数值');
    // 用户 2026-09 要求：「未开始」放在「更新进度」**右边**（不是自己单占一行 —— 单占一行会跟
    // 下面那条轨道脱开）。顺带钉住 font-weight:400：标题是 600，不覆盖就跟着变粗。
    check(/<div class="ble-ota-sec-title">更新进度<span class="ble-ota-stage" id="bleOtaStage">/
      .test(html),
      '★ 阶段文字在「更新进度」标题**右边**（同一行，不再单占一行）');
    check(/\.ble-ota-stage \{[^}]*margin-left:6px/.test(html)
      && /\.ble-ota-stage \{[^}]*font-weight:400/.test(html),
      '阶段文字与标题之间有间距，且不继承标题的 600 粗细（状态不该跟标题抢重点）');
    check(/id="bleOtaLog"/.test(html) && /\.ble-ota-log \{ height:132px; overflow-y:auto;/.test(html),
      '内容区有「日志」窗口：固定高度 132px + 自己滚（弹窗高度不跟着跳）');
    check(/function bleOtaLog\(text, level\)/.test(html) && !/function bleOtaNotice\(/.test(html),
      '★ 提示统一走 bleOtaLog（那套结果提示区已删：两块提示区并存必然漂移）');
    check(/BLE_OTA_LOG_MAX/.test(html) && /_bleOtaLogDropped/.test(html),
      '日志有上限且**丢弃记账**（超了丢最旧，并在窗口里说明省掉多少条）');
    check(/bleOtaLog\(v\.text, v\.level === 'same'/.test(html),
      '读过版本后把「固件 ↔ 设备版本」的对照结论也写进日志（别让它变成没人调的死函数）');

    // ---- ⑧ 阶段 1：真传输（协议档 / 二次确认 / 进度 / 中止）2026-09 ----
    // 阶段 1 起「开始升级」**真的会往设备写固件**，所以这一段的重心全在：
    // 别猜协议、别绕过人工确认、别让界面在传输中说实话。
    check(/id="bleOtaStartBtn" data-mcp-skip="1"/.test(html),
      '★「开始升级」带 data-mcp-skip：AI 的 ui_click 点不到它（危险门是按工具名判的，ui_click 不是危险工具）');
    check(/\.ble-modal-btn\.danger \{/.test(html) && /id="bleOtaAbortBtn"/.test(html)
      && /id="bleOtaCloseBtn"/.test(html),
      '有「中止」按钮（只在传输中显示）；「关闭」有 id（升级中要能锁住它）');
    ['bleOtaWriteUuid', 'bleOtaNotifyUuid', 'bleOtaAckMode', 'bleOtaChunk', 'bleOtaDelay',
      'bleOtaAckTimeout', 'bleOtaRetry', 'bleOtaStartHex', 'bleOtaFinishHex'].forEach((id) => {
      check(new RegExp('id="' + id + '"').test(html), '协议档字段 ' + id + ' 在界面里有入口');
    });
    check(/function bleOtaProfileDefaults\(\)[\s\S]{0,220}?writeUuid: ''/.test(html),
      '★ 协议档默认值里 UUID 是空的（设备侧是私有协议，预填任何值都是猜）');
    check(/invoke\('ota_start', \{ path: _bleOtaFw\.path, profileJson: JSON\.stringify\(profile\) \}\)/.test(html),
      '★ 真传输只通过 ota_start 一个入口（路径 + 协议档；固件字节仍不进 IPC）');
    check(/_bleOtaArmed/.test(html) && /确认升级/.test(html),
      '★ 人工二次确认：第一次点只是把按钮改成「确认升级」，第二次才真的开始写');
    check(/function bleOtaSetRunning\(on\)/.test(html)
      && /if \(_bleOtaRunning\) \{[\s\S]{0,220}?不能关闭弹窗/.test(html),
      '传输中不能关弹窗（关了就没进度可看，而后端还在写设备 —— 用户会以为"关掉就停了"）');
    check(/function bleOtaStopPoll\(\)/.test(html) && /clearInterval\(_bleOtaPoll\)/.test(html)
      && /_bleOtaPollLoggedPct/.test(html),
      '进度靠 400ms 轮询，且只在跨 10% 档位时写日志（别把 200 行的日志窗口刷爆）');
    check(/中止 ≠ 回滚/.test(html),
      '★ 中止的文案写明"撤不回来"（用户会以为中止 = 回到升级前）');
    // 后端那一半：唯一的写入入口 + 引擎三件套 + 两条硬约束
    check(/fn ota_start\(/.test(mainRs) && /fn ota_task_body\(/.test(mainRs)
      && /fn ota_profile_check\(/.test(mainRs) && /fn ota_chunk_span\(/.test(mainRs),
      '后端有传输引擎（协议档校验 / 分包 / 任务体）');
    // "没有整体超时"这条由 Rust 单测守着（`there_is_no_overall_timeout_constant`）：
    // 在 main.rs 里扫 `OTA_TOTAL_TIMEOUT` **扫不出结论** —— 那条单测的源码里就有这个字面量。
    check(/ack_timeout_ms/.test(mainRs) && /fn there_is_no_overall_timeout_constant\(\)/.test(mainRs),
      '★ 只有单片 ACK 超时、没有整体超时（Rust 侧那条单测守着"别加全局 deadline"）');
    check(/struct OtaAckSink/.test(mainRs) && /ack\.push\(n\.value\.clone\(\)\)/.test(mainRs)
      && !/state\.notify_buf[\s\S]{0,40}?ota_/i.test(mainRs),
      '★ 设备 ACK 走**独立出口**（绝不抢前端轮询的通知队列 —— 那条是单消费者队列）');
    check(/ota_start,\s*\n\s*ota_status,\s*\n\s*ota_abort,/.test(mainRs),
      '三条阶段 1 命令都注册进了 generate_handler（漏注册 = 点了没反应）');

    // 协议档纯函数行为（沙箱里真跑）
    const sbOta1 = { console };
    vm.createContext(sbOta1);
    vm.runInContext([
      'var _bleOtaProfile = null;',
      extractFunction('bleOtaProfileDefaults'), extractFunction('bleOtaProfileEnsure'),
      extractFunction('bleOtaNum'), extractFunction('bleOtaProfileLoad'),
      extractFunction('bleOtaProfileSummary'), extractFunction('bleOtaStartBlockReason'),
      extractFunction('bleOtaStageText'), extractFunction('bleOtaResultLine'),
      extractFunction('bleOtaRateText'),
    ].join('\n'), sbOta1);
    const blockOf = (fw, conn, prof) => sbOta1.bleOtaStartBlockReason(fw, conn, prof);
    const okFw = { md5_match: null };   // 裸固件：md5_match 是 null（"没有这个字段可校"），不是失败
    check(blockOf(null, 'AA:BB:CC', sbOta1.bleOtaProfileDefaults()) === '先选择固件',
      '没选固件 → 直说');
    check(blockOf(okFw, '', sbOta1.bleOtaProfileDefaults()) === '未连接设备', '没连设备 → 直说');
    check(/校验/.test(blockOf({ md5_match: false }, 'AA', sbOta1.bleOtaProfileDefaults())),
      '★ md5_match === false（真校验失败）才拦；null（裸固件没这个字段）不许拦 —— 两者不能混');
    check(/协议档/.test(blockOf(okFw, 'AA', sbOta1.bleOtaProfileDefaults())),
      '★ 协议档没填 → 卡在协议档这一条（而不是含糊地说"暂不能开始"）');
    check(blockOf(okFw, 'AA', { writeUuid: 'FFE1' }) === '',
      '填了写入特征就能开始（其余项都有可用的默认值）');
    check(/通知特征/.test(blockOf(okFw, 'AA', { writeUuid: 'FFE1', ackMode: 'notify' })),
      '★ 选了「等设备通知」却没填通知特征 → 拦（否则会等满超时才发现）');
    const badP = sbOta1.bleOtaProfileLoad({ chunkSize: 'abc', delayMs: -5, ackTimeoutMs: 999999, retry: '9' });
    check(badP.chunkSize === 0 && badP.delayMs === 0 && badP.ackTimeoutMs === 60000 && badP.retry === 9,
      '★ 坏值/越界一律收敛（NaN 回默认、越界夹住）—— 配置是能手改的 JSON，不能原样信',
      JSON.stringify(badP));
    check(sbOta1.bleOtaProfileLoad({ ackMode: '乱写' }).ackMode === 'write_response',
      '未知 ACK 方式回默认（write_response）');
    check(sbOta1.bleOtaProfileLoad(null).writeUuid === ''
      && sbOta1.bleOtaProfileDefaults().writeUuid === ''
      && sbOta1.bleOtaProfileDefaults().notifyUuid === '',
      '★ 从没配过 → UUID 是空的（绝不预填一个"像那么回事"的 UUID）');
    check(sbOta1.bleOtaStageText(null) === '未开始'
      && sbOta1.bleOtaStageText({ state: 'sending', pct: 42, sentBytes: 42, totalBytes: 100 }) === '传输中 42%（42/100 字节）'
      && sbOta1.bleOtaStageText({ state: 'done' }) === '已完成',
      '阶段文字把状态与百分比说清楚（进度条右边那一句）');
    check(/撤不回来/.test(sbOta1.bleOtaResultLine({ state: 'aborted', sentBytes: 1024 })),
      '★ 中止的结论行必须写明"已写入的部分撤不回来"');
    check(/不会生效/.test(sbOta1.bleOtaResultLine({ state: 'done', finishConfigured: false }))
      && /结束帧/.test(sbOta1.bleOtaResultLine({ state: 'done', finishConfigured: true })),
      '★ 传完但没配结束帧 → 如实说"设备多半不会生效"（不许报"升级成功"）');
    check(/未知原因/.test(sbOta1.bleOtaResultLine({ state: 'failed' })),
      '失败但后端没给原因时也要说清（不许静默）');
    check(sbOta1.bleOtaRateText(2048) === '2.0 KB/s' && sbOta1.bleOtaRateText(512) === '512 B/s',
      '速率显示成人话');
    check(/未配置/.test(sbOta1.bleOtaProfileSummary({ writeUuid: '' }))
      && /无结束帧/.test(sbOta1.bleOtaProfileSummary({ writeUuid: 'FFE1', finishHex: '' }))
      && /有结束帧/.test(sbOta1.bleOtaProfileSummary({ writeUuid: 'FFE1', finishHex: 'AA BB' })),
      '收起时的摘要行如实说"配没配、缺什么"');
  }

  // ---------- 终端模式：xterm.js 真终端（2026-10 用户要求「达到 Linux 终端层级」） ----------
  //
  // 旧实现是「提示符 + 单行输入框 + 本地补全」；现在整块换成 xterm.js：
  //   · 收到的原始字节直接喂 xterm（ANSI 光标/擦除/alt-screen 交给它解析）；
  //   · xterm 的 onData 按键流**原样**发出去（Enter=\r、Tab=\t、↑=\x1b[A），绝不追加行尾；
  //   · 本地不做回显（由设备侧 tty 回显）；普通输出区只是隐藏，日志照旧收（切回来还在）。
  // 这里用真实的 toggleTerminalMode / termSendRaw 跑行为断言，而不是只扫源码。
  {
    // ---- 静态约束：旧的本地补全/提示符实现必须整段消失，否则两套必然漂移 ----
    check(!/id\s*=\s*['"]?\s*termCurrent|termInput/.test(html), '旧的「提示符+输入框」DOM 已删除');
    check(!/completeTermTab|showTermComp|hideTermComp|termTokenStart|term-comp/.test(html),
      '旧的本地 TAB 补全整段删除（补全交给设备 shell）');
    check(/\.term-xterm\s*\{/.test(html) && /\.term-xterm\.on\s*\{/.test(html),
      'xterm 容器样式存在，靠 .on 显隐');
    check((html.match(/try \{ termWriteBytes\(mid, data\); \}/g) || []).length === 2,
      '串口与 WSL 两条接收路径都把原始字节喂给 xterm',
      String((html.match(/try \{ termWriteBytes\(mid, data\); \}/g) || []).length));
    const termSendSrc = extractFunction('termSendRaw');
    check(!/leStr|lineEnding|appendLineEnding/.test(termSendSrc),
      '终端发送不做任何行尾加工（Enter 的 \\r 由 xterm 给）');
    // 非终端模式必须保持原行为：普通输出/批量/接收三条路都不再感知终端状态，
    // 接收侧在终端没开时直通（termWriteBytes 立即返回）—— 改动只发生在"终端开着"时。
    check(!/_terminalBuffers/.test(extractFunction('appendOutput')) &&
      !/_terminalBuffers/.test(extractFunction('flushBatch')) &&
      !/_terminalBuffers/.test(extractFunction('appendRecvText')),
      '非终端模式路径与原行为一致（普通输出 / 批量 / 接收都不再引用终端状态）');
    check(/if \(!emu \|\| !data \|\| !data\.length\) return;/.test(extractFunction('termWriteBytes')),
      '终端没开时接收路径直通（termWriteBytes 立即返回，不影响普通视图）');

    // ---- 行为：假 DOM + 假 Terminal ----
    const mkEl = () => {
      const el = {
        _kids: [], parentNode: null, id: '', className: '', style: {}, contentEditable: '',
        get children() { return this._kids; },
        get nextSibling() {
          if (!this.parentNode) return null;
          const i = this.parentNode._kids.indexOf(this);
          return i >= 0 ? (this.parentNode._kids[i + 1] || null) : null;
        },
        appendChild(c) {
          if (c.parentNode) c.parentNode.removeChild(c);
          c.parentNode = this; this._kids.push(c); return c;
        },
        insertBefore(c, ref) {
          if (c.parentNode) c.parentNode.removeChild(c);
          const i = this._kids.indexOf(ref);
          c.parentNode = this;
          if (i < 0) this._kids.push(c); else this._kids.splice(i, 0, c);
          return c;
        },
        removeChild(c) {
          const i = this._kids.indexOf(c);
          if (i >= 0) { this._kids.splice(i, 1); c.parentNode = null; }
          return c;
        },
        _attrs: {},
        setAttribute(k, v) { this._attrs[k] = String(v); },
        getAttribute(k) { return this._attrs[k] !== undefined ? this._attrs[k] : null; },
        addEventListener() {}, focus() {}, blur() {}, querySelector() { return null; },
      };
      el.classList = {
        _s: {},
        add(c) { this._s[c] = 1; },
        remove(c) { delete this._s[c]; },
        contains(c) { return !!this._s[c]; },
        // 真 DOM 的 toggle(c, force)：给了第二参就是"设定"，不是"翻转"。
        // 置灰那套（updateTermModeBtns）全靠 force，假 DOM 不实现就会把断言骗过去。
        toggle(c, force) {
          if (force === undefined) { this._s[c] ? delete this._s[c] : (this._s[c] = 1); return; }
          if (force) this._s[c] = 1; else delete this._s[c];
        },
      };
      return el;
    };
    const output = mkEl(), body = mkEl(), sendBar = mkEl(), btn = mkEl();
    body.appendChild(output);

    const calls = [];
    class FakeTerminal {
      constructor(opts) {
        this.opts = opts || {}; this.cols = 80; this.rows = 24;
        this.options = { theme: this.opts.theme };
        FakeTerminal.last = this;
        FakeTerminal.count = (FakeTerminal.count || 0) + 1;
      }
      open(box) { this.element = { parentElement: box }; }
      onData(fn) { this._onData = fn; }
      attachCustomKeyEventHandler() {}
      write(d) { (this.writes = this.writes || []).push(String(d)); }
      writeln() {} clear() {} scrollToBottom() {} focus() {} blur() {}
      resize(c, r) { this.cols = c; this.rows = r; }
      dispose() { this.disposed = true; }
      getSelection() { return ''; }
    }
    const txLogs = [];
    const themeState = { name: 'default' };
    const sbTerm = {
      console,
      monitors: { main: { isConnected: true } },
      appendOutput(mid, type, text, opts) { txLogs.push({ mid, type, text, opts }); },
      _termPalCache: {},
      _terminalBuffers: {}, _termEmus: {},
      Terminal: FakeTerminal,
      TextEncoder,
      requestAnimationFrame: (fn) => fn(),
      navigator: { clipboard: { writeText() {} } },
      showToast() {},
      scheduleConfigSave() {},
      invokeTimeout(cmd, args) { calls.push({ cmd, args }); return Promise.resolve(); },
      getComputedStyle(el) {
        if (el && typeof el.className === 'string' && /^ansi-\d+$/.test(el.className)) {
          return { color: 'rgb(9,9,9)::' + themeState.name + '::' + el.className };
        }
        return {
          backgroundColor: 'rgb(28,30,34)',
          color: 'rgb(220,224,232)',
          getPropertyValue() { return '#4a7ab5'; },
        };
      },
      window: { ResizeObserver: null },
      document: {
        documentElement: { getAttribute() { return themeState.name; } },
        body: mkEl(),
        getElementById(id) {
          if (id === 'main-output') return output;
          return body._kids.find((k) => k && k.id === id) || null;
        },
        querySelector() { return sendBar; },
        createElement() { return mkEl(); },
      },
    };
    vm.createContext(sbTerm);
    // TERM_MUTED_BTNS 是数组常量（不是函数），按源码切片塞进沙箱，避免测试里再抄一份
    const iMuted = html.indexOf('var TERM_MUTED_BTNS');
    const termMutedSrc = html.slice(iMuted, html.indexOf('];', iMuted) + 2);
    vm.runInContext([
      extractFunction('termModeOn'),
      extractFunction('termAnsiPalette'),
      extractFunction('termRgba'),
      extractFunction('termThemeFor'),
      extractFunction('termLogSend'),
      extractFunction('termTrackInput'),
      extractFunction('termSendRaw'),
      extractFunction('syncTermSize'),
      extractFunction('ensureTerm'),
      extractFunction('refreshTermThemes'),
      extractFunction('toggleTerminalMode'),
      // 2026-10-27 新增：行缓冲（AT 指令）与终端模式下置灰的按钮
      extractFunction('leStr'),
      extractFunction('ibtnBlocked'),
      extractFunction('termLineBufOn'),
      extractFunction('termLineEndStr'),
      // 行缓冲的回显两个帮手：`termLineBufInput` 里直接调它们（漏了就会 ReferenceError）
      extractFunction('termLineBufRedrawEcho'),
      extractFunction('termLineBufInsertEcho'),
      extractFunction('termLineBufInput'),
      extractFunction('toggleLineBuf'),
      extractFunction('updateTermModeBtns'),
      'var TERM_LINEBUF_MAX = 8192;',
      'var TERM_HIST_MAX = 200;',
      termMutedSrc,
    ].join('\n'), sbTerm);

    check(Object.keys(sbTerm._termEmus).length === 0,
      '非终端模式不创建 xterm（点终端按钮才懒创建，普通模式零开销）');
    sbTerm.toggleTerminalMode(btn, 'main');   // 开
    const term = FakeTerminal.last;
    const box = body._kids.find((k) => k && k.id === 'main-xtermBox');
    check(!!term && !!box, '进入终端模式时创建了 xterm 实例与容器');
    check(btn.classList.contains('on'), '按钮进入 on 状态');
    check(output.style.display === 'none', '普通输出区在终端模式下被隐藏（但仍在 DOM 里）');
    check(sendBar.style.display === 'none', '发送栏在终端模式下隐藏');
    check(!!sbTerm._terminalBuffers.main, '终端模式标记置位（其他模块据此不动输出区光标）');
    check(box.classList.contains('on'), 'xterm 容器显示');
    check(output.contentEditable === 'false', '终端模式下输出区不可编辑（输入全部由 xterm 负责）');

    // 终端配色跟主题走：16 色 ANSI 取自当前主题的 .ansi-* （与普通输出区同一份），
    // 背景/前景/光标/选区取自输出区配色与主题强调色
    const xtermTheme = term.opts.theme;
    check(!!xtermTheme && xtermTheme.black === 'rgb(9,9,9)::default::ansi-30' &&
      xtermTheme.red === 'rgb(9,9,9)::default::ansi-31' &&
      xtermTheme.white === 'rgb(9,9,9)::default::ansi-37' &&
      xtermTheme.brightWhite === 'rgb(9,9,9)::default::ansi-97',
      '★ 终端 16 色 ANSI 调色板取自当前主题（与普通输出区同一份颜色）',
      JSON.stringify({ black: xtermTheme && xtermTheme.black, brightWhite: xtermTheme && xtermTheme.brightWhite }));
    check(xtermTheme.background === 'rgb(28,30,34)' && xtermTheme.foreground === 'rgb(220,224,232)',
      '终端背景/前景取自输出区实际配色');
    check(xtermTheme.cursor === '#4a7ab5' && xtermTheme.selectionBackground === 'rgba(74,122,181,0.35)',
      '光标与选区颜色来自主题强调色（选区半透明）', xtermTheme.selectionBackground);
    // 切主题：refreshTermThemes 用新主题重建调色板（缓存按 data-theme 区分）
    themeState.name = 'ink';
    sbTerm.refreshTermThemes();
    check(term.options.theme.black === 'rgb(9,9,9)::ink::ansi-30',
      '切换主题后终端调色板跟着换（按 data-theme 缓存 + refreshTermThemes）', term.options.theme.black);
    themeState.name = 'default';
    sbTerm.refreshTermThemes();
    // 进入终端模式：不摆本地提示、不回放日志，而是**自动向设备发一个回车**，让设备打印提示符
    check(calls.length === 1 && calls[0].cmd === 'send_data' && JSON.stringify(calls[0].args.data) === '[13]',
      '★ 进入终端模式自动发一个回车（设备会重新打印提示符）', JSON.stringify(calls.map((c) => c.args.data)));
    check(txLogs.length === 0, '自动回车不写 tx 日志（空命令没有内容可记）');

    // 按键 → 字节：真实终端行为，原样发，不追加任何行尾（calls[0] 是刚进入时的自动回车）
    term._onData('\r');        // Enter
    term._onData('\t');        // Tab
    term._onData('\u001b[A');  // ↑
    check(calls.length === 4 && calls.slice(1).every((c) => c.cmd === 'send_data'),
      '按键全部走 send_data（WSL 分栏走 send_wsl_serial）', JSON.stringify(calls.map((c) => c.cmd)));
    check(JSON.stringify(calls[1].args.data) === '[13]',
      'Enter 发 CR(0x0D)，不追加行尾', JSON.stringify(calls[1].args.data));
    check(JSON.stringify(calls[2].args.data) === '[9]',
      'Tab 发 HT(0x09) 给设备（本地不再拦截补全）', JSON.stringify(calls[2].args.data));
    check(JSON.stringify(calls[3].args.data) === '[27,91,65]',
      '↑ 原样发 ESC[A（方向键交给设备）', JSON.stringify(calls[3].args.data));

    // 命令级 tx 日志：敲字不记、回车记一条（src=ui）、退格生效、粘贴整段记一条
    term._onData('e'); term._onData('c'); term._onData('h');
    check(txLogs.length === 0, '敲字过程中不写日志（逐字符记会刷屏）');
    term._onData('\x7f'); term._onData('o');
    term._onData('\r');
    check(txLogs.length === 1 && txLogs[0].type === 'send' &&
      txLogs[0].text === 'eco' && txLogs[0].opts && txLogs[0].opts.src === 'ui',
      '★ 回车提交时记一条 send 日志（src=ui），退格已生效', JSON.stringify(txLogs.map((l) => l.text)));
    term._onData('\u001b[200~ls -l /tmp\u001b[201~');
    check(txLogs.length === 2 && txLogs[1].text === 'ls -l /tmp',
      '粘贴整段记一条 send 日志（剥掉 bracketed-paste 包裹）', JSON.stringify(txLogs.map((l) => l.text)));
    term._onData('\u001b[A');
    check(txLogs.length === 2, '方向键等纯转义序列不写日志（没有可记的命令内容）');

    sbTerm.toggleTerminalMode(btn, 'main');   // 关
    check(output.style.display === '', '退出终端模式后普通输出区恢复显示（历史日志还在）');
    check(sendBar.style.display === '', '发送栏恢复');
    check(!sbTerm._terminalBuffers.main, '终端模式标记清除');
    check(!box.classList.contains('on'), 'xterm 容器隐藏');
    check(output.contentEditable === 'true', '退出终端模式后输出区恢复可编辑（普通模式行为不变）');

    // 再开一次必须复用同一个实例（终端里的历史不能被清掉）
    sbTerm.toggleTerminalMode(btn, 'main');
    check(FakeTerminal.last === term && FakeTerminal.count === 1,
      '切走再切回复用同一个 xterm 实例（不清历史、不泄漏）');

    // ===== 2026-10-27：终端模式接 AT 指令 =====
    // 用户报的问题：终端模式"没有命令行缓冲而是立即发送"，逐键直发 + Enter 只发 \r + 退格被模组丢掉，
    // 三条凑一起 AT 命令必错。现在串口分栏默认「命令行缓冲」开（整行 + 行尾一次发出），
    // WSL 分栏默认关（那侧是 Linux shell，要 readline 的历史/补全）。两种口径都要留着。
    const lbBtn = mkEl(); lbBtn.id = 'main-btnLineBuf'; lbBtn.classList.add('on'); body.appendChild(lbBtn);
    const lnBtn = mkEl(); lnBtn.id = 'main-btnLineNum'; lnBtn.classList.add('on'); body.appendChild(lnBtn);
    const tsBtn = mkEl(); tsBtn.id = 'main-btnTs'; body.appendChild(tsBtn);
    const ecBtn = mkEl(); ecBtn.id = 'main-btnEcho'; body.appendChild(ecBtn);
    const leEl = mkEl(); leEl.id = 'main-lineEnding'; leEl.setAttribute('data-val', 'crlf'); body.appendChild(leEl);

    // ---- 置灰：行号 / 时间戳 / 回显 只作用于普通输出视图 ----
    sbTerm.updateTermModeBtns('main');
    check(lnBtn.classList.contains('ibtn-disabled') && tsBtn.classList.contains('ibtn-disabled') &&
      ecBtn.classList.contains('ibtn-disabled'), '★ 终端模式下「显示行号 / 时间戳 / 消息回显」置灰');
    check(lnBtn.classList.contains('on'), '置灰只改外观，不动用户原来的开关（退出终端模式后照旧生效）');
    check(/无关紧要/.test(lnBtn.getAttribute('title') || ''),
      '★ 置灰按钮的 title 说明"终端模式下无关紧要"（用 class 不用 disabled：disabled 元素收不到鼠标事件，提示弹不出来）',
      lnBtn.getAttribute('title'));
    check(!lbBtn.classList.contains('ibtn-disabled'), '终端模式下「命令行缓冲」可点（它只对终端模式生效）');

    // ---- 行缓冲：敲字不发送、本地回显、回车整行 + 行尾一次发出 ----
    const n0 = calls.length, w0 = (term.writes || []).length;
    term._onData('A'); term._onData('T');
    check(calls.length === n0, '★ 行缓冲：敲字过程中一个字节都不发（不再逐键直发）');
    check((term.writes || []).slice(w0).join('') === 'AT', '★ 行缓冲：本地回显（AT 模组常把回显关掉，不自己回显就看不见输入）');
    term._onData('\r');
    check(calls.length === n0 + 1 && JSON.stringify(calls[n0].args.data) === '[65,84,13,10]',
      '★ 行缓冲：回车把「整行 + CRLF」一次发出（AT 指令要的就是这一下）', JSON.stringify(calls[n0].args.data));
    check(txLogs[txLogs.length - 1] && txLogs[txLogs.length - 1].text === 'AT',
      '行缓冲提交的命令照样进 tx 日志（src=ui）');

    // 退格只在本地擦，不发给设备（0x7F 在 AT 解析器里就是垃圾）
    term._onData('A'); term._onData('X'); term._onData('\x7f'); term._onData('\r');
    check(JSON.stringify(calls[calls.length - 1].args.data) === '[65,13,10]',
      '★ 行缓冲：退格只擦本地缓冲，不发给设备', JSON.stringify(calls[calls.length - 1].args.data));

    // 方向键在**本地**编辑这一行（用户 2026-10-27 要求：行缓冲下上下左右要编辑命令行，不能直发）
    const n1 = calls.length;
    term._onData('B'); term._onData('\u001b[D'); term._onData('\u001b[C');
    check(calls.length === n1, '★ 行缓冲里 ←/→ 只在本地移动光标（ESC 序列绝不发给设备）');
    term._onData('\u001b[A');                          // ↑ 翻历史：把上一条提交过的命令填回缓冲
    check(calls.length === n1, '★ ↑ 翻历史也只是本地重画，不发给设备');

    // 行尾跟工具栏「行尾」下拉走
    leEl.setAttribute('data-val', 'lf');
    term._onData('\r');
    check(JSON.stringify(calls[calls.length - 1].args.data) === '[65,10]',
      '★ 行缓冲的行尾跟随「行尾」下拉（↑ 取回历史后回车，LF 示例）', JSON.stringify(calls[calls.length - 1].args.data));

    // 关掉 → 回到逐键直发（WSL 分栏的默认口径，vim/top 与 readline 都靠它）
    lbBtn.classList.remove('on');
    term._onData('C');
    check(JSON.stringify(calls[calls.length - 1].args.data) === '[67]', '关掉命令行缓冲 = 逐键直发');
    lbBtn.classList.add('on');

    // ---- 退出终端模式：三个按钮恢复，命令行缓冲反过来置灰 ----
    sbTerm.toggleTerminalMode(btn, 'main');
    check(!lnBtn.classList.contains('ibtn-disabled') && !tsBtn.classList.contains('ibtn-disabled') &&
      !ecBtn.classList.contains('ibtn-disabled'), '★ 退出终端模式后三个按钮恢复可点（不留在灰态）');
    check(lnBtn.getAttribute('title') === '显示行号', '退出后 title 还原成原来的说明', lnBtn.getAttribute('title'));
    check(lbBtn.classList.contains('ibtn-disabled'), '终端模式关着时「命令行缓冲」置灰（它只对终端模式生效）');
  }

  // ===== WSL 快捷启动：发行版名只能来自 WSL 自己报的列表（2026-10-14「点启动开出 PowerShell」事故） =====
  // 事故链条：升级 WSL 3.0.3 后 `wsl -l -v` 回了一段 `错误代码: 0 / 拒绝访问 Wsl/E_ACCESSDENIED`，
  // 后端把报错文本当成了发行版名 `错误代码:` → 界面多出一张卡片 → 点它的「启动」→
  // `wt -p 错误代码:` 找不到同名 profile → Windows Terminal **静默改用默认 profile（Windows PowerShell）**。
  const launchWsl = extractRustFn('fn launch_wsl(dist: Option<String>)');
  check(/let dist_name = resolve_launch_target\(&rows, dist\.as_deref\(\)\)/.test(launchWsl),
    'launch_wsl 的发行版名必须经 resolve_launch_target 核对过');
  check(!/Ubuntu-20\.04/.test(launchWsl),
    'launch_wsl 不再硬编码 "Ubuntu-20.04" 兜底（本机没这个发行版时会开出一个莫名的窗口）');
  check(/c\.arg\("wsl\.exe"\)\.args\(\["-d", &dist_name\]\);/.test(launchWsl),
    '★ wt 必须显式给出 `wsl.exe -d <发行版>`：只写 -p 时，profile 名对不上会被 WT 静默换成别的 profile');
  check(/c\.args\(\["wsl\.exe", "-d", &dist_name\]\);/.test(launchWsl),
    'conhost 回退分支同样显式 -d <发行版>（不靠"默认发行版"撞运气）');

  const parseWslList = extractRustFn('fn parse_wsl_list_verbose(text: &str)');
  check(/if rows\.is_empty\(\) \{\s*return Err\(wsl_output_excerpt\(text\)\)/.test(parseWslList),
    '★ 一行发行版都解析不出来时必须 Err（把 WSL 报错原文带回界面），绝不挑一个 token 当名字');
  const distroLine = extractRustFn('fn wsl_distro_row_from_line(line: &str) -> Option<WslDistroRow>');
  check(/for i in 1\.\.parts\.len\(\)[\s\S]{0,220}wsl_state_is_known\(parts\[i\]\)/.test(distroLine),
    '以「整段状态词」为锚点认列：名字里带空格（`wsl --import "My Distro"`）也不会被切断');
  check(/last_is_version && parts\.len\(\) >= 3/.test(distroLine),
    '状态词不认识时按「最右一段是数字」兜底 —— 老版本/异体措辞别让发行版从面板上消失');
  const stateKnown = extractRustFn('fn wsl_state_is_known(state: &str) -> bool');
  check(!/\.contains\(/.test(stateKnown) && /starts_with/.test(stateKnown),
    '★ 状态词必须按整段前缀判、不能用 contains：`…没有已安装的分发版。` 里的「安装」一旦命中，整句说明会被当成发行版行');
  const distroRows = extractRustFn('fn get_or_start_wsl_distro() -> Result<String, String>');
  check(/let rows = wsl_distro_rows\(\)\?;/.test(distroRows),
    'WSL 串口挑发行版也走同一份解析（旧实现会把 `错误代码:` 缓存成发行版名，之后全盘跟着错）');
  check(/读取 WSL 发行版列表失败：\{/.test(mainRs),
    '后端把 WSL 的原始报错摘要带进错误信息（界面与 AI 都能直接看到原因）');

  // 2026-11：错误文本先收敛成 msg（要拿它判"是不是超时"），所以这里允许两种写法。
  // 守的仍然是同一件事：**读不到列表时把原因显示在面板里**，而不是静默清空。
  check(/main-wslDistroList'\);[\s\S]{0,900}escapeHtml\((?:String\(e\)|msg)\)/.test(html),
    '前端读不到发行版列表时把原因显示在面板里（不再只是把区域清空）');
  check(/msg\.indexOf\('执行超时'\) >= 0[\s\S]{0,900}loadWslDistros\(true\)/.test(html),
    '超时是"慢"不是"坏"：自动重试一次，而不是甩一句红字（2026-11 用户报的 get_wsl_distributions 执行超时）');
  check(/showToast\('打开 WSL 终端失败: ' \+ e, 'error'\)/.test(html),
    '「打开终端」失败有 toast 提示（以前只有 console）');
  check(/showToast\('WSL 操作失败: ' \+ e, 'error'\)/.test(html),
    '发行版「启动/关闭」失败有 toast 提示（以前只回退按钮文字，观感是"点了没反应"）');

  async function runWslMapStopAsyncTests() {
    const disconnected = [];
    const logs = [];
    const toasts = [];
    const sbMap = {
      monitors: {
        main: { isConnected: true, portName: 'COM9' },
        x2: { isConnected: true, portName: 'COM9' },
        wsl: { isConnected: true, isWsl: true, portName: '/dev/ttyUSB0' },
        other: { isConnected: true, portName: 'COM17' },
        closed: { isConnected: false, portName: 'COM9' },
      },
      appendOutput: function(mid, type, text) { logs.push({ mid: mid, text: text }); },
      showToast: function(text) { toasts.push(text); },
      disconnectPort: async function(mid) {
        disconnected.push(mid);
        sbMap.monitors[mid].isConnected = false;
        sbMap.monitors[mid].portName = '';
      },
    };
    vm.createContext(sbMap);
    vm.runInContext(extractFunction('stopMonitoringForWslMap'), sbMap);
    await sbMap.stopMonitoringForWslMap('COM9');
    check(disconnected.sort().join(',') === 'main,x2',
      '映射前停监控：只停 COM9 上正在打开的分栏（main、x2），不碰其它端口');
    /* 用户 2026-11："串口监控窗口，不应该出现「取消映射：正在关闭 WSL 串口连接...」等这种提示信息"。
       监视窗口只放设备收发的东西；"为什么停了"改走弹窗。 */
    check(logs.length === 0,
      '★ 映射前停监控：监视窗口一行都不写（这种进度说明不该混进设备数据）');
    check(toasts.length === 1 && toasts[0].indexOf('COM9') !== -1,
      '映射前停监控：改用 toast 说明"为什么监控自己停了"');
    check(sbMap.monitors.wsl.isConnected === true,
      '映射前停监控：不误伤 WSL 分栏（它开的是 /dev/ttyUSB0，不是 Windows COM）');
    check(sbMap.monitors.other.isConnected === true,
      '映射前停监控：不误伤其它 COM 口');
    check(sbMap.monitors.closed.isConnected === false,
      '映射前停监控：本来就没打开的分栏不会被多断一次');
  }

  /* 取消映射那一侧同理：`toggleWslMapping` 里**不许**再往监视窗口写状态说明 */
  const toggleMapSrc = extractFunction('toggleWslMapping');
  check(!/appendOutput\(/.test(toggleMapSrc),
    '★ 取消映射：不往 WSL 监视窗口写「正在关闭 WSL 串口连接...」（反馈走 disconnectWslPort 的 toast）');
  check(!/appendOutput\(/.test(extractFunction('stopMonitoringForWslMap')),
    '★ 映射前停监控：函数体内不出现 appendOutput');

  /* ===== Node-RED 自动化发送 → 串口监视窗口（用户 2026-11："发送的指令也应该出现，
     除非关闭了消息回显"）===== */
  check(/function nfOnSent\(payload\)/.test(html),
    'Node-RED 发出的数据有统一入口 nfOnSent（不另起一套渲染）');
  check(/listen\('nodered-sent'/.test(html),
    '前端订阅宿主发出的 nodered-sent 事件');
  check(/function nfOnSent[\s\S]{0,1500}btnEcho[\s\S]{0,200}contains\('on'\)[\s\S]{0,200}return/.test(html),
    '消息回显关掉时 Node-RED 发送不写进监视窗口（判据就是手动发送那个按钮）');
  check(/appendOutput\(mid, 'send', printable \? text : 'HEX: ' \+ bytesToHex\(bytes\), \{ src: 'auto' \}\)/.test(html),
    'Node-RED 发送按 send 行落进输出区与日志中心，来源标 auto（不是 ui / ai）');

  const mainRsForNf = fs.readFileSync(path.join(root, 'src-tauri', 'src', 'main.rs'), 'utf8');
  check(/fn bridge_emit_sent[\s\S]{0,600}emit\(\s*"nodered-sent"/.test(mainRsForNf),
    '宿主把「自动化发了数据」收成一个出口 bridge_emit_sent（带 monitor + hex，不替前端决定文本/HEX）');
  check(/fn bridge_write[\s\S]{0,3000}bridge_emit_sent\(\s*app,\s*mid,\s*data\);[\s\S]{0,900}bridge_emit_sent\(\s*app,\s*mid,\s*data\);/.test(mainRsForNf),
    '桥写两条路（串口分栏 / WSL 分栏）都会通知前端 —— 少一处，WSL 上的自动化在监视窗口里就看不见');
  const loghubRsForNf = fs.readFileSync(path.join(root, 'src-tauri', 'src', 'mcp', 'loghub.rs'), 'utf8');
  check(/SRC_AUTO => "auto"/.test(loghubRsForNf) && /"auto" => SRC_AUTO/.test(loghubRsForNf),
    '日志来源 auto 双向可映射（写进去能读回来）');

  /* 行为断言：把真函数放进假沙箱跑一遍（源码正则证明不了"关掉回显就真的不写"） */
  (function nfSentBehaviour() {
    const sent = [];
    let echoOn = true;
    const ctx = {
      monitors: { main: { isConnected: true } },
      document: {
        getElementById: function () { return { classList: { contains: function () { return echoOn; } } }; }
      },
      hexToBytes: function (s) { return Array.from(Buffer.from(s, 'hex')); },
      decodeRaw: function (b) { return Buffer.from(b).toString('utf8'); },
      bytesToHex: function (b) {
        return Buffer.from(b).toString('hex').toUpperCase().match(/../g).join(' ');
      },
      appendOutput: function (mid, type, text, opts) { sent.push({ mid: mid, type: type, text: text, opts: opts }); }
    };
    vm.createContext(ctx);
    vm.runInContext(extractFunction('nfOnSent'), ctx);

    ctx.nfOnSent({ monitor: 'main', hex: '41540d0a' });
    check(sent.length === 1 && sent[0].type === 'send' && sent[0].opts && sent[0].opts.src === 'auto',
      'Node-RED 发送：回显开着时按 send 行写进监视窗口（来源 auto）');
    check(sent[0] && sent[0].text === 'AT\r\n', 'Node-RED 发送：文本帧原样显示（AT + CRLF）');

    sent.length = 0;
    echoOn = false;
    ctx.nfOnSent({ monitor: 'main', hex: '41540d0a' });
    check(sent.length === 0, 'Node-RED 发送：关掉消息回显后一行都不写');

    sent.length = 0;
    echoOn = true;
    ctx.nfOnSent({ monitor: 'main', hex: '000102' });
    check(sent[0] && sent[0].text === 'HEX: 00 01 02', 'Node-RED 发送：含控制字节的帧退回 HEX 显示（不吞成乱码）');
  })();

  /* ===== Node-RED 是一个**独立窗口**（2026-11 用户："它属于一个全局的界面，不可能跟着
     分栏一次存在"，同时要求"编辑流程的同时还能查看窗口数据情况"）=====
     旧形态是 `#nodeflow-pane` 覆盖层（absolute 盖在某个分栏的正文区上）：编辑器跟着分栏走、
     只能吃监视窗口那一块地方，而且搬 iframe 还会让编辑器整页重载。现在整段删掉了。 */
  check(!/id="nodeflow-pane"/.test(html),
    '★ 分栏里不再有 node-red 画布容器（编辑器是独立窗口，不该被绑到某个分栏上）');
  check(!/\.nf-frame\s*\{|\.nf-mask\s*\{/.test(html),
    '★ 覆盖层的 iframe/遮罩样式已删除（留着就会有人把它再挂回来）');
  /* 入口只有一个、且在**顶栏**（用户 2026-11："启动 icon 放在这个位置不合理，因为这个位置也会根据
     分栏而分栏"）。编辑器是全局的独立窗口，入口跟着分栏走就必然出现"每个分栏各一颗、各点各的"。 */
  check(/id="nodeRedBtn"[\s\S]{0,400}onclick="openNodeRed\(\)"/.test(html),
    '★ Node-RED 入口在顶栏（#nodeRedBtn → openNodeRed），不跟分栏走');
  check(/id="nodeRedBtn"[\s\S]{0,400}aria-label="Node-RED 自动化"/.test(html) &&
        /id="nodeRedBtn"[\s\S]{0,500}data-mcp-tip=/.test(html),
    '顶栏入口有 aria-label（控件名）与 data-mcp-tip（悬停说明，不用原生 title）');
  check(!/openNodeRed\(\)" aria-label="node-red 自动化"/.test(html) && !/ICONS\.nodeRed/.test(html),
    '★ 分栏工具栏里已经没有 node-red 图标（10-monitor.js / 80-wsl.js 都删干净了）');
  const openRedSrc = extractFunction('openNodeRed');
  /* 打开时**把停靠矩形一起传过去**：窗口一出生就落在正文区，不会先闪一个居中大窗口 */
  check(/invoke\(\s*'nodered_open_window',\s*\{\s*rect:\s*rect/.test(openRedSrc) &&
        /var rect = nfDockRect\(\)/.test(openRedSrc),
    '打开编辑器走宿主命令 nodered_open_window，并把停靠矩形传过去（窗口由 Rust 建，前端不自己开 webview）');
  check(/NF_OPENING/.test(openRedSrc),
    '打开编辑器有在途闸（启动 2–5 秒里连点不会拉起第二份侧车）');
  check(/showToast\('打开 Node-RED 失败: ' \+ msg/.test(openRedSrc),
    '打开失败把宿主的原始原因弹出来（缺 node.exe / 端口没起来 / 日志尾巴，别吞成一句"打开失败"）');

  check(/fn nodered_open_window/.test(mainRsForNf) && /\n\s+nodered_open_window,/.test(mainRsForNf),
    '宿主有 nodered_open_window 并已注册（前端才调得到）');
  check(/fn nodered_open_window[\s\S]{0,1600}get_webview_window\(NODERED_WINDOW_LABEL\)[\s\S]{0,1400}set_focus/.test(mainRsForNf),
    '★ 已经开着就只 show/hide + focus —— 绝不开第二个编辑器（两个编辑器改同一份 flows 会互相覆盖）');
  check(/"nodered-window\.json"/.test(mainRsForNf) && !/nodered_window_state_file[\s\S]{0,200}"window\.json"/.test(mainRsForNf),
    '编辑器窗口几何单独存 nodered-window.json（不跟主窗口的 window.json 抢）');
  check(/NODERED_WINDOW_LABEL\)[\s\S]{0,200}\.close\(\)/.test(mainRsForNf),
    '★ 关主窗口时一并关掉编辑器窗口（否则应用不退出，只剩一个没有主界面的空壳 + 已死的编辑器）');

  /* ===== 编辑器窗口的"框"要和主窗口是一套（用户 2026-11："这两个窗口的风格都不一样"）=====
     做法：窗口 `decorations(false)` + 加载仓库内的外壳页，标题栏尺寸/配色/按钮全部照抄主窗口
     `#globalBar` + `.win-ctrl-btn`。**两处数值必须一致** —— 所以这里直接对两侧的 CSS 取值做对账。 */
  const shellHtml = fs.readFileSync(path.join(root, 'src', 'node-red-window.html'), 'utf8');
  const shellJs = fs.readFileSync(path.join(root, 'src', 'js', '86-node-red-window.js'), 'utf8');
  const shellCss = fs.readFileSync(path.join(root, 'src', 'css', '05-node-red-window.css'), 'utf8');
  const mainCss = fs.readFileSync(path.join(root, 'src', 'css', '02-global.css'), 'utf8');
  const caps = JSON.parse(fs.readFileSync(path.join(root, 'src-tauri', 'capabilities', 'default.json'), 'utf8'));

  check(/WebviewUrl::App\("node-red-window\.html"/.test(mainRsForNf) && /\.decorations\(false\)/.test(mainRsForNf),
    '★ 编辑器窗口加载仓库内的外壳页并去掉系统边框（与主窗口同为 decorations:false + 自绘标题栏）');
  check(/fn nodered_url[\s\S]{0,600}NODERED_PORT/.test(mainRsForNf) && /\n\s+nodered_url,/.test(mainRsForNf),
    '外壳页要地址走 nodered_url（只读、不拉起侧车 —— 不能让"开个窗口"变成"起引擎"）');

  check(/class="nr-titlebar"/.test(shellHtml) && !/data-tauri-drag-region/.test(shellHtml) &&
        /startDragging\(\)/.test(shellJs),
    '★ 标题栏拖动由脚本接管（**不许用 data-tauri-drag-region**：它会让嵌入态的拖动变成在父窗口里挪子窗口，拖不出去）');
  check(/id="nrMin"[\s\S]{0,400}id="nrMax"[\s\S]{0,400}id="nrClose"/.test(shellHtml),
    '外壳页有三个窗口按钮（最小化 / 最大化 / 关闭）');
  check(/class="nr-frame"[\s\S]{0,200}clipboard-read/.test(shellHtml),
    '编辑器用 iframe 承载且带剪贴板权限（复制/粘贴节点要用）');
  check(/css\/01-theme\.css/.test(shellHtml) && /css\/05-node-red-window\.css/.test(shellHtml),
    '外壳页复用主窗口的 01-theme.css（换主题时标题栏跟着变），再叠自己的外壳样式');
  check(!/appendChild\(\s*f\b|insertBefore\(\s*f\b|appendChild\(\s*frame/.test(shellJs),
    '★ 外壳脚本绝不搬 iframe（reparent 会让编辑器整页重载，未部署的修改就丢了）');
  check(/nrInvoke\('nodered_url'\)/.test(shellJs) && /__TAURI__\.core\.invoke/.test(shellJs),
    '外壳脚本向宿主要编辑器地址（端口随机，写死不现实）');

  /* 两套框的数值必须对得上 —— 抄一份就该有对账，否则哪天主窗口改了按钮尺寸，这边悄悄漂 */
  check(/height:\s*36px/.test(shellCss) && /height:\s*36px/.test(mainCss),
    '标题栏高度两边一致（36px）');
  check(/\.win-ctrl-btn\s*\{[\s\S]{0,120}width:\s*46px;\s*height:\s*36px/.test(shellCss) &&
        /\.win-ctrl-btn\s*\{[\s\S]{0,120}width:\s*46px;\s*height:\s*36px/.test(mainCss),
    '窗口按钮尺寸两边一致（46×36）');
  check(/\.win-ctrl-btn\.close:hover\s*\{\s*background:\s*#e81123/.test(shellCss) &&
        /\.win-ctrl-btn\.close:hover\s*\{\s*background:\s*#e81123/.test(mainCss),
    '关闭按钮 hover 色两边一致（#e81123）');
  check((caps.windows || []).indexOf('nodered') >= 0,
    '★ capability 的 windows 必须包含 nodered（否则外壳页的窗口按钮被 ACL 拦掉，点了没反应）');

  /* ===== 嵌入 / 脱离（2026-11 用户的共存方式：默认贴进主窗口，拖出来就是独立窗口）=====
     实现要点：**同一个 WebView** 用 Win32 `SetParent` 挂进主窗口 —— 绝不重建页面/换 iframe，
     否则编辑器整页重载、未部署的流程就丢了（这是这套方案唯一站得住的理由）。 */
  check(/fn nodered_dock\b/.test(mainRsForNf) && /\n\s+nodered_dock,/.test(mainRsForNf) &&
        /fn nodered_dock_sync\b/.test(mainRsForNf) && /fn nodered_docked\b/.test(mainRsForNf),
    '★ 宿主提供 嵌入(nodered_dock) / 跟随(nodered_dock_sync) / 查询(nodered_docked) 三条命令');
  check(/SetParent\(/.test(mainRsForNf) && /MoveWindow\(/.test(mainRsForNf),
    '★ 嵌入走 Win32 SetParent + MoveWindow（父子窗口，同一个 WebView 不重载）');
  check(/EnumWindows/.test(mainRsForNf) && /nodered_hwnd_of/.test(mainRsForNf) &&
        /the underlying handle is not available|EnumWindows 枚举本进程/.test(mainRsForNf),
    '★ 句柄不能只靠 WebviewWindow::hwnd()（实测返回 handle is not available）—— 必须枚举顶层窗口兜底');
  check(/NODERED_HWND/.test(mainRsForNf) && /cached != 0/.test(mainRsForNf),
    '★ 嵌入后是子窗口、EnumWindows 再也找不到它 —— 脱离必须用记住的 HWND');
  check(/fn nodered_persist_geometry[\s\S]{0,400}if NODERED_DOCKED\.load\(Ordering::SeqCst\) \{\s*return;\s*\}/.test(mainRsForNf),
    '★ 嵌入态不写窗口几何（子窗口的 outer_position 是相对父窗口的 0,116，写进文件下次就开在左上角）');
  check(/NODERED_RECT/.test(mainRsForNf) && /if !changed \{\s*return Ok\(true\)/.test(mainRsForNf),
    '嵌入矩形没变就不重复 MoveWindow（前端 250ms 报一次，重复移动会抖）');

  const nfJs = fs.readFileSync(path.join(root, 'src', 'js', '85-nodeflow.js'), 'utf8');
  /* 点图标时**不能无条件停靠**（用户 2026-11 报的：浮动窗口缩小后再点图标，被拽回分栏、
     看起来像"新开了一个停靠窗口"）。宿主返回 shouldDock，只有 true 才贴。 */
  check(/shouldDock/.test(nfJs) && /nodered_ensure_on_screen/.test(mainRsForNf) &&
        /"shouldDock": NODERED_DOCKED\.load\(Ordering::SeqCst\)/.test(mainRsForNf),
    '★ 已开着的编辑器：嵌入态才重贴，浮动态只抬到前面（点图标不许把它拽回分栏）');
  /* 开关语义（用户 2026-11）：点开 → 按钮背景用主题色；**再点一次是隐藏窗口**（不是关闭，草稿留着） */
  check(/\.add-btn\.icon-btn\.active/.test(mainCss) && /function nfSetNodeRedBtn/.test(nfJs) &&
        /nfSetNodeRedBtn\(state === 'open'\)/.test(nfJs) && /classList\.toggle\('active', !!on\)/.test(nfJs),
    '★ 顶栏按钮打开后高亮（既有 .add-btn.icon-btn.active 主题色）、收起/关掉后熄灭');
  check(/fn nodered_open_window[\s\S]{0,1600}let _ = win\.hide\(\);/.test(mainRsForNf) &&
        /"state": "hidden"/.test(mainRsForNf) && /fn nodered_window_state/.test(mainRsForNf),
    '★ 再点一次是 hide（编辑器状态保留），另有 nodered_window_state 给按钮校正初始高亮');
  check(/'nodered-state'/.test(nfJs) && /emit\("nodered-state", "closed"\)/.test(mainRsForNf),
    '开 / 隐藏 / 被关掉都会发 nodered-state，按钮状态不会漂');
  check(/fn nodered_ensure_on_screen/.test(mainRsForNf) && /rect_on_screen/.test(mainRsForNf),
    '浮动窗口被缩到很小/挪出屏幕时，点图标要先把它拉回可见区域（否则 set_focus 等于没反应）');
  /* 停靠态**只能拖上边沿改高度**（用户 2026-11："停靠时，支持上边沿上下拖动"）。
     2026-11-25 用户复测又报了"脱离之后再停靠回来，上下拖动就失效" —— 所以热区与状态必须
     与窗口样式无关，只跟着 `body.docked` 与宿主命令走。
     落地方式（第三版，前两版的教训都写在 main.rs 的注释里）：
       页面顶部 6px 热区量 `screenY` 的绝对位移 → `nodered_resize_height` → 宿主 MoveWindow；
       **不走原生 NC 缩放**：嵌入态是 SetParent 子窗口，手柄抓不稳；而且留着 WS_THICKFRAME 时
       顶部 6px 就是 NC 边框，页面里的热区永远收不到 mousedown（两版都栽在这）。 */
  check(/static NODERED_USER_H/.test(mainRsForNf) && /static NODERED_EDGE_AT/.test(mainRsForNf),
    '★ 宿主记"用户拖出来的高度"与"正在拖的边缘时刻"');
  check(/id="nrTopEdge"/.test(shellHtml) && /body\.docked \.nr-topedge \{ display: block; \}/.test(shellCss) &&
        /cursor: ns-resize/.test(shellCss),
    '★ 嵌入态顶部 6px 热区（ns-resize）；独立态不渲染（系统边框本来就能拖）');
  check(/function nrBindTopEdge/.test(shellJs) && /setPointerCapture/.test(shellJs) &&
        /startH \+ \(startY - e\.screenY\)/.test(shellJs) && /nrInvoke\('nodered_resize_height'/.test(shellJs),
    '★ 热区按 screenY 的**绝对位移**算高度（窗口自己在变高，用 clientY 会抖成自激），再让宿主落位');
  check(/body\.nr-topedge-drag/.test(shellCss) && /classList\.add\('nr-topedge-drag'\)/.test(shellJs),
    '拖动期间整页保持 ns-resize（光标移出 6px 带也不闪回箭头）');
  check(/fn nodered_resize_height/.test(mainRsForNf) && /\n\s+nodered_resize_height,/.test(mainRsForNf),
    '★ 宿主有 nodered_resize_height 并已注册（页面热区才调得到）');
  /* 2026-11-25 实机定位到的真根因：wry 给"无边框窗口"盖了一层 `TAURI_DRAG_RESIZE_BORDERS`
     子窗口来模拟缩放边框，它**盖在客户区顶部**，把页面里那条 6px 热区整个吞掉 ——
     所以只有"停靠时还留着 WS_THICKFRAME 的那一次"能被系统原生缩放接住，一旦脱离再停靠
     （样式被正确摘掉）就变成死区。修法：停靠时 `set_resizable(false)` 关掉覆盖层，脱离再还回去。 */
  check(/let _ = ed\.set_resizable\(false\);/.test(mainRsForNf) &&
        /TAURI_DRAG_RESIZE/.test(mainRsForNf) &&
        /let _ = ed\.set_resizable\(true\);/.test(mainRsForNf),
    '★ 停靠时关掉 wry 的缩放边框覆盖层、脱离时还回去（否则它吃掉上边沿热区，拖动"失效"）');
  check(/SetWindowLongW\(ed_hwnd, GWL_STYLE, st & !\(WS_THICKFRAME as i32\)[\s\S]{0,800}SWP_FRAMECHANGED/.test(mainRsForNf),
    '摘掉 WS_THICKFRAME 后必须 SWP_FRAMECHANGED 重算非客户区（否则顶部留 1px 死区，热区够不到窗口顶）');
  /* 2026-11-25 第二轮：用户报"只能放下拖动，不能往上拖动"。两处都要守：
     ① 上限必须按**正文区满矩形**（NODERED_BODY）算 —— 拿 `NODERED_RECT`（贴完后已被写成缩过的高度）
        当基准，max 就等于当前高度，于是只能越拖越矮；
     ② 页面量的是**客户区**高度，MoveWindow 要窗口高度，差一圈 9px 边框 —— 不补就会
        "往上拖 120 只长 111、往下拖 120 掉 129"。 */
  check(/static NODERED_BODY/.test(mainRsForNf) &&
        /fn nodered_resize_height[\s\S]{0,1600}NODERED_BODY\.lock/.test(mainRsForNf),
    '★ 上边沿的基准是"正文区满矩形"（NODERED_BODY），不是当前窗口矩形 —— 否则只能拖矮、不能拖高');
  check(/let frame = NODERED_FRAME_H\.load\(Ordering::SeqCst\)\.max\(0\)/.test(mainRsForNf) &&
        /\(height \* s\)\.round\(\) as i32 \+ frame/.test(mainRsForNf),
    '页面报的是客户区高度，落位前要补上边框（否则每拖一次就是 9px 的"拖不准"）');
  check(/fn nodered_resize_height[\s\S]{0,3000}let ny = y \+ full_h - phys;[\s\S]{0,400}MoveWindow\(hwnd, x, ny, w, phys/.test(mainRsForNf),
    '★ 按用户高度落位：底边固定（ny = y + full_h - phys）、宽度不变 —— 左右仍然拖不动');
  check(/NODERED_USER_H\.store\(phys/.test(mainRsForNf) && /phys\.clamp\(min_h, max_h\)/.test(mainRsForNf) &&
        /120\.0 \* s/.test(mainRsForNf),
    '高度有上下限（≥120 CSS px、≤正文区满高），并写进 NODERED_USER_H 让 250ms 同步一直按它落位');
  check(/tauri::WindowEvent::Resized\(_\) => \{[\s\S]{0,900}NODERED_USER_H\.store\(sz\.height/.test(mainRsForNf),
    '★ 嵌入窗口的 Resized 里记下用户改出来的高度（和自己贴的矩形差 ≤8px 视为自己改的）');
  check(/let user_h = NODERED_USER_H\.load\(Ordering::SeqCst\);[\s\S]{0,400}y = y \+ h - hh;/.test(mainRsForNf),
    '同步落位时套用用户高度：底边固定、x/宽度按正文区重算（所以左右拖不动）');
  check(/if edge_at != 0 && now_ms\(\)\.saturating_sub\(edge_at\) < 250/.test(mainRsForNf),
    '★ 用户正在拖边缘的 250ms 内不动窗口（否则和拖动抢）');
  check(/if force\.unwrap_or\(false\) \{[\s\S]{0,160}NODERED_USER_H\.store\(0/.test(mainRsForNf),
    '显式停靠/点图标打开 → 清掉手动高度，恢复铺满');
  /* 拖拽缩放主窗口时**一律不贴窗**（用户 2026-11："拖动窗口宽度时程序会闪烁" ——
     分栏工具栏在宽度阈值处换行、正文区顶边跟着跳，边拖边贴就是上下弹）。松手后由同步贴一次。 */
  check(/static NODERED_MAIN_RESIZE_AT/.test(mainRsForNf) &&
        /last != 0 && now_ms\(\)\.saturating_sub\(last\) < 150/.test(mainRsForNf) &&
        /tauri::WindowEvent::Resized\(_\) => \{[\s\S]{0,700}NODERED_MAIN_RESIZE_AT\.store/.test(mainRsForNf),
    '★ 主窗口拖拽缩放期间不贴窗（150ms 闸），松手后才落位 —— 否则编辑器会被拽着上下弹（闪烁）');
  check(/function nfDockRect\(\)[\s\S]{0,2200}width: Math\.round\(right - left\), height: NF_MAX_H/.test(nfJs) &&
        /maxH: NF_MAX_H/.test(nfJs) && !/unionChanged/.test(nfJs),
    '★ nfDockRect 每次都给完整正文区并把满高告诉宿主（maxH）；不做"没变就不发"的前端优化');
  check(/nfDockToPane\(true\)/.test(nfJs) && /invoke\('nodered_dock', \{ rect: rect/.test(nfJs),
    '★ 打开编辑器后默认**贴进当前分栏**（不再一上来就弹独立窗口）');
  check(/document\.querySelectorAll\('\.mon-body'\)/.test(nfJs) && /getBoundingClientRect/.test(nfJs) &&
        /var left = Infinity, top = Infinity, right = -Infinity, bottom = -Infinity/.test(nfJs),
    '★ 嵌入区域 = **所有可见分栏正文区的并集**（用户 2026-11："编辑器被分栏了，不应该分栏的"—— 只贴第一个分栏会被切开）');
  check(/nodered_dock_sync/.test(nfJs) && /setInterval\(nfSyncDock, 250\)/.test(nfJs),
    '拖动窗口 / 拉分栏时嵌入窗口跟着走（250ms 同步一次）');
  check(/body\.docked/.test(shellCss) && /nr-dockbtn/.test(shellCss),
    '嵌入态外壳页收成细拖条（隐藏窗口按钮，露出「脱离」）');
  check(/id="nrUndock"/.test(shellHtml) && /nrUndock\(\)/.test(shellJs),
    '外壳页有「脱离」按钮（脱离成独立窗口，编辑器不重载）');
  check(/startDragging\(\)/.test(shellJs) && /nrBindDragOut/.test(shellJs),
    '★ 嵌入时拖标题条 = 先脱离再原生拖动（用户说的"支持拖动独立成窗口"）');

  /* ===== 反向：脱离之后**拖回主窗口**就归位（用户 2026-11："脱离之后也要拖动回归程序"）===== */
  check(/fn nodered_request_dock_if_over_app/.test(mainRsForNf) &&
        /emit_to\("main", "nodered-dock-request"/.test(mainRsForNf),
    '★ 浮动窗口被拖回主窗口范围 → 发事件让前端把分栏矩形报过来重新贴进去');
  check(/NODERED_WAS_OUTSIDE/.test(mainRsForNf) &&
        /if !NODERED_WAS_OUTSIDE\.load\(Ordering::SeqCst\)[\s\S]{0,80}return;/.test(mainRsForNf),
    '★ 必须"先离开过主窗口"才允许自动归位（否则刚拖出来中心还在主窗口里，会被立刻吸回去）');
  check(/NODERED_MOVE_GEN/.test(mainRsForNf) && /from_millis\(600\)/.test(mainRsForNf),
    '拖停 600ms 才判断归位（原生拖动会连续发 Moved，拖动中就贴会很突兀）');
  check(/nodered-dock-request/.test(nfJs) && /nfDockToPane\(true\);[\s\S]{0,60}nfStartDockSync\(\)/.test(nfJs),
    '主窗口收到停靠请求就重新贴进当前分栏');
  /* 拖回来时的"可停靠"蒙版（用户 2026-11："拖回程序时主程序的位置应该有相应的蒙版提示可以停靠"） */
  check(/nodered-drag-hover/.test(mainRsForNf) && /fn nodered_update_hover_hint/.test(mainRsForNf),
    '★ 拖动中宿主把"悬停在主窗口上方"的状态发给主窗口（nodered-drag-hover）');
  check(/nodered-drag-hover/.test(nfJs) && /nfShowDockHint/.test(nfJs) && /nfDockHint/.test(nfJs),
    '★ 主窗口收到就画出停靠蒙版（虚线框 + 提示文字）');
  check(/'pointer-events:none'/.test(nfJs) && /'align-items:flex-start'/.test(nfJs),
    '蒙版不吃鼠标事件（pointer-events:none），文字贴顶部（居中会被浮动的编辑器挡住）');
  check(!/dashed/.test(nfJs.split('function nfDockHintEl')[1] || ''),
    '★ 蒙版不画虚线边框（用户 2026-11：虚线完全是多余的）—— 只留淡色蒙版 + 一行字');
  check(/GetAsyncKeyState/.test(mainRsForNf) && /while waited < 12000 && nodered_left_button_down\(\)/.test(mainRsForNf),
    '★ 归位必须等到**松手**（鼠标还按着只亮蒙版、不抢窗口 —— 拖动中被"拽"进去很突兀）');
  /* 嵌入态必须能关掉编辑器（用户 2026-11："停靠显示时，无法关闭窗口"—— 那时窗口按钮整组隐藏了） */
  check(/id="nrCloseInline"/.test(shellHtml) && /byId\('nrCloseInline'\)\.addEventListener/.test(shellJs) &&
        /body\.docked #nrCloseInline/.test(shellCss),
    '★ 嵌入态有「✕」关闭按钮（独立态用系统窗口按钮，嵌入态必须有等价入口）');
  check(/tauri::WindowEvent::Destroyed =>[\s\S]{0,400}NODERED_DOCKED\.store\(false/.test(mainRsForNf),
    '★ 编辑器窗口销毁要复位嵌入状态（否则同步循环会一直去贴一个不存在的窗口）');
  check(/id="nrDock"/.test(shellHtml) && /nrDock\(\)/.test(shellJs) && /body\.docked #nrDock/.test(shellCss),
    '独立态有「停靠」按钮（与"拖回去"等价；嵌入态隐藏）');
  /* 实测踩到的：`on_window_event` 是**应用级**的，CloseRequested 分支原先没按 label 过滤 ——
     关编辑器窗口会把串口 / 侧车 / MCP 端点全拆掉，主窗口却还开着（变成空壳）。
     这条守"退出清理只认 main"。 */
  const appCloseHandler = (mainRsForNf.match(/tauri::WindowEvent::CloseRequested \{ \.\. \} => \{[\s\S]{0,600}/) || [''])[0];
  check(/if window\.label\(\) != "main"[\s\S]{0,40}return;/.test(appCloseHandler),
    '★ 只有主窗口关闭才执行退出清理（关编辑器窗口不许把串口/侧车/MCP 一起拆掉）');

  /* ===== Node-RED 在 WSL 分栏上也要能用（2026-11 用户报：WSL 端口映射界面的串口监控里
     点自动化图标 → 界面变成主界面；而且 WSL 分栏在编辑器的「端口」下拉里根本选不到） =====
     两件事的根因不同：前端是 `openNodeFlow` 无条件显示 paneContainer；后端是桥只认
     本进程的 readers 表（WSL 的会话在 WslSerialState，读写两头都没接）。 */
  check(/fn bridge_write[\s\S]{0,3000}WslSerialState/.test(mainRsForNf),
    '桥写认 WSL 分栏：readers 里没有就去 WslSerialState 会话表（否则 WSL 上的 serial txd 必然失败）');
  check(/fn read_wsl_serial[\s\S]{0,2000}bridge_push_rx\(\s*&monitor_id/.test(mainRsForNf),
    'WSL 的读把同一块字节复制进桥队列（唯一产出点就是这次轮询；不复制则 serial rxd 永远收不到）');
  check(/fn bridge_list_monitors[\s\S]{0,1800}WslSerialState/.test(mainRsForNf),
    '「端口」下拉列出 WSL 分栏（否则画布开在 WSL 页面上、却选不到那个端口）');
  check(/fn bridge_command[\s\S]{0,700}session\.cmd\.lock/.test(mainRsForNf),
    'WSL 会话命令串行化：前端轮询与 Node-RED 写入并发时不会互相取走对方的回执');
  check(/fn wsl_session_write[\s\S]{0,700}\{"cmd":"write"/.test(mainRsForNf),
    'WSL 写入只有一份实现（前端「发送」与桥共用 wsl_session_write，别各写一套）');
  check(/function restoreMonitorPane[\s\S]{0,1400}getWslMonitorIds\(\)\.forEach\(function\(wmid\)\s*\{\s*snapshotWslSettings\(wmid\);/.test(html)
        && !/function restoreMonitorPane[\s\S]{0,1400}stopReading\(wmid\)/.test(html),
    '回主界面时不再停掉 WSL 的读（桥的接收队列挂在这一跳上，停了后台自动化就静默断流）');

  /* 行为断言：假沙箱里跑真函数 —— 源码正则证明不了"连点两下只发一次 IPC" */
  async function runNodeRedOpenTests() {
    const calls = [];
    const toasts = [];
    const pending = [];
    const ctx = {
      /* openNodeRed 现在会先算停靠矩形（一起传给宿主），沙箱里给个固定矩形即可 */
      nfDockRect: function () { return { x: 0, y: 116, width: 1115, height: 743 }; },
      NF_MAX_H: 743,
      invoke: function (cmd) {
        calls.push(cmd);
        return new Promise(function (res, rej) { pending.push({ res: res, rej: rej }); });
      },
      showToast: function (msg, type) { toasts.push({ msg: msg, type: type }); },
      console: { error: function () {}, warn: function () {} },
      NF_OPENING: false,
      NF_LAST_ERROR: ''
    };
    vm.createContext(ctx);
    vm.runInContext(extractFunction('openNodeRed'), ctx);

    ctx.openNodeRed();
    check(calls.length === 1 && calls[0] === 'nodered_open_window',
      '打开编辑器：走宿主命令 nodered_open_window');
    ctx.openNodeRed();
    check(calls.length === 1,
      '★ 打开编辑器：启动期间连点只发一次 IPC（不会拉起第二份侧车/第二个编辑器）');

    pending[0].res();
    await new Promise(function (r) { setTimeout(r, 0); });
    check(ctx.NF_OPENING === false, '打开编辑器：成功后解除在途闸（下次还能点）');

    toasts.length = 0;
    ctx.openNodeRed();
    pending[1].rej(new Error('缺少 node.exe：找过 D:\\seahi\\resources\\node-red'));
    await new Promise(function (r) { setTimeout(r, 0); });
    check(toasts.length === 1 && toasts[0].type === 'error' &&
          toasts[0].msg.indexOf('缺少 node.exe') >= 0,
      '打开编辑器失败：把宿主的原始原因原样弹出来（不吞成一句"打开失败"）');
    check(ctx.NF_OPENING === false, '打开编辑器失败后同样解除在途闸（否则这一辈子都点不动）');
  }

  /* ===== 自动更新：无匹配安装包 → 定时重试 → 补包后恢复（PR #26 审核补充） ===== */
  async function runUpdateCheckTests() {
    const calls = [];
    const toasts = [];
    let queued = [];
    let held = null;
    const btn = { textContent: '', title: '', style: {}, _cls: new Set() };
    btn.classList = {
      add: function (c) { btn._cls.add(c); },
      remove: function (c) { btn._cls.delete(c); },
      contains: function (c) { return btn._cls.has(c); }
    };
    const ctx = {
      _updateInfo: null,
      _updateChecking: false,
      invoke: function (cmd, args) {
        calls.push({ cmd: cmd, args: args });
        if (cmd === 'check_update') {
          if (held) {
            const v = held.value;
            return new Promise(function (res) { held.res = function () { res(v); }; });
          }
          return Promise.resolve(queued.length ? queued.shift() : { has_update: false });
        }
        if (cmd === 'download_update') {
          return Promise.resolve('C:\\Temp\\seahi-serial-update\\Seahi-Serial-Setup-0.6.3-x64.exe');
        }
        return Promise.resolve();
      },
      document: { getElementById: function (id) { return id === 'updateBtn' ? btn : null; } },
      showToast: function (msg, type) { toasts.push({ msg: msg, type: type }); },
      reportError: function () {},
      console: { warn: function () {} }
    };
    vm.createContext(ctx);
    vm.runInContext([
      extractFunction('checkForUpdate'),
      extractFunction('downloadAndInstallUpdate')
    ].join('\n'), ctx);

    // ① 发现新版本但没有匹配架构的包：按钮明确说明，且不直接去下载
    queued = [
      { has_update: true, latest_version: 'v0.6.3', arch: 'x64', download_url: '' },
      { has_update: true, latest_version: 'v0.6.3', arch: 'x64',
        download_url: 'https://example.com/Seahi-Serial-Setup-0.6.3-x64.exe', sha256: null, size: 1 }
    ];
    await ctx.checkForUpdate();
    check(btn.textContent === '新版本 v0.6.3 · 无匹配安装包' &&
          btn.classList.contains('disabled') && btn.style.display === 'inline-flex',
      '更新按钮：无当前架构安装包时显示「无匹配安装包」并禁用样式，不再点了没反应');
    check(/x64/.test(btn.title) && /官网下载/.test(btn.title),
      '更新按钮：无匹配安装包时说明里写清当前架构与手动下载去处');
    check(calls.length === 1 && calls[0].cmd === 'check_update',
      '更新检查：无匹配安装包时没有去下载');

    await ctx.downloadAndInstallUpdate();
    check(toasts.length === 1 && toasts[0].type === 'info' && /当前架构暂无可用更新包/.test(toasts[0].msg),
      '更新按钮：点了无匹配安装包时只提示走官网下载，不发起 download_update');
    check(!calls.some(function (c) { return c.cmd === 'download_update'; }),
      '更新下载：无 download_url 时绝不调用 download_update');

    // ② 无匹配状态不能把后续轮询卡死：下一次检查必须再问；补包后按钮自动恢复
    await ctx.checkForUpdate();
    check(calls.filter(function (c) { return c.cmd === 'check_update'; }).length === 2,
      '★ 更新检查：无匹配安装包后下一次轮询仍会重新 check_update（否则补包后到重启前一直恢复不了）');
    check(btn.textContent === '更新 v0.6.3' && !btn.classList.contains('disabled'),
      '更新检查：补上匹配安装包后按钮恢复为「更新 v0.6.3」并撤掉禁用样式');

    // ③ 已经拿到可下载包 → 保持原行为：后续轮询不再重复打 GitHub API
    await ctx.checkForUpdate();
    check(calls.filter(function (c) { return c.cmd === 'check_update'; }).length === 2,
      '更新检查：已拿到可下载的更新后，后续轮询仍不重复请求');

    // ④ 恢复后的按钮能真正下载并安装
    await ctx.downloadAndInstallUpdate();
    check(calls.filter(function (c) { return c.cmd === 'download_update'; }).length === 1 &&
          calls.filter(function (c) { return c.cmd === 'install_update'; }).length === 1,
      '更新下载：按钮恢复后依次调用 download_update 与 install_update');

    // ⑤ 聚焦 / 定时器可能连着触发：一次检查未回来时不能并发再发一个
    ctx._updateInfo = null;
    held = { value: { has_update: false } };
    const beforeHeld = calls.filter(function (c) { return c.cmd === 'check_update'; }).length;
    const p1 = ctx.checkForUpdate();
    const p2 = ctx.checkForUpdate();
    check(calls.filter(function (c) { return c.cmd === 'check_update'; }).length === beforeHeld + 1,
      '更新检查：上一次请求还没回来时，聚焦/定时器再次触发不会并发再发 check_update');
    const h = held;
    h.res();
    held = null;
    await p1;
    await p2;
    check(ctx._updateChecking === false, '更新检查：请求结束后解除在途闸（下一次仍能检查）');

    check(html.includes("setInterval(checkForUpdate, 3 * 60 * 1000)") &&
          html.includes("addEventListener('focus', function () { checkForUpdate(); })") &&
          /if \(!document\.hidden\) checkForUpdate\(\);/.test(html),
      '更新检查：3 分钟轮询 + 窗口聚焦 / 恢复显示时立即检查（不用等下一轮定时）');
  }

  /* ===== 端口框里的名字怎么摆（2026-11 用户报「WSL 分栏端口号向右对齐」）=====
     根因：WSL 那边绕过 `setPortLabel()` 直接写 `.sel-text` 的 textContent ——
     `name-truncated`（就是那条 `text-align:right`）留在元素上、`data-full-name` 还是旧名字。
     两条断言各守一半：一条守"只从这一个入口改"，一条守"被绕过了也能自愈"。 */
  const wslPortsSrc = extractFunction('refreshWslMonPorts');
  const wslMonInitSrc = extractFunction('initWslMonitor');
  check(!/sel-text'\)\.textContent/.test(wslPortsSrc) && /setPortLabel\(wmid/.test(wslPortsSrc),
    'WSL 端口名只走 setPortLabel（直写 .sel-text 会留下右对齐的 name-truncated 与过期全名）');
  check(/watchPortLabel\(wmid\)/.test(wslMonInitSrc),
    'WSL 监视器也监听端口框宽度变化（否则只在刷新列表那次量过，之后对齐就停在错的状态）');

  (function portLabelBehaviour() {
    function makeEl(text, fullName, width) {
      const el = {
        _text: text,
        _attrs: fullName == null ? {} : { 'data-full-name': fullName },
        _cls: new Set(fullName == null ? [] : ['name-truncated']),
        clientWidth: width,
        getAttribute: function (k) { return this._attrs[k] == null ? null : this._attrs[k]; },
        setAttribute: function (k, v) { this._attrs[k] = String(v); },
        classList: {
          add: function (c) { el._cls.add(c); },
          remove: function (c) { el._cls.delete(c); },
          contains: function (c) { return el._cls.has(c); }
        }
      };
      Object.defineProperty(el, 'textContent', {
        get: function () { return this._text; },
        set: function (v) { this._text = String(v); }
      });
      Object.defineProperty(el, 'scrollWidth', {
        // 近似：每字符 7px。二分找后缀那段逻辑只需要"能否放下"的单调性
        get: function () { return this._text.length * 7; }
      });
      return el;
    }
    const ctx = { '\u2026': '\u2026' };
    vm.createContext(ctx);
    vm.runInContext(extractFunction('fitPortLabel'), ctx);

    // ① 放得下：外部刚写进来的新名字不许被缓存里的旧名字顶掉，右对齐也得撤掉
    let el = makeEl('/dev/ttyUSB0', '无可用端口', 200);
    const sel = { querySelector: function () { return el; } };
    ctx.fitPortLabel(sel);
    check(el.textContent === '/dev/ttyUSB0', '端口框：外部写入的新名字不会被 data-full-name 的旧值顶掉');
    check(!el.classList.contains('name-truncated'), '端口框：名字放得下时撤掉 name-truncated（不再右对齐）');
    check(el.getAttribute('data-full-name') === '/dev/ttyUSB0', '端口框：自愈后缓存同步成真正显示的名字');

    // ② 放不下：仍然要按"保留尾部 + 省略号"截断，并靠右（串口号在末尾，靠右才对得上）
    el = makeEl('/dev/ttyUSB0', '/dev/ttyUSB0', 60);
    ctx.fitPortLabel({ querySelector: function () { return el; } });
    check(el.textContent.charAt(0) === '\u2026' && el.textContent.indexOf('0') >= 0,
      '端口框：名字放不下时保留尾部（…ttyUSB0），不是从中间截');
    check(el.classList.contains('name-truncated'), '端口框：真截断时才加 name-truncated（靠尾显示）');

    // ③ setPortLabel 必须先把全名摆上再量：否则自愈判定会把"旧文字"当成真名写回去
    (function setPortLabelOrder() {
      const el = makeEl('无可用端口', null, 400);
      const sel = { querySelector: function () { return el; } };
      const doc = { getElementById: function (id) { return id === 'wsl-portSelect' ? sel : null; } };
      const c2 = { document: doc };
      vm.createContext(c2);
      vm.runInContext([extractFunction('fitPortLabel'), extractFunction('setPortLabel')].join('\n'), c2);
      c2.setPortLabel('wsl', '/dev/ttyS0');
      check(el.textContent === '/dev/ttyS0', '端口框：setPortLabel 之后显示的是新名字（不是初始化时的占位符）');
      check(el.getAttribute('data-full-name') === '/dev/ttyS0', '端口框：setPortLabel 的时候缓存也换成新名字');
    })();
  })();

  runQcmdLoopAsyncTests().then(runWslMapStopAsyncTests).then(runNodeRedOpenTests).then(runUpdateCheckTests).then(function () {
    console.log(`\n结果: ${pass} passed, ${fail} failed` + (skippedDsl ? `（另有 ${skippedDsl} 条 DSL 用例跳过：等回话/期望/重试/跳转已停用）` : ''));
    process.exit(fail ? 1 : 0);
  }, function (e) {
    console.error('异步断言段（循环发送真状态机）崩了：', e);
    process.exit(1);
  });
})();
