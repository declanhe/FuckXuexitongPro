//! HTML/JSON 解析 —— 对应 chaoxing `api/decode.py`。
//!
//! 课程列表、课程文件夹、章节树用 CSS 选择器（scraper，对应 BeautifulSoup）；
//! 任务卡片走 `mArg` 正则提取 + JSON 解析。

use serde_json::Value;

use super::error::{Result, CxError};

/// 课程条目（对应 decode_course_list 的 course_detail）。
#[derive(Debug, Clone)]
pub struct CourseMeta {
    pub name: String,
    pub course_id: String,
    pub clazz_id: String,
    pub cpi: String,
}

/// 课程文件夹（对应 decode_course_folder）。
#[derive(Debug, Clone)]
pub struct CourseFolder {
    pub id: String,
    #[allow(dead_code)]
    pub rename: String,
}

/// 章节知识点（对应 decode_course_point 的 point_detail）。
#[derive(Debug, Clone)]
pub struct CoursePoint {
    pub id: String,
    pub title: String,
    pub has_finished: bool,
    pub need_unlock: bool,
}

/// 章节树（对应 decode_course_point 返回值）。
#[derive(Debug, Clone, Default)]
pub struct CoursePointTree {
    pub has_locked: bool,
    pub points: Vec<CoursePoint>,
}

/// 任务点类型。
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub enum JobType {
    Video,
    Document,
    WorkId,
    Read,
    Live,
}

/// 任务点（对应 decode.py 各 _process_*_task 的产物）。
#[derive(Debug, Clone)]
pub struct CxJob {
    pub job_type: JobType,
    pub jobid: String,
    /// 展示名（视频/直播名、阅读标题）
    pub name: String,
    /// otherInfo（mArg 原文；心跳上送时截断到首个 & —— 全量形状会被 WAF 403）
    pub otherinfo: String,
    pub mid: String,
    pub objectid: String,
    pub aid: String,
    /// 上次播放位置（毫秒，video）
    pub play_time_ms: i64,
    /// 心跳 rt（video：property.rt，空则运行时按 otherinfo 正则推断）
    pub rt: String,
    /// 该视频是否允许倍速（property.doublespeed，0=禁用）
    pub video_double_speed: bool,
    pub att_duration: String,
    pub att_duration_enc: String,
    pub face_capture_enc: String,
    pub jtoken: String,
    pub enc: String,
}

/// 任务卡片基础信息（对应 _extract_job_info，来自 mArg.defaults）。
#[derive(Debug, Clone, Default)]
pub struct JobInfo {
    pub ktoken: String,
    pub knowledgeid: String,
    pub cpi: String,
    /// 服务器指定的心跳上报间隔（视频秒，defaults.reportTimeInterval），缺省 60
    pub report_time_interval: i64,
    /// 学校是否开放倍速（defaults.schooldoublespeed，0=禁用 → 服务器按墙钟 1:1 记账）
    pub school_double_speed: bool,
}

/// 解析课程列表 HTML（对应 decode_course_list）。
pub fn decode_course_list(html: &str) -> Vec<CourseMeta> {
    let doc = scraper::Html::parse_fragment(html);
    let mut out = Vec::new();
    for course in doc.select(&selector("div.course")) {
        // 跳过未开放课程
        if course
            .select(&selector("a.not-open-tip, div.not-open-tip"))
            .next()
            .is_some()
        {
            continue;
        }
        let Some(course_id) = attr(&course, "input.courseId", "value") else {
            continue;
        };
        let Some(clazz_id) = attr(&course, "input.clazzId", "value") else {
            continue;
        };
        // 课程名兜底：title 属性缺失/为空时退回元素文本，再不行用 ID 占位（不静默丢课）
        let name = match attr(&course, "span.course-name", "title") {
            Some(n) if !n.trim().is_empty() => n,
            _ => course
                .select(&selector("span.course-name"))
                .next()
                .map(|e| e.text().collect::<String>().trim().to_string())
                .filter(|s| !s.is_empty())
                .unwrap_or_else(|| format!("课程 {course_id}")),
        };
        // cpi 在第一个 <a> 的 href 里（正则放宽：cpi 值可能直到引号/结尾）
        let cpi = course
            .select(&selector("a"))
            .next()
            .and_then(|a| a.value().attr("href"))
            .and_then(|href| regex_find(&href, r#"cpi=([^&"']+)&?"#))
            .unwrap_or_default();
        if cpi.is_empty() {
            continue;
        }
        out.push(CourseMeta {
            name,
            course_id,
            clazz_id,
            cpi,
        });
    }
    out
}

/// 解析课程文件夹 HTML（对应 decode_course_folder）。
pub fn decode_course_folder(html: &str) -> Vec<CourseFolder> {
    let doc = scraper::Html::parse_fragment(html);
    let mut out = Vec::new();
    for li in doc.select(&selector("ul.file-list>li")) {
        let Some(id) = li.value().attr("fileid").map(|s| s.to_string()) else {
            continue;
        };
        let rename = attr(&li, "input.rename-input", "value").unwrap_or_default();
        out.push(CourseFolder { id, rename });
    }
    out
}

/// 解析章节树 HTML（对应 decode_course_point）。
pub fn decode_course_point(html: &str) -> CoursePointTree {
    let doc = scraper::Html::parse_document(html);
    let mut tree = CoursePointTree::default();
    for chapter_unit in doc.select(&selector("div.chapter_unit")) {
        for raw_point in chapter_unit.select(&selector("li")) {
            let Some(point) = raw_point.select(&selector("div")).next() else {
                continue;
            };
            let Some(point_id_raw) = point.value().attr("id") else {
                continue;
            };
            let Some(point_id) = regex_find(point_id_raw, r"^cur(\d{1,20})$") else {
                continue;
            };
            let title = point
                .select(&selector("a.clicktitle"))
                .next()
                .map(|a| text_of(&a))
                .unwrap_or_default();

            // 任务数量/解锁判断
            let mut need_unlock = false;
            let tips = point.select(&selector("span.bntHoverTips")).next();
            let tips_text = tips.map(|t| text_of(&t)).unwrap_or_default();
            let has_job_count = point.select(&selector("input.knowledgeJobCount")).next().is_some();
            if !has_job_count && tips_text.contains("解锁") {
                need_unlock = true;
            }
            let has_finished = tips_text.contains("已完成");

            tree.points.push(CoursePoint {
                id: point_id,
                title,
                has_finished,
                need_unlock,
            });
            if need_unlock {
                tree.has_locked = true;
            }
        }
    }
    tree
}

/// 解析任务卡片 HTML（对应 decode_course_card）。
/// 返回 (任务列表, 基础信息)。章节未开放时任务列表为空且 not_open = true。
pub fn decode_course_card(html: &str) -> Result<(Vec<CxJob>, JobInfo, bool)> {
    if html.contains("章节未开放") {
        return Ok((Vec::new(), JobInfo::default(), true));
    }
    // mArg 提取：去空白后正则（与 Python 的 replace(" ", "") 等效且更稳）
    let stripped: String = html.chars().filter(|c| !c.is_whitespace()).collect();
    let Some(captured) = regex_find(&stripped, r"mArg=\{(.*?)\};") else {
        return Ok((Vec::new(), JobInfo::default(), false));
    };
    // 捕获组是花括号内的内容，重组为完整 JSON（对应 Python 的 "{" + m + "}"）
    let json_text = String::from("{") + &captured + "}";
    let cards_data: Value = serde_json::from_str(&json_text)
        .map_err(|e| CxError::msg(format!("mArg 解析失败: {e}")))?;

    let mut info = JobInfo::default();
    if let Some(defaults) = cards_data.get("defaults") {
        info.ktoken = jstr(defaults, "ktoken");
        info.knowledgeid = jstr(defaults, "knowledgeid");
        info.cpi = jstr(defaults, "cpi");
        // 服务器指定的心跳上报间隔（视频秒），缺省 60
        info.report_time_interval = defaults
            .get("reportTimeInterval")
            .and_then(|v| v.as_i64())
            .unwrap_or(60);
        // 学校倍速开关：0 = 禁用（服务器按墙钟 1:1 记账观看时长）
        info.school_double_speed = defaults
            .get("schooldoublespeed")
            .and_then(|v| v.as_i64())
            .map(|v| v != 0)
            .unwrap_or(true);
    }

    let mut jobs = Vec::new();
    if let Some(attachments) = cards_data.get("attachments").and_then(|a| a.as_array()) {
        for card in attachments {
            // 已通过的任务跳过
            if card.get("isPassed").and_then(|v| v.as_bool()).unwrap_or(false) {
                continue;
            }
            let card_type = jstr(card, "type").to_lowercase();
            let property = card.get("property").cloned().unwrap_or(Value::Null);
            let prop_type = jstr(&property, "type").to_lowercase();
            let resource_type = jstr(&property, "resourceType").to_lowercase();

            // otherInfo 全量保留（实测截断 `&` 后参数的心跳会被服务器"接受但不记账"；
            // nodeId_/-rt_ 等解析在全量串上照常工作）
            let otherinfo = jstr(card, "otherInfo");

            // 直播判定（对应 decode.py 的多维度识别）
            let is_live = card_type.contains("live")
                || prop_type.contains("live")
                || resource_type.contains("live")
                || property.get("liveId").map_or(false, |v| !v.is_null())
                || property.get("streamName").map_or(false, |v| !v.is_null())
                || property.get("vdoid").map_or(false, |v| !v.is_null());

            if is_live {
                jobs.push(CxJob {
                    job_type: JobType::Live,
                    jobid: jstr_or(card, &["jobid", "id"]),
                    name: jstr_or(&property, &["title", "name"]),
                    otherinfo,
                    mid: jstr(card, "mid"),
                    objectid: jstr(card, "objectId"),
                    video_double_speed: true,
                    aid: jstr(card, "aid"),
                    play_time_ms: 0,
                    rt: String::new(),
                    att_duration: String::new(),
                    att_duration_enc: String::new(),
                    face_capture_enc: String::new(),
                    jtoken: String::new(),
                    enc: String::new(),
                });
            } else if card_type == "video" {
                let mid = jstr(card, "mid");
                if mid.is_empty() {
                    continue; // 转码失败视频（对应 KeyError 跳过）
                }
                jobs.push(CxJob {
                    job_type: JobType::Video,
                    jobid: jstr(card, "jobid"),
                    name: jstr(&property, "name"),
                    otherinfo,
                    mid,
                    objectid: jstr(card, "objectId"),
                    aid: jstr(card, "aid"),
                    play_time_ms: card
                        .get("playTime")
                        .and_then(|v| v.as_i64())
                        .unwrap_or(0),
                    rt: jstr(&property, "rt"),
                    // 该视频是否允许倍速（缺省视为允许，跟随学校开关）
                    video_double_speed: property
                        .get("doublespeed")
                        .and_then(|v| v.as_i64())
                        .map(|v| v != 0)
                        .unwrap_or(true),
                    att_duration: jstr(card, "attDuration"),
                    att_duration_enc: jstr(card, "attDurationEnc"),
                    face_capture_enc: jstr(card, "videoFaceCaptureEnc"),
                    jtoken: String::new(),
                    enc: String::new(),
                });
            } else if card_type == "document" {
                jobs.push(CxJob {
                    job_type: JobType::Document,
                    jobid: jstr(card, "jobid"),
                    name: String::new(),
                    otherinfo,
                    mid: jstr(card, "mid"),
                    objectid: jstr(&property, "objectid"),
                    video_double_speed: true,
                    aid: jstr(card, "aid"),
                    play_time_ms: 0,
                    rt: String::new(),
                    att_duration: String::new(),
                    att_duration_enc: String::new(),
                    face_capture_enc: String::new(),
                    jtoken: jstr(card, "jtoken"),
                    enc: jstr(card, "enc"),
                });
            } else if card_type == "workid" {
                jobs.push(CxJob {
                    job_type: JobType::WorkId,
                    jobid: jstr(card, "jobid"),
                    name: String::new(),
                    otherinfo,
                    mid: jstr(card, "mid"),
                    objectid: String::new(),
                    video_double_speed: true,
                    aid: jstr(card, "aid"),
                    play_time_ms: 0,
                    rt: String::new(),
                    att_duration: String::new(),
                    att_duration_enc: String::new(),
                    face_capture_enc: String::new(),
                    jtoken: String::new(),
                    enc: jstr(card, "enc"),
                });
            } else if card_type == "read"
                && card.get("job").map_or(true, |v| v.is_null())
                && !property
                    .get("read")
                    .and_then(|v| v.as_bool())
                    .unwrap_or(false)
            {
                // 无 job 字段的阅读任务（对应 _process_read_task）
                jobs.push(CxJob {
                    job_type: JobType::Read,
                    jobid: jstr(card, "jobid"),
                    name: jstr(&property, "title"),
                    otherinfo,
                    mid: jstr(card, "mid"),
                    objectid: jstr(&property, "id"),
                    video_double_speed: true,
                    aid: jstr(card, "aid"),
                    play_time_ms: 0,
                    rt: String::new(),
                    att_duration: String::new(),
                    att_duration_enc: String::new(),
                    face_capture_enc: String::new(),
                    jtoken: jstr(card, "jtoken"),
                    enc: jstr(card, "enc"),
                });
            }
            // 其他未知类型：与 Python 一致仅告警跳过
        }
    }
    Ok((jobs, info, false))
}

// ---------- 小工具 ----------

fn selector(s: &str) -> scraper::Selector {
    scraper::Selector::parse(s).expect("invalid selector")
}

fn attr(el: &scraper::ElementRef, sel: &str, attr_name: &str) -> Option<String> {
    el.select(&selector(sel))
        .next()
        .and_then(|inner| inner.value().attr(attr_name))
        .map(|s| s.to_string())
}

fn text_of(el: &scraper::ElementRef) -> String {
    el.text().collect::<Vec<_>>().join("").replace('\n', "").trim().to_string()
}

/// 首个正则捕获组（找不到返回 None）。
fn regex_find(text: &str, pattern: &str) -> Option<String> {
    use regex::Regex;
    Regex::new(pattern)
        .ok()?
        .captures(text)
        .and_then(|c| c.get(1))
        .map(|m| m.as_str().to_string())
}

fn jstr(v: &Value, key: &str) -> String {
    match v.get(key) {
        Some(Value::String(s)) => s.clone(),
        Some(Value::Number(n)) => n.to_string(),
        Some(Value::Bool(b)) => b.to_string(),
        _ => String::new(),
    }
}

/// 依次尝试多个 key，取第一个非空值。
fn jstr_or(v: &Value, keys: &[&str]) -> String {
    for k in keys {
        let s = jstr(v, k);
        if !s.is_empty() {
            return s;
        }
    }
    String::new()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_decode_course_card() {
        let html = r#"
        <html><body><script>
        var mArg = {"defaults":{"ktoken":"kt1","knowledgeid":"888","cpi":"77"},
                    "attachments":[
                        {"type":"video","jobid":"work-abc","property":{"name":"第一章视频","rt":"0.9"},
                         "mid":"m100","objectId":"obj777","aid":"1","playTime":123000,
                         "otherInfo":"nodeId_888-1&attEnc=xx","isPassed":false},
                        {"type":"video","jobid":"done-1","isPassed":true},
                        {"type":"workid","jobid":"work-2","mid":"m2","enc":"e2"},
                        {"type":"read","job":null,"property":{"title":"阅读材料","id":"r1","read":false},"jtoken":"jt"},
                        {"type":"book","property":{"liveId":1},"jobid":"live-1"}
                    ]};
        </script></body></html>"#;
        let (jobs, info, not_open) = decode_course_card(html).unwrap();
        assert!(!not_open);
        assert_eq!(info.knowledgeid, "888");
        assert_eq!(info.cpi, "77");
        assert_eq!(jobs.len(), 4);
        assert_eq!(jobs[0].job_type, JobType::Video);
        assert_eq!(jobs[0].name, "第一章视频");
        assert_eq!(jobs[0].mid, "m100");
        assert_eq!(jobs[0].play_time_ms, 123000);
        assert_eq!(jobs[0].rt, "0.9");
        // otherInfo 全量保留（截断 `&` 后参数会导致心跳被"接受但不记账"）
        assert_eq!(jobs[0].otherinfo, "nodeId_888-1&attEnc=xx");
        assert_eq!(jobs[1].job_type, JobType::WorkId);
        assert_eq!(jobs[2].job_type, JobType::Read);
        assert_eq!(jobs[2].name, "阅读材料");
        assert_eq!(jobs[3].job_type, JobType::Live);
    }

    #[test]
    fn test_decode_course_card_not_open() {
        let (jobs, _, not_open) = decode_course_card("<div>章节未开放</div>").unwrap();
        assert!(not_open);
        assert!(jobs.is_empty());
    }

    #[test]
    fn test_decode_course_list() {
        let html = r#"
        <div class="course" id="c1" info="i" roleid="r">
          <input class="clazzId" value="999"/>
          <input class="courseId" value="123"/>
          <a href="https://mooc2-ans.chaoxing.com/visit/stucoursemrap?cpi=777&clazzid=999">x</a>
          <span class="course-name" title="高等数学">高等数学</span>
        </div>
        <div class="course" id="c2">
          <a class="not-open-tip">未开放</a>
        </div>"#;
        let list = decode_course_list(html);
        assert_eq!(list.len(), 1);
        assert_eq!(list[0].course_id, "123");
        assert_eq!(list[0].clazz_id, "999");
        assert_eq!(list[0].cpi, "777");
        assert_eq!(list[0].name, "高等数学");
    }

    #[test]
    fn test_decode_course_point() {
        let html = r#"
        <div class="chapter_unit">
          <li><div id="cur12345">
            <a class="clicktitle">第一章 绪论</a>
            <input class="knowledgeJobCount" value="3"/>
          </div></li>
          <li><div id="cur67890">
            <a class="clicktitle">第二章 实验</a>
            <span class="bntHoverTips">已完成</span>
          </div></li>
          <li><div id="cur11111">
            <a class="clicktitle">第三章 付费</a>
            <span class="bntHoverTips">付费解锁后可学习</span>
          </div></li>
        </div>"#;
        let tree = decode_course_point(html);
        assert!(tree.has_locked);
        assert_eq!(tree.points.len(), 3);
        assert_eq!(tree.points[0].id, "12345");
        assert_eq!(tree.points[0].title, "第一章 绪论");
        assert!(!tree.points[0].has_finished);
        assert!(tree.points[1].has_finished);
        assert!(tree.points[2].need_unlock);
    }
}
