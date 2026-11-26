// 真实播放器心跳捕获：注入 cookie → 打开课程学习页 → 找到播放器 frame →
// 自动播放 → 用 CDP Network 域抓取真实心跳请求。
// 用法: node scripts/capture-player.mjs <cookies.json> [捕获秒数]
import fs from "node:fs";

const cookiesPath = process.argv[2] || process.env.APPDATA + "/com.declanhe.fuckxuexitongpro/cookies.json";
const captureSec = Number(process.argv[3] || 180);
const CDP_PORT = 9225;
const COURSE = { courseId: "267548714", clazzid: "155990363", cpi: "588682856" };
const CHAPTER_KID = "1254975357"; // 导论.mp4 所在知识点

const cs = JSON.parse(fs.readFileSync(cookiesPath, "utf8"));

const targets = await (await fetch(`http://127.0.0.1:${CDP_PORT}/json`)).json();
const page = targets.find((t) => t.type === "page");
if (!page) throw new Error("no page target");

const ws = new WebSocket(page.webSocketDebuggerUrl);
await new Promise((res, rej) => { ws.onopen = res; ws.onerror = rej; });
let msgId = 0;
const pending = new Map();
const events = [];
ws.onmessage = (e) => {
  const m = JSON.parse(e.data);
  if (m.id && pending.has(m.id)) { pending.get(m.id)(m); pending.delete(m.id); }
  else if (m.method) events.push(m);
};
const call = (method, params = {}, sessionId) =>
  new Promise((res, rej) => {
    const i = ++msgId;
    pending.set(i, (m) => (m.error ? rej(new Error(method + ": " + JSON.stringify(m.error))) : res(m.result)));
    ws.send(JSON.stringify({ id: i, method, params, ...(sessionId ? { sessionId } : {}) }));
  });
const sleep = (s) => new Promise((r) => setTimeout(r, s * 1000));

await call("Page.enable");
await call("Network.enable");
await call("Runtime.enable");

// 注入会话 cookie
for (const c of cs) {
  await call("Network.setCookie", {
    name: c.name,
    value: c.value,
    domain: c.host_only ? new URL("https://" + c.domain).host : "." + c.domain,
    path: c.path || "/",
    secure: !!c.secure,
  });
}
console.log(`cookies injected: ${cs.length}`);

// 打开课程真实入口（中间页会跳转到学习页）
const entry = `https://mooc1.chaoxing.com/visit/stucoursemiddle?courseid=${COURSE.courseId}&clazzid=${COURSE.clazzid}&cpi=${COURSE.cpi}&ismooc2=1&v=2`;
await call("Page.navigate", { url: entry });
await sleep(14);

// 帧树
const tree = await call("Page.getFrameTree");
const frames = [];
(function walk(n) {
  if (n.frame) frames.push(n.frame);
  (n.childFrames || []).forEach(walk);
})(tree.frameTree);
console.log("frames:");
frames.forEach((f) => console.log("  ", f.url.slice(0, 130)));

// 找播放器 frame（ananas/modules/video）
const playerFrame = frames.find((f) => f.url.includes("ananas/modules/video"));
console.log(playerFrame ? "player frame FOUND: " + playerFrame.url.slice(0, 160) : "player frame NOT found");

// 收集心跳请求（主会话 + 子 frame 的事件都进 events）
let captureEnd = Date.now() + captureSec * 1000;
if (playerFrame) {
  // 在播放器 frame 里点播放/设置静音倍速
  // 需要该 frame 的 executionContext：监听 executionContextCreated
  const ctxPromise = new Promise((resolve) => {
    const check = () => {
      const ev = events.find(
        (m) => m.method === "Runtime.executionContextCreated" && m.params.context.auxData?.frameId === playerFrame.frameId
      );
      if (ev) resolve(ev.params.context);
      else setTimeout(check, 300);
    };
    check();
  });
  const ctx = await ctxPromise;
  console.log("player context acquired");
  const ev2 = async (expr) =>
    (await call("Runtime.evaluate", { expression: expr, contextId: ctx.id, awaitPromise: true, returnByValue: true })).result?.value;
  const state = await ev2(
    `(function(){const v=document.querySelector('video');return {hasVideo:!!v,paused:v?v.paused:null,src:(v?v.src:'').slice(0,80)}})()`
  );
  console.log("player state:", JSON.stringify(state));
  if (state && state.hasVideo) {
    await ev2(`(function(){const v=document.querySelector('video');v.muted=true;try{v.playbackRate=1.0}catch(e){}const p=v.play();if(p)p.catch(()=>{});return 'play called'})()`);
    console.log("play() called");
  }
}

// 捕获心跳请求
const heartbeats = [];
const deadline = Date.now() + captureSec * 1000;
while (Date.now() < deadline) {
  await sleep(2);
  for (const m of events.splice(0)) {
    if (m.method === "Network.requestWillBeSent") {
      const u = m.params.request.url;
      if (u.includes("multimedia/log/a") || u.includes("studentstudyAjax")) {
        heartbeats.push(u);
        console.log("♥ " + u.slice(0, 400));
      }
    }
  }
}
fs.writeFileSync("D:/Code/captured_heartbeats.json", JSON.stringify(heartbeats, null, 1));
console.log(`captured ${heartbeats.length} heartbeat requests → D:/Code/captured_heartbeats.json`);
process.exit(0);
