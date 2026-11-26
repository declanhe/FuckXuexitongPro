// 捕获真实播放器心跳直至片尾，记录最终判定响应
import fs from "node:fs";

const CDP_PORT = 9225;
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

await call("Network.enable");
await call("Page.enable");

const reqIds = new Map(); // requestId -> playingTime
let lastPT = -1;
const deadline = Date.now() + 16 * 60 * 1000;
let finalBody = null;

while (Date.now() < deadline) {
  await sleep(3);
  for (const m of events.splice(0)) {
    if (m.method === "Network.requestWillBeSent" && m.params.request.url.includes("multimedia/log/a")) {
      const u = new URL(m.params.request.url);
      const pt = Number(u.searchParams.get("playingTime"));
      reqIds.set(m.params.requestId, pt);
      console.log(`♥ pt=${pt} isdrag=${u.searchParams.get("isdrag")}`);
      lastPT = pt;
    }
    if (m.method === "Network.responseReceived" && reqIds.has(m.params.requestId)) {
      const pt = reqIds.get(m.params.requestId);
      const status = m.params.response.status;
      console.log(`  ↩ pt=${pt} resp status=${status}`);
    }
  }
  // 视频播完（或接近）→ 抓最后几个响应体后退出
  if (lastPT >= 1066) {
    await sleep(6);
    for (const [rid, pt] of [...reqIds.entries()].slice(-4)) {
      try {
        const body = await call("Network.getResponseBody", { requestId: rid });
        console.log(`★ 响应体 pt=${pt}: ${body.body.slice(0, 200)} (base64=${body.base64Encoded})`);
        finalBody = body.body;
      } catch (e) { console.log(`★ pt=${pt} 响应体已失效: ${e.message.slice(0, 80)}`); }
    }
    break;
  }
}
fs.writeFileSync("D:/Code/captured_final.json", JSON.stringify({ lastPT, finalBody, heartbeats: [...reqIds.entries()] }, null, 1));
console.log("done, lastPT=", lastPT, " finalBody=", finalBody);
process.exit(0);
