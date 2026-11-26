// 心跳诊断脚本：用已有 cookies 重放"满时长心跳"，观察服务器真实响应。
// 用途：排查 FuckXuexitongPro "服务器未判定通过" 问题（isPassed 类型 / rt / 重试语义）。
// 用法: node scripts/diag-heartbeat.mjs <cookies.txt 或 cookies.json> [maxChapters]
// 注意：会对找到的第一个未完成视频任务点发送 playingTime=duration 的真实上报。
import fs from "node:fs";
import crypto from "node:crypto";

const cookiesPath = process.argv[2];
const maxChapters = Number(process.argv[3] || 8);
if (!cookiesPath) {
  console.error("usage: node diag-heartbeat.mjs <cookies.txt|cookies.json> [maxChapters]");
  process.exit(1);
}

// ---- 载入 cookies（兼容 k=v; 单行 txt 与 FuckXuexitongPro cookies.json 数组）----
let cookiePairs = [];
const raw = fs.readFileSync(cookiesPath, "utf8").trim();
if (raw.startsWith("[")) {
  for (const c of JSON.parse(raw)) cookiePairs.push([c.name, c.value]);
} else {
  for (const part of raw.split(";")) {
    const i = part.indexOf("=");
    if (i > 0) cookiePairs.push([part.slice(0, i).trim(), part.slice(i + 1).trim()]);
  }
}
const cookieHeader = cookiePairs.map(([k, v]) => `${k}=${v}`).join("; ");
const getCookie = (name) => cookiePairs.find(([k]) => k === name)?.[1];
const uid = getCookie("_uid") || getCookie("UID");
const fid = getCookie("fid") || "1024";
console.log(`uid=${uid} fid=${fid} cookies=${cookiePairs.length}`);
if (!uid) { console.error(" cookies 里没有 _uid/UID，会话无效"); process.exit(1); }

// ---- 常量 ----
const UA = "Mozilla/5.0 (Windows NT 10.0; Win64; x64) AppleWebKit/537.36 (KHTML, like Gecko) Chrome/118.0.0.0 Safari/537.36";
const VIDEO_REFERER = "https://mooc1.chaoxing.com/ananas/modules/video/index.html?v=2025-0725-1842";
const SALT = "d_yHJ!$pdA~5";
const sleep = (s) => new Promise((r) => setTimeout(r, s * 1000));
const md5 = (s) => crypto.createHash("md5").update(s, "utf8").digest("hex");
const enc = (clazz, uid_, jobid, objid, pt, dur) =>
  md5(`[${clazz}][${uid_}][${jobid}][${objid}][${pt * 1000}][${SALT}][${dur * 1000}][0_${dur}]`);
const baseHeaders = {
  "User-Agent": UA,
  Cookie: cookieHeader,
  // 注意：不带 sec-ch-ua 系列头 —— 实测带上会被学习通反爬"静默降级"
  // （课程列表返回空、心跳 200 但 isPassed 恒为 false）
};

async function req(url, { method = "GET", headers = {} } = {}) {
  const merged = { ...baseHeaders, ...headers };
  if (process.env.DIAG_DEBUG) console.log(`  [req ${url.slice(0, 60)}] headers=${JSON.stringify(merged)}`);
  const r = await fetch(url, { method, headers: merged, redirect: "follow" });
  const text = await r.text();
  return { status: r.status, text };
}
const trunc = (s, n = 400) => {
  s = s.replace(/\s+/g, " ").trim();
  return s.length > n ? s.slice(0, n) + `…(len ${s.length})` : s;
};

// ---- 1. 课程列表（POST HTML；主列表 + 文件夹）----
// 注意：Referer 不带 ?moocDomain= 查询串 —— 实测带查询串会被服务器
// "静默降级"（返回空课程列表），这正是 Python 注释里"接口抽风"的机理
const INTERACTION_REFERER = "https://mooc2-ans.chaoxing.com/mooc2-ans/visit/interaction";
async function fetchCourseList(folderId) {
  const r = await req("https://mooc2-ans.chaoxing.com/mooc2-ans/visit/courselistdata", {
    method: "POST",
    headers: {
      "Content-Type": "application/x-www-form-urlencoded",
      Referer: INTERACTION_REFERER,
    },
    body: `courseType=1&courseFolderId=${folderId}&query=&superstarClass=0`,
  });
  // 课程卡片 class 可能带额外类名（如 class="course special"），
  // 用前瞻正则按 <div class="course 开头切块，块内解析字段。
  // 字段解析与属性顺序无关：先取整个 <input> 标签再从中抽 value
  // 兜底：req() 偶发拿到空片段（服务器按指纹降级），换裸 fetch 重取
  let html = r.text;
  if (!html.includes('class="courseId"')) {
    const bare = await fetch("https://mooc2-ans.chaoxing.com/mooc2-ans/visit/courselistdata", {
      method: "POST",
      headers: {
        "User-Agent": UA,
        Cookie: cookieHeader,
        "Content-Type": "application/x-www-form-urlencoded",
        Referer: "https://mooc2-ans.chaoxing.com/mooc2-ans/visit/interaction",
      },
      body: `courseType=1&courseFolderId=${folderId}&query=&superstarClass=0`,
    });
    html = await bare.text();
    console.log(`  [兜底裸fetch] len=${html.length} chunks=${html.split(/<div class="course(?=[\s"])/).length - 1}`);
  }
  const courses = [];
  const chunks = html.split(/<div class="course(?=[\s"])/).slice(1);
  for (const chunk of chunks) {
    const inputTag = (cls) =>
      chunk.match(new RegExp(`<input[^>]*class="${cls}"[^>]*>`))?.[0] || "";
    const courseId = inputTag("courseId").match(/value="(\d+)"/)?.[1];
    const clazzId = inputTag("clazzId").match(/value="(\d+)"/)?.[1];
    const cpi = chunk.match(/cpi=(\d+)&/)?.[1];
    const nameSpan = chunk.match(/<span[^>]*class="course-name"[^>]*>/)?.[0] || "";
    const name = nameSpan.match(/title="([^"]*)"/)?.[1] || "";
    if (courseId && clazzId && cpi) courses.push({ courseId, clazzId, cpi, name: name || "" });
  }
  return courses;
}

const courses = [];
// "接口抽风"实测：courselistdata 首次请求可能返回空片段，重试即可拿到
let mainList = null;
for (let attempt = 1; attempt <= 4 && !(mainList && mainList.length); attempt++) {
  if (attempt > 1) await sleep(1);
  mainList = await fetchCourseList(0);
  console.log(`主列表尝试 ${attempt}: ${mainList.length} 门课`);
}
courses.push(...(mainList || []));
const interResp = await req("https://mooc2-ans.chaoxing.com/mooc2-ans/visit/interaction");
const folderIds = [...new Set([...interResp.text.matchAll(/fileid="(\d+)"/g)].map((m) => m[1]))];
console.log(`主列表课程: ${courses.length}，文件夹: ${folderIds.length}`);
for (const fid2 of folderIds) {
  const list = await fetchCourseList(fid2);
  console.log(`  文件夹 ${fid2}: ${list.length} 门课`);
  courses.push(...list);
}
// 去重（courseId+clazzId）
const seen = new Set();
const uniq = courses.filter((c) => {
  const k = c.courseId + "|" + c.clazzId;
  if (seen.has(k)) return false;
  seen.add(k);
  return true;
});
console.log(`去重后课程数: ${uniq.length}`);
if (!uniq.length) {
  const title = interResp.text.match(/<title>([^<]*)<\/title>/)?.[1] || "(无 title)";
  console.log("课程列表为空 / 会话可能已失效，interaction 页面 title:", title);
  process.exit(1);
}

// ---- 2. 逐课程找未完成的视频任务点 ----
outer: for (const course of courses) {
  console.log(`\n== 课程: ${course.name} (${course.courseId}) ==`);
  const pointResp = await req(
    `https://mooc2-ans.chaoxing.com/mooc2-ans/mycourse/studentcourse?courseid=${course.courseId}&clazzid=${course.clazzId}&cpi=${course.cpi}&ut=s`
  );
  const pointIds = [...new Set([...pointResp.text.matchAll(/id="cur(\d{1,20})"/g)].map((m) => m[1]))];
  console.log(` 章节数: ${pointIds.length}`);
  let scanned = 0;
  for (const kid of pointIds) {
    if (scanned >= maxChapters) break;
    await sleep(0.4);
    let job = null;
    for (let num = 0; num < 7 && !job; num++) {
      const cardResp = await req(
        `https://mooc1.chaoxing.com/mooc-ans/knowledge/cards?clazzid=${course.clazzId}&courseid=${course.courseId}&knowledgeid=${kid}&ut=s&cpi=${course.cpi}&v=2025-0424-1038-3&mooc2=1&num=${num}`
      );
      if (cardResp.text.includes("章节未开放")) break;
      const stripped = cardResp.text.replace(/\s+/g, "");
      const m = stripped.match(/mArg=\{(.*?)\};/);
      if (!m) continue;
      let data;
      try { data = JSON.parse("{" + m[1] + "}"); } catch { continue; }
      for (const att of data.attachments || []) {
        if (att.isPassed) continue;
        if (att.type !== "video") continue;
        const otherinfo = (att.otherInfo || "").split("&")[0];
        job = {
          knowledgeid: kid,
          jobid: String(att.jobid ?? ""),
          objectid: String(att.objectId ?? ""),
          name: att.property?.name || "(未命名)",
          otherinfo: att.otherInfo || "",
          rt: String(att.property?.rt ?? ""),
          attDuration: String(att.attDuration ?? ""),
          attDurationEnc: String(att.attDurationEnc ?? ""),
          faceEnc: String(att.videoFaceCaptureEnc ?? ""),
          playTimeMs: Number(att.playTime || 0),
          reportInterval: Number(data.defaults?.reportTimeInterval || 60),
          defaults: {
            ktoken: data.defaults?.ktoken || "",
            knowledgeid: data.defaults?.knowledgeid || kid,
          },
        };
        // 首个视频任务：dump 原始 mArg 全文，检查被忽略的字段
        if (!global.__dumped) {
          global.__dumped = true;
          fs.writeFileSync("D:/Code/diag_marg.json", JSON.stringify({ defaults: data.defaults, att }, null, 1));
          console.log("  ==== mArg 已写入 D:/Code/diag_marg.json ====");
        }
        break;
      }
    }
    if (!job) continue;
    scanned++;
    console.log(` \n--> 视频任务: ${job.name} | jobid=${job.jobid} objectid=${job.objectid} rt=${job.rt || "(空)"}`);

    // ananas 元数据
    const st = await req(
      `https://mooc1.chaoxing.com/ananas/status/${job.objectid}?k=${fid}&flag=normal`,
      { headers: { Referer: VIDEO_REFERER } }
    );
    let info;
    try { info = JSON.parse(st.text); } catch { console.log("  ananas 非 JSON:", trunc(st.text, 200)); continue; }
    if (info.status !== "success") { console.log("  ananas status:", info.status); continue; }
    const duration = Number(info.duration);
    const dtoken = info.dtoken;
    console.log(`  时长: ${duration}s dtoken=${dtoken}`);

    const buildUrl = (pt, isdrag, rt) => {
      const p = new URLSearchParams({
        clazzId: course.clazzId,
        playingTime: String(pt),
        duration: String(duration),
        clipTime: `0_${duration}`,
        objectId: job.objectid,
        otherInfo: job.otherinfo.split("&")[0], // Python 形状：截断首个 &（全量会被 403）
        courseId: course.courseId,
        jobid: job.jobid,
        userid: uid,
        isdrag: String(isdrag),
        view: "pc",
        enc: enc(course.clazzId, uid, job.jobid, job.objectid, pt, duration),
        dtype: "Video",
        rt,
        _t: String(Date.now()),
      });
      if (job.faceEnc) p.set("videoFaceCaptureEnc", job.faceEnc);
      if (job.attDuration) p.set("attDuration", job.attDuration);
      if (job.attDurationEnc) p.set("attDurationEnc", job.attDurationEnc);
      return `https://mooc1.chaoxing.com/mooc-ans/multimedia/log/a/${course.cpi}/${dtoken}?${p.toString()}`;
    };

    // 新协议验证：开局上报 → 按服务器间隔推进 → 片尾判定 → 失败整段重放
    const SPEED = 1; // 1x 验证墙钟记账理论
    const INTERVAL = job.reportInterval || 60;
    const startPos = Math.min(Math.floor((job.playTimeMs || 0) / 1000), duration);
    const replayStart = startPos >= duration ? 0 : startPos;
    let playTime = startPos;
    let passed = false;
    let lastLog = -(INTERVAL + 1); // 保证开局立即上报（注册播放会话）

    for (let replay = 0; replay <= 2 && !passed; replay++) {
      if (replay > 0) {
        console.log(`  ↻ 第 ${replay}/2 次完整重放（5 秒后）…`);
        await sleep(5);
        playTime = replayStart;
        lastLog = -(INTERVAL + 1);
      }
      for (let tick = 0; tick < 4000 && !passed; tick++) {
        await sleep(1);
        if (playTime - lastLog >= INTERVAL || playTime >= duration) {
          const r = await req(buildUrl(Math.floor(playTime), 3, job.rt || "0.9"), {
            headers: { Referer: VIDEO_REFERER },
          });
          let j = null;
          try { j = JSON.parse(r.text); } catch {}
          console.log(
            `  [心跳 pt=${Math.floor(playTime)}] HTTP ${r.status} → ${trunc(r.text, 200)}`
          );
          if (j && (j.isPassed === true || j.isPassed === 1)) {
            passed = true;
            break;
          }
          lastLog = playTime;
        }
        playTime = Math.min(playTime + SPEED, duration);
        if (playTime >= duration && lastLog === playTime) break; // 已上报到片尾
      }
      if (!passed) {
        const r = await req(buildUrl(duration, 3, job.rt || "0.9"), {
          headers: { Referer: VIDEO_REFERER },
        });
        let j = null;
        try { j = JSON.parse(r.text); } catch {}
        console.log(`  [片尾补报 pt=${duration}] HTTP ${r.status} → ${trunc(r.text, 200)}`);
        if (j && (j.isPassed === true || j.isPassed === 1)) {
          passed = true;
          break;
        }
      }
    }
    console.log(passed ? "  ✅ 服务器判定通过！" : "  ❌ 重放仍未判定通过");
    if (passed) continue outer;
  }
}
console.log("\n诊断结束");
