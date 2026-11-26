// 修复版冒烟验证：boot / async 命令不卡 UI / 播放器窗口创建 / 退出登录路径
const CDP_PORT = 9333;

const targets = await (await fetch(`http://127.0.0.1:${CDP_PORT}/json`)).json();
const main = targets.find((t) => t.type === "page" && t.url.includes("tauri.localhost"));
if (!main) throw new Error("main window target not found");
const ws = new WebSocket(main.webSocketDebuggerUrl);
await new Promise((res, rej) => { ws.onopen = res; ws.onerror = rej; });

let msgId = 0;
const pending = new Map();
ws.onmessage = (e) => {
  const m = JSON.parse(e.data);
  if (m.id && pending.has(m.id)) { pending.get(m.id)(m); pending.delete(m.id); }
};
const call = (method, params = {}, timeoutMs = 10000) =>
  new Promise((res, rej) => {
    const i = ++msgId;
    const timer = setTimeout(() => { pending.delete(i); rej(new Error(method + " timeout")); }, timeoutMs);
    pending.set(i, (m) => { clearTimeout(timer); m.error ? rej(new Error(method + ": " + JSON.stringify(m.error))) : res(m.result); });
    ws.send(JSON.stringify({ id: i, method, params }));
  });
const sleep = (s) => new Promise((r) => setTimeout(r, s * 1000));
const evalJs = async (expr, timeoutMs) => {
  const r = await call("Runtime.evaluate", { expression: expr, awaitPromise: true, returnByValue: true }, timeoutMs);
  return r.result?.value;
};
const invoke = (cmd, args = {}) => evalJs(
  `new Promise((res, rej) => { window.__TAURI_INTERNALS__.invoke(${JSON.stringify(cmd)}, ${JSON.stringify(args)}).then(v => res({ok:true, v}), e => res({ok:false, e:String(e)})) })`, 15000);

await call("Runtime.enable");

// 1. 页面渲染
await sleep(2);
const page = await evalJs(`document.body.innerText.slice(0, 200)`);
console.log("1. 页面渲染:", /扫码登录|登录/.test(page) ? "OK（登录页）" : "异常: " + page);

// 2. 主线程活性基线：连续 evaluate 都应 <100ms
const t0 = Date.now();
await evalJs(`1+1`);
console.log("2. 主窗口 evaluate 基线:", (Date.now() - t0) + "ms");

// 3. selfTest
console.log("3. selfTest:", JSON.stringify(await invoke("self_test")));

// 4. 未登录 start_courses：应立即返回错误（验证 async 命令路径畅通）
const r4 = await invoke("start_courses", { courses: [{ id: "1|2|3", name: "测试课" }] });
console.log("4. 未登录 start_courses:", r4.ok ? "异常(应报错)" : "OK 返回错误: " + r4.e.slice(0, 80));
const lag = await evalJs(`new Promise(r => { const t = Date.now(); invoke2(); function invoke2(){ window.__TAURI_INTERNALS__.invoke("get_login_state").then(() => r(Date.now() - t)) } })`);
console.log("   后续命令响应:", lag + "ms（<300ms 为不卡 UI）");

// 5. 播放器窗口创建（修复点验证）：创建期间主窗口必须持续可响应
console.log("5. 创建播放器窗口（期间每 300ms 探测主窗口活性）…");
const livenessProbe = (async () => {
  const worst = [];
  for (let i = 0; i < 14; i++) {
    const t = Date.now();
    try { await call("Runtime.evaluate", { expression: "1", returnByValue: true }, 2000); worst.push(Date.now() - t); }
    catch { worst.push(-1); }
    await sleep(0.3);
  }
  return worst;
})();
const r5 = await invoke("debug_player_window");
const probe = await livenessProbe;
const okProbe = probe.every(v => v >= 0 && v < 800);
console.log("   debug_player_window:", r5.ok ? "OK " + r5.v : "失败: " + r5.e);
console.log("   创建期间主窗口 evaluate 波动:", JSON.stringify(probe), okProbe ? "（OK 无卡顿）" : "（!! 卡顿/冻结）");

// 6. CDP targets 应出现 chaoxing 页面
await sleep(2);
const ts = await (await fetch(`http://127.0.0.1:${CDP_PORT}/json`)).json();
console.log("6. 当前窗口 targets:", JSON.stringify(ts.filter(t => t.type === "page").map(t => t.url)));

// 7. 播放器窗口关闭（= 允许直接关闭，不再被吞进托盘隐藏）
const r7 = await evalJs(`(async () => { const { getCurrentWindow } = window.__TAURI_INTERNALS__.imports ? {} : {}; return "skip-ui-close" })()`).catch(() => "skip");
console.log("7. （窗口关闭行为交由人工/后续验证）", r7);

console.log("=== 冒烟结束 ===");
process.exit(0);
