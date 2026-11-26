// 心跳形状对照探测：复现 runner.rs 当前形状的首个心跳，观察服务器原始响应
// 用法: node scripts/probe-heartbeat.mjs <cookies.json>
import fs from "node:fs";
import crypto from "node:crypto";

const cookiesPath = process.argv[2];
if (!cookiesPath) { console.error("usage: node probe-heartbeat.mjs <cookies.json>"); process.exit(1); }

const raw = fs.readFileSync(cookiesPath, "utf8").trim();
const cookiePairs = JSON.parse(raw).map((c) => [c.name, c.value]);
const cookieHeader = cookiePairs.map(([k, v]) => `${k}=${v}`).join("; ");
const getCookie = (n) => cookiePairs.find(([k]) => k === n)?.[1];
const uid = getCookie("_uid") || getCookie("UID");
const fid = getCookie("fid") || "1024";
console.log(`uid=${uid} fid=${fid}`);
if (!uid) { console.error("cookie 无效"); process.exit(1); }

const UA = "Mozilla/5.0 (Windows NT 10.0; Win64; x64) AppleWebKit/537.36 (KHTML, like Gecko) Chrome/118.0.0.0 Safari/537.36";
const VIDEO_REFERER = "https://mooc1.chaoxing.com/ananas/modules/video/index.html?v=2025-0725-1842";
const SALT = "d_yHJ!$pdA~5";
const sleep = (s) => new Promise((r) => setTimeout(r, s * 1000));
const md5 = (s) => crypto.createHash("md5").update(s, "utf8").digest("hex");
const enc = (clazz, u, jobid, objid, pt, dur) =>
  md5(`[${clazz}][${u}][${jobid}][${objid}][${pt * 1000}][${SALT}][${dur * 1000}][0_${dur}]`);
const trunc = (s, n = 300) => { s = s.replace(/\s+/g, " ").trim(); return s.length > n ? s.slice(0, n) + `…(len ${s.length})` : s; };

const SEC_CH_UA = {
  "sec-ch-ua": '"Chromium";v="118", "Google Chrome";v="118", "Not=A?Brand";v="99"',
  "sec-ch-ua-mobile": "?0",
  "sec-ch-ua-platform": '"Windows"',
};

async function req(url, headers = {}) {
  const r = await fetch(url, {
    headers: { "User-Agent": UA, Cookie: cookieHeader, ...headers },
    redirect: "follow",
  });
  const text = await r.text();
  return { status: r.status, text };
}

// ---- 找第一门课的第一个未完成视频任务 ----
const list = async (folderId) => {
  const p = await fetch("https://mooc2-ans.chaoxing.com/mooc2-ans/visit/courselistdata", {
    method: "POST",
    headers: { "User-Agent": UA, Cookie: cookieHeader, "Content-Type": "application/x-www-form-urlencoded", Referer: "https://mooc2-ans.chaoxing.com/mooc2-ans/visit/interaction" },
    body: `courseType=1&courseFolderId=${folderId}&query=&superstarClass=0`,
  });
  const html = await p.text();
  const courses = [];
  for (const chunk of html.split(/<div class="course(?=[\s"])/).slice(1)) {
    const inputTag = (cls) => chunk.match(new RegExp(`<input[^>]*class="${cls}"[^>]*>`))?.[0] || "";
    const courseId = inputTag("courseId").match(/value="(\d+)"/)?.[1];
    const clazzId = inputTag("clazzId").match(/value="(\d+)"/)?.[1];
    const cpi = chunk.match(/cpi=(\d+)&/)?.[1];
    const name = chunk.match(/<span[^>]*class="course-name"[^>]*>/)?.[0]?.match(/title="([^"]*)"/)?.[1] || "";
    if (courseId && clazzId && cpi) courses.push({ courseId, clazzId, cpi, name });
  }
  return courses;
};
let courses = [];
for (let a = 1; a <= 3 && !courses.length; a++) { if (a > 1) await sleep(1); courses = await list(0); }
console.log(`课程: ${courses.length}`);
if (!courses.length) process.exit(1);

outer: for (const course of courses) {
  console.log(`\n== ${course.name} ==`);
  const pr = await req(`https://mooc2-ans.chaoxing.com/mooc2-ans/mycourse/studentcourse?courseid=${course.courseId}&clazzid=${course.clazzId}&cpi=${course.cpi}&ut=s`);
  const pointIds = [...new Set([...pr.text.matchAll(/id="cur(\d{1,20})"/g)].map((m) => m[1]))];
  for (const kid of pointIds) {
    await sleep(0.4);
    let job = null;
    for (let num = 0; num < 7 && !job; num++) {
      const cr = await req(`https://mooc1.chaoxing.com/mooc-ans/knowledge/cards?clazzid=${course.clazzId}&courseid=${course.courseId}&knowledgeid=${kid}&ut=s&cpi=${course.cpi}&v=2025-0424-1038-3&mooc2=1&num=${num}`);
      if (cr.text.includes("章节未开放")) break;
      const m = cr.text.replace(/\s+/g, "").match(/mArg=\{(.*?)\};/);
      if (!m) continue;
      let data; try { data = JSON.parse("{" + m[1] + "}"); } catch { continue; }
      for (const att of data.attachments || []) {
        if (att.isPassed || att.type !== "video") continue;
        job = {
          knowledgeid: kid, jobid: String(att.jobid ?? ""), objectid: String(att.objectId ?? ""),
          name: att.property?.name || "(未命名)", otherinfo: att.otherInfo || "",
          rt: String(att.property?.rt ?? ""), attDuration: String(att.attDuration ?? ""),
          attDurationEnc: String(att.attDurationEnc ?? ""), faceEnc: String(att.videoFaceCaptureEnc ?? ""),
          interval: Number(data.defaults?.reportTimeInterval || 60),
        };
        break;
      }
    }
    if (!job) continue;
    console.log(`--> 视频: ${job.name} jobid=${job.jobid} rt=${job.rt || "(空)"}`);
    const st = await req(`https://mooc1.chaoxing.com/ananas/status/${job.objectid}?k=${fid}&flag=normal`, { Referer: VIDEO_REFERER });
    let info; try { info = JSON.parse(st.text); } catch { console.log("ananas 非 JSON:", trunc(st.text, 150)); continue; }
    if (info.status !== "success") { console.log("ananas:", info.status); continue; }
    const duration = Number(info.duration);
    console.log(`时长: ${duration}s 服务器已记: ${Math.floor((info.playTime || 0) / 1000)}s dtoken=${info.dtoken}`);

    const build = (shape, withSecCh) => {
      const otherInfo = shape === "current" ? job.otherinfo : job.otherinfo.split("&")[0];
      const p = new URLSearchParams({
        clazzId: course.clazzId,
        playingTime: "0",
        duration: String(duration),
        clipTime: `0_${duration}`,
        objectId: job.objectid,
        otherInfo,
        courseId: course.courseId,
        jobid: job.jobid,
        userid: uid,
        isdrag: "3",
        view: "pc",
        enc: enc(course.clazzId, uid, job.jobid, job.objectid, 0, duration),
        dtype: "Video",
        rt: job.rt || "0.9",
        _t: String(Date.now()),
      });
      if (shape === "python") {
        if (job.faceEnc) p.set("videoFaceCaptureEnc", job.faceEnc);
        if (job.attDuration) p.set("attDuration", job.attDuration);
        if (job.attDurationEnc) p.set("attDurationEnc", job.attDurationEnc);
      }
      const headers = { Referer: VIDEO_REFERER };
      if (withSecCh) Object.assign(headers, SEC_CH_UA);
      return { url: `https://mooc1.chaoxing.com/mooc-ans/multimedia/log/a/${course.cpi}/${info.dtoken}?${p.toString()}`, headers };
    };

    const cases = [
      ["A. 当前 Rust 形状(全量otherInfo,无att) + sec-ch-ua", "current", true],
      ["B. 当前形状, 不带 sec-ch-ua", "current", false],
      ["C. Python 形状(截断otherInfo+att), 不带 sec-ch-ua", "python", false],
    ];
    let i = 0;
    for (const [label, shape, withSecCh] of cases) {
      i++;
      await sleep(2);
      const { url, headers } = build(shape, withSecCh);
      const r = await req(url, headers);
      const isCaptcha = r.text.includes("验证码") || r.text.includes("validate");
      let j = null; try { j = JSON.parse(r.text); } catch {}
      console.log(`  [${label}] HTTP ${r.status} captcha=${isCaptcha} json=${j ? "yes(isPassed=" + JSON.stringify(j.isPassed) + ")" : "no"}`);
      console.log(`     body: ${trunc(r.text, 200)}`);
    }
    process.exit(0);
  }
}
console.log("没有找到未完成的视频任务（可能都已刷完）");
