// 真实播放器心跳捕获 v2：上下文感知（可跨 iframe 执行 JS）
import fs from "node:fs";

const cookiesPath = process.env.APPDATA + "/com.declanhe.fuckxuexitongpro/cookies.json";
const CDP_PORT = 9225;
const KID = "1254975357"; // 导论.mp4 章节
const CAPTURE_SEC = 300;

const cs = JSON.parse(fs.readFileSync(cookiesPath, "utf8"));
const targets = await (await fetch(`http://127.0.0.1:${CDP_PORT}/json`)).json();
const page = targets.find((t) => t.type === "page");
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
const call = (method, params = {}) =>
  new Promise((res, rej) => {
    const i = ++msgId;
    pending.set(i, (m) => (m.error ? rej(new Error(method + ": " + JSON.stringify(m.error))) : res(m.result)));
    ws.send(JSON.stringify({ id: i, method, params }));
  });
const sleep = (s) => new Promise((r) => setTimeout(r, s * 1000));

await call("Runtime.enable");
await call("Page.enable");
await call("Network.enable");

// 帧 → 上下文 映射
const frameContexts = new Map(); // frameId -> contextId
for (const m of events.splice(0)) {
  if (m.method === "Runtime.executionContextCreated") {
    const c = m.params.context;
    if (c.auxData?.frameId) frameContexts.set(c.auxData.frameId, c.id);
  }
}
function contexts() {
  for (const m of events.splice(0)) {
    if (m.method === "Runtime.executionContextCreated") {
      const c = m.params.context;
      if (c.auxData?.frameId) frameContexts.set(c.auxData.frameId, c.id);
    }
  }
  return frameContexts;
}
async function frameTree() {
  const tree = await call("Page.getFrameTree");
  const frames = [];
  (function walk(n) { if (n.frame) frames.push(n.frame); (n.childFrames || []).forEach(walk); })(tree.frameTree);
  return frames;
}
async function evalInFrame(frameId, expr) {
  contexts();
  const ctxId = frameContexts.get(frameId);
  if (!ctxId) throw new Error("no context for frame " + frameId);
  const r = await call("Runtime.evaluate", { expression: expr, contextId: ctxId, returnByValue: true, awaitPromise: false });
  return r.result?.value;
}

// 若不在 stu 页则重新导航+注入 cookie
let frames = await frameTree();
if (!frames.some((f) => f.url.includes("/mycourse/stu"))) {
  for (const c of cs) {
    await call("Network.setCookie", {
      name: c.name, value: c.value,
      domain: c.host_only ? new URL("https://" + c.domain).host : "." + c.domain,
      path: c.path || "/", secure: !!c.secure,
    });
  }
  await call("Page.navigate", {
    url: `https://mooc1.chaoxing.com/visit/stucoursemiddle?courseid=267548714&clazzid=155990363&cpi=588682856&ismooc2=1&v=2`,
  });
  await sleep(14);
  frames = await frameTree();
}

// 找 studentcourse 帧
const stuFrame = frames.find((f) => f.url.includes("studentcourse"));
if (!stuFrame) throw new Error("studentcourse frame not found");
console.log("studentcourse frame ok");

// 点击导论章节
const clicked = await evalInFrame(
  stuFrame.id,
  `(function(){const d=document.querySelector('#cur${KID}');if(!d)return 'no-div';const c=d.querySelector('a,span.clicktitle')||d;c.click();return 'clicked';})()`
);
console.log("click:", clicked);
await sleep(10);

// 找内容帧（knowledge/cards / 播放器）
frames = await frameTree();
const playerFrame = frames.find((f) => f.url.includes("ananas/modules/video"));
const cardsFrame = frames.find((f) => f.url.includes("knowledge/cards"));
console.log("player frame:", playerFrame ? playerFrame.url.slice(0, 140) : "(未加载)");
console.log("cards frame:", cardsFrame ? cardsFrame.url.slice(0, 100) : "(未加载)");

// 若播放器未自动加载，再等几秒并重查
if (!playerFrame) { await sleep(10); frames = await frameTree(); }

const pf = frames.find((f) => f.url.includes("ananas/modules/video"));
if (!pf) {
  console.log("frames now:"); frames.forEach((f) => console.log("  ", f.url.slice(0, 140)));
  console.log("player frame 未出现 — 手动检查");
} else {
  console.log("player frame FOUND");
  const st = await evalInFrame(pf.id, `(function(){const v=document.querySelector('video');return {hasVideo:!!v,paused:v?String(v.paused):null,rate:v?String(v.playbackRate):null,src:v?(v.src||v.currentSrc||'').slice(0,80):''}})()`);
  console.log("player state:", JSON.stringify(st));
  await evalInFrame(pf.id, `(function(){const v=document.querySelector('video');if(!v)return 'no-video';v.muted=true;try{v.playbackRate=1.0}catch(e){}const p=v.play();if(p&&p.catch)p.catch(()=>{});return 'playing'})()`);
  console.log("play() called — 开始捕获心跳…");
}

// 捕获心跳
const heartbeats = [];
const deadline = Date.now() + CAPTURE_SEC * 1000;
while (Date.now() < deadline) {
  await sleep(2);
  for (const m of events.splice(0)) {
    if (m.method === "Network.requestWillBeSent") {
      const u = m.params.request.url;
      if (u.includes("multimedia/log/a") || u.includes("studentstudyAjax")) {
        heartbeats.push(u);
        console.log("♥ " + u.slice(0, 500));
        fs.writeFileSync("D:/Code/captured_heartbeats.json", JSON.stringify(heartbeats, null, 1));
      }
    }
  }
}
console.log(`captured ${heartbeats.length} → D:/Code/captured_heartbeats.json`);
process.exit(0);
