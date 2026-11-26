// 复现"点击开始刷课后界面卡死"：驱动主窗口 UI 点开始，观察 IPC 是否永不返回
const CDP_PORT = 9333;

const targets = await (await fetch(`http://127.0.0.1:${CDP_PORT}/json`)).json();
const main = targets.find((t) => t.type === "page" && t.url.includes("tauri.localhost"));
if (!main) throw new Error("main window target not found: " + JSON.stringify(targets.map(t => t.url)));
const ws = new WebSocket(main.webSocketDebuggerUrl);
await new Promise((res, rej) => { ws.onopen = res; ws.onerror = rej; });

let msgId = 0;
const pending = new Map();
ws.onmessage = (e) => {
  const m = JSON.parse(e.data);
  if (m.id && pending.has(m.id)) { pending.get(m.id)(m); pending.delete(m.id); }
};
const call = (method, params = {}, timeoutMs = 8000) =>
  new Promise((res, rej) => {
    const i = ++msgId;
    const timer = setTimeout(() => { pending.delete(i); rej(new Error(method + " timeout")); }, timeoutMs);
    pending.set(i, (m) => { clearTimeout(timer); m.error ? rej(new Error(method + ": " + JSON.stringify(m.error))) : res(m.result); });
    ws.send(JSON.stringify({ id: i, method, params }));
  });
const sleep = (s) => new Promise((r) => setTimeout(r, s * 1000));

const evalJs = async (expr) => {
  const r = await call("Runtime.evaluate", { expression: expr, awaitPromise: true, returnByValue: true });
  return r.result?.value;
};

await call("Runtime.enable");

// 1. 登录态 / 页面状态
const phase = await evalJs(`document.body.innerText.slice(0, 300)`);
console.log("=== 页面内容 ===\n" + phase);

// 2. 等课程列表出现（可能需要点刷新）
let loaded = false;
for (let i = 0; i < 10; i++) {
  const has = await evalJs(`!!document.querySelector(".course-item")`);
  if (has) { loaded = true; break; }
  await evalJs(`document.querySelector(".btn-ghost")?.click()`).catch(() => {});
  await sleep(2);
}
console.log("课程列表出现:", loaded);
if (!loaded) { console.log("无课程可测（可能登录失效），退出"); process.exit(0); }

const names = await evalJs(`[...document.querySelectorAll(".course-name")].map(e => e.textContent.trim()).slice(0, 5)`);
console.log("课程:", JSON.stringify(names));

// 3. 勾选第一门课 + 点开始
await evalJs(`document.querySelector(".course-item input[type=checkbox]")?.click()`);
await sleep(0.3);
console.log("=== 点击开始刷课 ===");
const clickErr = await evalJs(`(document.querySelector(".start-btn")||{}).click(); "clicked"`);
console.log("click:", clickErr);

// 4. 观察主线程/IPC 是否卡死：每秒探测 evaluate 响应 + invoke 是否返回
for (let i = 1; i <= 12; i++) {
  const t0 = Date.now();
  try {
    const state = await call("Runtime.evaluate", {
      expression: `JSON.stringify({hasRunCard: !!document.querySelector(".run-card"), hasQueue: document.body.innerText.includes("排队"), dialog: !!document.querySelector(".app-dialog, [class*=dialog]") && document.body.innerText.slice(0,80)})`,
      returnByValue: true,
    }, 4000);
    console.log(`t+${i}s  evaluate ${Date.now() - t0}ms  state=${JSON.stringify(state.result?.value)}`);
  } catch (e) {
    console.log(`t+${i}s  evaluate 失败/超时: ${e.message}`);
  }
  // 看是否出现播放器窗口 target
  try {
    const ts = await (await fetch(`http://127.0.0.1:${CDP_PORT}/json`)).json();
    const urls = ts.filter(t => t.type === "page").map(t => t.url);
    if (!urls.every(u => u.includes("tauri.localhost")) || urls.length !== 1)
      console.log(`t+${i}s  targets:`, JSON.stringify(urls));
  } catch {}
  await sleep(1);
}

// 5. 检查 invoke 是否永不返回（直接调一个轻命令）
try {
  const r = await call("Runtime.evaluate", {
    expression: `window.__ping = new Promise((res) => { try { window.__TAURI_INTERNALS__.invoke("get_login_state").then(res, res); } catch (e) { res("no-tauri: " + e.message); } }); "started"`,
    returnByValue: true,
  }, 4000);
  console.log("invoke 发起:", r.result?.value);
  const got = await call("Runtime.evaluate", {
    expression: `Promise.race([window.__ping.then(v => JSON.stringify(v)), new Promise(r => setTimeout(() => r("INVOKE 超时（3s 无响应）"), 3000))])`,
    awaitPromise: true, returnByValue: true,
  }, 5000);
  console.log("invoke 结果:", got.result?.value);
} catch (e) {
  console.log("invoke 探测失败:", e.message);
}
console.log("=== 复现结束 ===");
process.exit(0);
