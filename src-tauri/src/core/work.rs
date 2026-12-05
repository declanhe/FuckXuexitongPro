//! 章节测验（章节检测）—— 对应 chaoxing `api/base.py::study_work` +
//! `api/decode.py::decode_questions_info` + `_check_work_result`。
//!
//! 流程（与原实现一致）：
//! 1. 拉题目页（`mooc-ans/api/work`），解析表单字段 + 题目列表；
//! 2. 题干/选项做加密字体反混淆（`cxfont`）；
//! 3. 题库链搜题（`tiku`），按题型把答案匹配成选项字母；
//! 4. 覆盖率达标（或强制）则提交，否则只保存（留用户自行检查）；
//! 5. 提交后查成绩：全对通过；有错且开启重做则把错题反馈给 AI 重新作答。

use scraper::{ElementRef, Html, Selector};
use serde_json::Value;

use super::cxfont::FontDecoder;
use super::error::{CxError, Result};
use super::events::{CourseEvent, Emitter};
use super::session::CxSession;
use super::tiku::{self, Question, Tiku, TikuConfig};

/// 学习通 mooc1 站点基址。
///
/// 默认走线上；设置环境变量 `FXT_MOCK_BASE`（如 `http://127.0.0.1:PORT`）
/// 可把整条测验链路指向本地 mock（端到端测试用，生产环境不要设置）。
fn mooc_base() -> String {
    std::env::var("FXT_MOCK_BASE")
        .ok()
        .filter(|s| !s.trim().is_empty())
        .unwrap_or_else(|| "https://mooc1.chaoxing.com".to_string())
}

fn work_api_url() -> String {
    format!("{}/mooc-ans/api/work", mooc_base())
}
fn submit_url() -> String {
    format!("{}/mooc-ans/work/addStudentWorkNew", mooc_base())
}
fn record_list_url() -> String {
    format!("{}/mooc-ans/work/record-list", mooc_base())
}
fn record_detail_url() -> String {
    format!("{}/mooc-ans/work/record-detail", mooc_base())
}

/// 章节测验结果（供 runner 决定日志/重试）。
#[derive(Debug, Clone)]
pub enum WorkResult {
    /// 已完成：submitted=false 表示只保存未提交
    Done {
        total: usize,
        found: usize,
        submitted: bool,
        score: Option<f64>,
    },
    /// 跳过（如教师未创建完成、无题目）
    Skipped(String),
}

/// 题目页解析结果（对应 decode_questions_info 的返回）。
#[derive(Debug, Clone)]
pub struct WorkForm {
    /// 表单隐藏字段（name/value，保持页面顺序）
    pub fields: Vec<(String, String)>,
    pub questions: Vec<Question>,
    /// answerwqbid：题目 ID 逗号串（末尾带逗号）
    pub answer_wqbid: String,
}

impl WorkForm {
    fn set(&mut self, key: &str, value: String) {
        if let Some(slot) = self.fields.iter_mut().find(|(k, _)| k == key) {
            slot.1 = value;
        } else {
            self.fields.push((key.to_string(), value));
        }
    }

    fn get(&self, key: &str) -> Option<&str> {
        self.fields
            .iter()
            .find(|(k, _)| k == key)
            .map(|(_, v)| v.as_str())
    }
}

/// 组装提交表单（对应 study_work 里对 questions 字典的填充）：
/// 页面隐藏字段 + answerwqbid + pyFlag + 每题 answer{id}/answertype{id}。
///
/// 只保存模式（pyFlag="1"）下，非题库命中的（随机）答案留空，
/// 等用户自己确认后再提交。
fn build_submit_fields(
    form: &WorkForm,
    answers: &[(String, String)],
    hits: &[bool],
    py_flag: &str,
) -> Vec<(String, String)> {
    let mut fields = form.clone();
    fields.set("answerwqbid", form.answer_wqbid.clone());
    fields.set("pyFlag", py_flag.to_string());
    for (idx, (q, (_qid, value))) in form.questions.iter().zip(answers.iter()).enumerate() {
        let v = if py_flag == "1" && !hits.get(idx).copied().unwrap_or(false) {
            String::new()
        } else {
            value.clone()
        };
        fields.set(&format!("answer{}", q.id), v);
        fields.set(&format!("answertype{}", q.id), q.type_code.clone());
    }
    fields.fields
}

/// 只读诊断：一道题的真站点预览（不提交、不改课程）。
#[derive(Debug, Clone, serde::Serialize)]
pub struct PreviewQuestion {
    pub id: String,
    pub q_type: String,
    pub title: String,
    pub options: Vec<String>,
    /// 题库是否命中
    pub from_bank: bool,
    /// 题库原始答案（未命中为 null）
    pub answer: Option<String>,
    /// 实际会填入表单的答案值
    pub fill: String,
}

/// 只读诊断结果：找到的第一道章节测验。
#[derive(Debug, Clone, serde::Serialize)]
pub struct QuizPreview {
    pub course: String,
    pub chapter: String,
    pub questions: Vec<PreviewQuestion>,
}

/// 真站点只读实测：在前 N 门课、每门前 M 个未完成小节里找第一个章节测验，
/// 拉取题目并做字体解密 + 题库查询，**不提交任何答案**。
pub async fn find_and_preview_quiz(
    session: &CxSession,
    tiku: &Tiku,
    cfg: &TikuConfig,
    max_courses: usize,
    max_points: usize,
    emit: &Emitter,
) -> Result<Option<QuizPreview>> {
    use super::runner::{CourseRef, CxRunner};
    use super::decode::JobType;

    let courses = super::courses::get_course_list(session).await?;
    for (name, id) in courses.iter().take(max_courses) {
        let course = match CourseRef::parse(id) {
            Ok(c) => c,
            Err(_) => continue,
        };
        let html = session
            .get_html(
                "https://mooc2-ans.chaoxing.com/mooc2-ans/mycourse/studentcourse",
                &[
                    ("courseid".into(), course.course_id.clone()),
                    ("clazzid".into(), course.clazz_id.clone()),
                    ("cpi".into(), course.cpi.clone()),
                    ("ut".into(), "s".into()),
                ],
                &[],
            )
            .await?;
        let tree = super::decode::decode_course_point(&html);
        for point in tree
            .points
            .iter()
            .filter(|p| !p.has_finished && !p.need_unlock)
            .take(max_points)
        {
            let (jobs, info, not_open) =
                CxRunner::preview_job_cards(session, &course, point, 2).await?;
            if not_open {
                continue;
            }
            let Some(job) = jobs.iter().find(|j| j.job_type == JobType::WorkId) else {
                continue;
            };
            emit.emit(CourseEvent::log(format!(
                "只读诊断：找到章节测验「{} / {}」，正在取题（不提交）",
                name, point.title
            )));
            let (form, _) = match fetch_questions(
                session,
                &course.course_id,
                &course.clazz_id,
                job,
                &info,
            )
            .await
            {
                Ok(v) => v,
                Err(FetchError::NotCreated) => continue,
                Err(FetchError::NotLoggedIn) => return Err(CxError::NotLoggedIn),
                Err(FetchError::Failed(e)) => return Err(CxError::msg(e)),
            };
            let answers = tiku.query_all(&form.questions).await;
            let questions = form
                .questions
                .iter()
                .zip(answers.iter())
                .map(|(q, a)| {
                    let (fill, hit) = tiku::fill_answer(q, a.as_deref(), cfg);
                    PreviewQuestion {
                        id: q.id.clone(),
                        q_type: q.q_type.clone(),
                        title: q.title.clone(),
                        options: q.options.clone(),
                        from_bank: hit,
                        answer: a.clone(),
                        fill,
                    }
                })
                .collect();
            return Ok(Some(QuizPreview {
                course: name.clone(),
                chapter: point.title.clone(),
                questions,
            }));
        }
    }
    Ok(None)
}

/// 执行一个章节测验任务点。
///
/// `rollback_times` 为整门课程累计的"回滚已发生"次数（对应 Chaoxing.rollback_times）：
/// 一旦发生过回滚，后续测验不再受覆盖率限制、直接提交。
pub async fn study_work(
    session: &CxSession,
    tiku: &Tiku,
    cfg: &TikuConfig,
    course_id: &str,
    clazz_id: &str,
    cpi: &str,
    job: &super::decode::CxJob,
    info: &super::decode::JobInfo,
    rollback_times: &mut u32,
    stop: &super::events::StopToken,
    pause: &super::events::PauseToken,
    emit: &Emitter,
) -> Result<WorkResult> {
    let work_id = job.jobid.replace("work-", "");

    // 章节检测最大重做次数
    let max_retries = if cfg.redo_enabled {
        cfg.max_retries.max(1)
    } else {
        0
    };
    let mut feedback_history: Option<Vec<String>> = None;
    let mut last_submitted_score: Option<f64> = None;

    for attempt in 0..=max_retries {
        // 暂停中不推进答题（与视频暂停语义一致）
        pause.wait_resume().await;
        if stop.is_stopped() {
            return Err(CxError::Stopped);
        }
        if attempt > 0 {
            emit.emit(CourseEvent::log(format!(
                "章节检测重做第 {attempt}/{max_retries} 轮，携带上一轮错误反馈重新作答"
            )));
            tokio::time::sleep(std::time::Duration::from_secs(2)).await;
        }

        // 1. 获取题目（最多 3 次，遇"教师未创建完成"直接跳过）
        let (form, html) = match fetch_questions(session, course_id, clazz_id, job, info).await {
            Ok(v) => v,
            Err(FetchError::NotCreated) => {
                emit.emit(CourseEvent::log("章节测验未创建完成，跳过"));
                return Ok(WorkResult::Skipped("not_created".into()));
            }
            Err(FetchError::NotLoggedIn) => {
                return Err(CxError::NotLoggedIn);
            }
            Err(FetchError::Failed(e)) => {
                if attempt > 0 {
                    emit.emit(CourseEvent::log(format!(
                        "重做轮无法获取题目（上一轮提交成绩 {}），该课程可能仅允许作答一次: {e}",
                        last_submitted_score
                            .map(|s| s.to_string())
                            .unwrap_or_else(|| "未知".into())
                    )));
                } else {
                    emit.emit(CourseEvent::log(format!(
                        "获取章节检测题目失败，已重试 3 次: {e}"
                    )));
                }
                return Err(CxError::msg(e));
            }
        };
        let _ = html;
        let total = form.questions.len();
        if total == 0 {
            emit.emit(CourseEvent::log("章节测验无题目，跳过"));
            return Ok(WorkResult::Skipped("empty".into()));
        }

        // 2. 注入上一轮错误反馈
        if let Some(fb) = &feedback_history {
            tiku.set_feedback(fb.clone());
        }

        // 3. 搜题
        emit.emit(CourseEvent::log(format!(
            "章节检测共 {total} 题，开始自动答题（{}）…",
            tiku.provider_names().join(" → ")
        )));
        let answers = tiku.query_all(&form.questions).await;

        // 4. 填答
        let mut found = 0usize;
        let mut hits: Vec<bool> = Vec::with_capacity(total);
        let mut answers_by_id: Vec<(String, String)> = Vec::with_capacity(total);
        for (q, ans) in form.questions.iter().zip(answers.iter()) {
            let (value, hit) = tiku::fill_answer(q, ans.as_deref(), cfg);
            if hit {
                found += 1;
            }
            hits.push(hit);
            answers_by_id.push((q.id.clone(), value.clone()));
            emit.emit(CourseEvent::log(format!(
                "{} 填写答案为 {value}{}",
                short_title(&q.title),
                if hit { "" } else { "（随机）" }
            )));
        }
        let cover_rate = (found as f64 / total as f64) * 100.0;
        emit.emit(CourseEvent::log(format!(
            "章节检测题库覆盖率：{cover_rate:.0}%"
        )));

        // 5. 决定提交/保存
        // pyFlag: "" = 提交；"1" = 只保存
        let py_flag = if !cfg.submit {
            "1"
        } else if cover_rate >= cfg.cover_rate * 100.0 || *rollback_times >= 1 {
            ""
        } else {
            emit.emit(CourseEvent::log(format!(
                "章节检测题库覆盖率低于 {:.0}%，不予提交（仅保存）",
                cfg.cover_rate * 100.0
            )));
            "1"
        };

        // 6. 组装提交表单
        let fields = build_submit_fields(&form, &answers_by_id, &hits, py_flag);

        // 7. 提交（用户点停止时不再提交）
        if stop.is_stopped() {
            return Err(CxError::Stopped);
        }
        let resp = session
            .post_form_json(
                &submit_url(),
                &fields,
                &[
                    ("X-Requested-With", "XMLHttpRequest"),
                    ("Origin", "https://mooc1.chaoxing.com"),
                    ("Accept", "application/json, text/javascript, */*; q=0.01"),
                ],
            )
            .await?;
        let ok = resp.get("status").and_then(json_bool).unwrap_or(false);
        let msg = resp
            .get("msg")
            .and_then(|m| m.as_str())
            .unwrap_or("")
            .to_string();
        if !ok {
            emit.emit(CourseEvent::log(format!(
                "{}答题失败 -> {msg}",
                if py_flag == "" { "提交" } else { "保存" }
            )));
            return Err(CxError::msg(format!("章节检测提交失败: {msg}")));
        }
        emit.emit(CourseEvent::log(format!(
            "{}答题成功 -> {msg}",
            if py_flag == "" { "提交" } else { "保存" }
        )));

        // 只保存 → 拿不到成绩，保持原行为
        if py_flag == "1" {
            return Ok(WorkResult::Done {
                total,
                found,
                submitted: false,
                score: None,
            });
        }

        // 8. 提交后查成绩；未全对则收集错题反馈，进入下一轮重做
        let detail = match check_work_result(
            session,
            course_id,
            clazz_id,
            cpi,
            &work_id,
            &form,
            job,
            info,
        )
        .await
        {
            Ok(v) => v,
            Err(e) => {
                // 无法获取成绩详情（接口异常）→ 按原行为返回成功，避免误判失败
                emit.emit(CourseEvent::log(format!("无法获取章节检测成绩详情: {e}")));
                return Ok(WorkResult::Done {
                    total,
                    found,
                    submitted: true,
                    score: None,
                });
            }
        };
        let Some(detail) = detail else {
            return Ok(WorkResult::Done {
                total,
                found,
                submitted: true,
                score: None,
            });
        };

        let score = detail.score;
        if detail.all_correct {
            emit.emit(CourseEvent::log(format!(
                "章节检测全部正确（成绩 {score} 分），通过！"
            )));
            return Ok(WorkResult::Done {
                total,
                found,
                submitted: true,
                score: Some(score),
            });
        }
        if score >= 99.95 {
            // 逐题比对有格式差异但满分：以分数为准
            if detail.unknown > 0 {
                emit.emit(CourseEvent::log(format!(
                    "成绩 {score} 分达到满分，以分数为准通过（{} 题答案字段未能解析，建议人工复核）",
                    detail.unknown
                )));
            } else {
                emit.emit(CourseEvent::log(format!(
                    "逐题比对存在格式差异，但成绩 {score} 分达到满分，以分数为准，通过！"
                )));
            }
            return Ok(WorkResult::Done {
                total,
                found,
                submitted: true,
                score: Some(score),
            });
        }
        if detail.unknown > 0 {
            // 解析失配且未达满分：判定不可信，不触发重做
            emit.emit(CourseEvent::log(format!(
                "{} 题答案字段解析失败且成绩 {score} 分未达满分，跳过重做判定",
                detail.unknown
            )));
            return Ok(WorkResult::Done {
                total,
                found,
                submitted: true,
                score: Some(score),
            });
        }

        // 未全对
        let wrong = detail.feedback.len();
        if attempt >= max_retries {
            emit.emit(CourseEvent::log(format!(
                "章节检测有 {wrong}/{total} 题回答错误（成绩 {score} 分），已保留本次成绩，请人工检查处理"
            )));
            return Ok(WorkResult::Done {
                total,
                found,
                submitted: true,
                score: Some(score),
            });
        }
        emit.emit(CourseEvent::log(format!(
            "章节检测有 {wrong}/{total} 题回答错误（成绩 {score} 分），已把错题反馈给 AI，准备重新作答 (第 {}/{} 轮)",
            attempt + 1,
            max_retries + 1
        )));
        feedback_history = Some(detail.feedback);
        last_submitted_score = Some(score);
        *rollback_times += 1;
    }

    // 达到最大重试次数仍未全对
    Err(CxError::msg(format!(
        "章节检测重试 {} 次仍未全部正确，请人工检查处理",
        max_retries + 1
    )))
}

// ---------------- 拉题目 ----------------

enum FetchError {
    /// 教师未创建完成该测验
    NotCreated,
    /// 登录态失效（题目页被重定向到登录页）
    NotLoggedIn,
    Failed(String),
}

/// 拉取题目页并解析（对应 `fetch_response_with_retry`）。
async fn fetch_questions(
    session: &CxSession,
    course_id: &str,
    clazz_id: &str,
    job: &super::decode::CxJob,
    info: &super::decode::JobInfo,
) -> std::result::Result<(WorkForm, String), FetchError> {
    let work_id = job.jobid.replace("work-", "");
    let token = job.jobid.clone();
    let query = vec![
        ("api".to_string(), "1".to_string()),
        ("workId".to_string(), work_id),
        ("jobid".to_string(), token.clone()),
        ("originJobId".to_string(), token),
        ("needRedirect".to_string(), "true".to_string()),
        ("skipHeader".to_string(), "true".to_string()),
        ("knowledgeid".to_string(), info.knowledgeid.clone()),
        ("ktoken".to_string(), info.ktoken.clone()),
        ("cpi".to_string(), info.cpi.clone()),
        ("ut".to_string(), "s".to_string()),
        ("clazzId".to_string(), clazz_id.to_string()),
        ("type".to_string(), String::new()),
        ("enc".to_string(), job.enc.clone()),
        ("mooc2".to_string(), "1".to_string()),
        ("courseid".to_string(), course_id.to_string()),
    ];

    let mut last_err = String::new();
    for _ in 0..3 {
        let text = match session.get_html(&work_api_url(), &query, &[]).await {
            Ok(t) => t,
            Err(e) => {
                last_err = e.to_string();
                tokio::time::sleep(std::time::Duration::from_secs(1)).await;
                continue;
            }
        };
        if text.contains("教师未创建完成该测验") {
            return Err(FetchError::NotCreated);
        }
        // 登录态失效：题目页被重定向成登录页
        if text.contains("passport2.chaoxing.com/login") {
            return Err(FetchError::NotLoggedIn);
        }
        match decode_questions_info(&text) {
            Some(form) if !form.questions.is_empty() => return Ok((form, text)),
            _ => {
                last_err = "响应中没有题目".to_string();
                tokio::time::sleep(std::time::Duration::from_secs(1)).await;
            }
        }
    }
    Err(FetchError::Failed(last_err))
}

/// 解析题目页（对应 decode_questions_info）。
///
/// 表单字段 = 所有 `<input>` 中 name 不含 "answer" 的项；
/// 题目 = `div.singleQuesId`，题目 ID 在 `data`，题型代码在内层 `div.TiMu` 的 `data`。
pub fn decode_questions_info(html: &str) -> Option<WorkForm> {
    let doc = Html::parse_document(html);
    let form_sel = Selector::parse("form").ok()?;
    let form = doc.select(&form_sel).next()?;

    let decoder = FontDecoder::from_html(html);
    if decoder.is_none() && html.contains("cxSecretStyle") {
        log::warn!("题目页有加密字体但解析失败，题干/选项可能无法被题库识别");
    }

    // 表单字段（跳过 name 含 "answer" 的，答案字段提交时单独拼）
    let input_sel = Selector::parse("input").ok()?;
    let mut fields = Vec::new();
    for input in form.select(&input_sel) {
        let Some(name) = input.value().attr("name") else {
            continue;
        };
        if name.is_empty() || name.contains("answer") {
            continue;
        }
        let value = input.value().attr("value").unwrap_or("").to_string();
        // 同名 input 后者覆盖（对齐 Python dict 语义）
        if let Some(slot) = fields.iter_mut().find(|(k, _): &&mut (String, String)| k == name) {
            slot.1 = value;
        } else {
            fields.push((name.to_string(), value));
        }
    }

    // 题目
    let q_sel = Selector::parse("div.singleQuesId").ok()?;
    let timu_sel = Selector::parse("div.TiMu").ok()?;
    let title_sel = Selector::parse("div.Zy_TItle").ok()?;
    let ul_sel = Selector::parse("ul").ok()?;
    let li_sel = Selector::parse("li").ok()?;

    let mut questions = Vec::new();
    for div in form.select(&q_sel) {
        let qid = div.value().attr("data").unwrap_or("").to_string();
        if qid.is_empty() {
            continue;
        }
        let type_code = div
            .select(&timu_sel)
            .next()
            .and_then(|t| t.value().attr("data"))
            .unwrap_or("")
            .to_string();
        let mut q_type = question_type(&type_code).to_string();

        let title = div
            .select(&title_sel)
            .next()
            .map(|t| extract_title(&t, decoder.as_ref()))
            .unwrap_or_default();

        let mut options: Vec<String> = Vec::new();
        if let Some(ul) = div.select(&ul_sel).next() {
            for li in ul.select(&li_sel) {
                let raw = li
                    .value()
                    .attr("aria-label")
                    .filter(|s| !s.trim().is_empty())
                    .map(|s| s.to_string())
                    .unwrap_or_else(|| li.text().collect::<String>());
                let cleaned = raw.replace(['\r', '\t', '\n'], "");
                let decoded = match &decoder {
                    Some(d) => d.decode(&cleaned),
                    None => cleaned,
                };
                let mut option = decoded.trim().to_string();
                // 页面上选项可能带"选择"尾巴（aria-label），去掉
                if let Some(stripped) = option.strip_suffix("选择") {
                    option = stripped.trim_end().to_string();
                }
                if !option.is_empty() {
                    options.push(option);
                }
            }
        }
        options.sort();

        // 题型兜底：页面没给 data 题型代码时，从题干的【单选题】等标签推断
        if q_type == "unknown" {
            q_type = infer_type_from_title(&title).to_string();
        }

        questions.push(Question {
            id: qid,
            title,
            options,
            q_type,
            type_code,
        });
    }

    if questions.is_empty() {
        return None;
    }
    let answer_wqbid = format!(
        "{},",
        questions
            .iter()
            .map(|q| q.id.as_str())
            .collect::<Vec<_>>()
            .join(",")
    );
    Some(WorkForm {
        fields,
        questions,
        answer_wqbid,
    })
}

/// 提取题干：拼接所有文本节点与 `<img src>`（对应 _extract_title）。
fn extract_title(element: &ElementRef, decoder: Option<&FontDecoder>) -> String {
    let mut raw = String::new();
    for node in element.descendants() {
        if let Some(t) = node.value().as_text() {
            raw.push_str(&t.text);
        } else if let Some(e) = node.value().as_element() {
            if e.name().eq_ignore_ascii_case("img") {
                if let Some(src) = e.attr("src") {
                    raw.push_str(&format!("<img src=\"{src}\">"));
                }
            }
        }
    }
    let cleaned = raw.replace(['\r', '\t', '\n'], "");
    match decoder {
        Some(d) => d.decode(&cleaned),
        None => cleaned,
    }
}

/// 从题干标签推断题型（仅当页面缺少题型代码时兜底）。
fn infer_type_from_title(title: &str) -> &'static str {
    let t = title.trim_start();
    if t.starts_with("【单选") || t.starts_with("[单选") {
        "single"
    } else if t.starts_with("【多选") || t.starts_with("[多选") {
        "multiple"
    } else if t.starts_with("【判断") || t.starts_with("[判断") {
        "judgement"
    } else if t.starts_with("【填空") || t.starts_with("[填空") {
        "completion"
    } else {
        "unknown"
    }
}

/// 题型代码 → 题型名（对应 _get_question_type）。
fn question_type(code: &str) -> &'static str {
    match code {
        "0" => "single",
        "1" => "multiple",
        "2" => "completion",
        "3" => "judgement",
        "4" => "shortanswer",
        _ => "unknown",
    }
}

// ---------------- 成绩校验 ----------------

struct WorkDetail {
    all_correct: bool,
    feedback: Vec<String>,
    score: f64,
    unknown: usize,
}

/// 提交后查询成绩与对错详情（对应 _check_work_result）。
async fn check_work_result(
    session: &CxSession,
    course_id: &str,
    clazz_id: &str,
    cpi: &str,
    work_id: &str,
    form: &WorkForm,
    job: &super::decode::CxJob,
    info: &super::decode::JobInfo,
) -> Result<Option<WorkDetail>> {
    let work_id = form
        .get("workId")
        .or_else(|| form.get("workRelationId"))
        .unwrap_or(work_id)
        .to_string();
    let work_answer_id = form.get("workAnswerId").unwrap_or("").to_string();
    let cpi = form.get("cpi").unwrap_or(cpi).to_string();

    // 1. 作答记录列表（服务端异步生成，重试 5 次）
    let mut records: Vec<(i32, f64)> = Vec::new();
    for attempt in 0..5 {
        let query = vec![
            ("courseId".to_string(), course_id.to_string()),
            ("classId".to_string(), clazz_id.to_string()),
            ("workId".to_string(), work_id.clone()),
            ("workAnswerId".to_string(), work_answer_id.clone()),
            ("cpi".to_string(), cpi.clone()),
            ("api".to_string(), "1".to_string()),
            ("mooc2".to_string(), "1".to_string()),
            ("ut".to_string(), "s".to_string()),
        ];
        if let Ok(html) = session.get_html(&record_list_url(), &query, &[]).await {
            records = parse_work_record_list(&html);
            if !records.is_empty() {
                break;
            }
        }
        if attempt < 4 {
            tokio::time::sleep(std::time::Duration::from_millis(1500)).await;
        }
    }

    if records.is_empty() {
        // 兜底：重新访问题目页判断状态
        return fallback_check(session, course_id, clazz_id, &cpi, &work_id, job, info).await;
    }

    let latest_times = records.iter().map(|(t, _)| *t).max().unwrap_or(0);
    let latest_score = records
        .iter()
        .find(|(t, _)| *t == latest_times)
        .map(|(_, s)| *s)
        .unwrap_or(0.0);

    // 2. 最新一次作答详情
    let query = vec![
        ("courseId".to_string(), course_id.to_string()),
        ("classId".to_string(), clazz_id.to_string()),
        ("workId".to_string(), work_id.clone()),
        ("workAnswerId".to_string(), work_answer_id.clone()),
        ("times".to_string(), latest_times.to_string()),
        ("cpi".to_string(), cpi.clone()),
        ("ut".to_string(), "s".to_string()),
        ("isdisplaytable".to_string(), "0".to_string()),
        ("firstHeader".to_string(), "2".to_string()),
        ("isWork".to_string(), "false".to_string()),
        ("workSystem".to_string(), "0".to_string()),
        ("api".to_string(), "1".to_string()),
        ("archive".to_string(), "false".to_string()),
        ("mooc2".to_string(), "1".to_string()),
    ];
    let html = session.get_html(&record_detail_url(), &query, &[]).await?;
    let detail = parse_work_record_detail(&html);
    if detail.is_empty() {
        log::warn!("章节检测作答详情解析为空，跳过成绩检查");
        return Ok(None);
    }

    let mut feedback = Vec::new();
    let mut all_correct = true;
    let mut unknown = 0usize;
    for q in &detail {
        if !q.parse_ok {
            unknown += 1;
            all_correct = false;
            continue;
        }
        if normalize_answer_text(&q.my_answer) != normalize_answer_text(&q.correct_answer) {
            all_correct = false;
            feedback.push(format!(
                "- 题目：{}\n  题型：{}\n  你的上次答案：{}\n  正确答案：{}",
                q.title,
                q.type_label,
                if q.my_answer.is_empty() { "(空)" } else { &q.my_answer },
                if q.correct_answer.is_empty() { "(空)" } else { &q.correct_answer },
            ));
        }
    }

    Ok(Some(WorkDetail {
        all_correct,
        feedback,
        score: latest_score,
        unknown,
    }))
}

/// 记录为空时的兜底：重访题目页，用页面状态推断是否通过。
async fn fallback_check(
    session: &CxSession,
    course_id: &str,
    clazz_id: &str,
    cpi: &str,
    work_id: &str,
    job: &super::decode::CxJob,
    info: &super::decode::JobInfo,
) -> Result<Option<WorkDetail>> {
    let query = vec![
        ("api".to_string(), "1".to_string()),
        ("workId".to_string(), work_id.to_string()),
        ("jobid".to_string(), job.jobid.clone()),
        ("originJobId".to_string(), job.jobid.clone()),
        ("needRedirect".to_string(), "true".to_string()),
        ("skipHeader".to_string(), "true".to_string()),
        ("knowledgeid".to_string(), info.knowledgeid.clone()),
        ("ktoken".to_string(), info.ktoken.clone()),
        ("cpi".to_string(), cpi.to_string()),
        ("ut".to_string(), "s".to_string()),
        ("clazzId".to_string(), clazz_id.to_string()),
        ("type".to_string(), String::new()),
        ("enc".to_string(), job.enc.clone()),
        ("mooc2".to_string(), "1".to_string()),
        ("courseid".to_string(), course_id.to_string()),
    ];
    let html = match session.get_html(&work_api_url(), &query, &[]).await {
        Ok(h) => h,
        Err(e) => {
            log::warn!("兜底判断章节检测状态失败: {e}");
            return Ok(None);
        }
    };
    if html.contains("answerwqbid") {
        // 仍可编辑 → 未通过（推断，未核对成绩）
        log::warn!("题目页仍可编辑，推断章节检测未全部正确（未核对成绩）");
        return Ok(Some(WorkDetail {
            all_correct: false,
            feedback: Vec::new(),
            score: 0.0,
            unknown: 0,
        }));
    }
    if html.contains("正确答案") && html.contains("我的答案") {
        let detail = parse_work_record_detail(&html);
        if !detail.is_empty() {
            let mut feedback = Vec::new();
            let mut all_correct = true;
            let mut unknown = 0usize;
            for q in &detail {
                if !q.parse_ok {
                    unknown += 1;
                    all_correct = false;
                    continue;
                }
                if normalize_answer_text(&q.my_answer)
                    != normalize_answer_text(&q.correct_answer)
                {
                    all_correct = false;
                    feedback.push(format!(
                        "- 题目：{}\n  题型：{}\n  你的上次答案：{}\n  正确答案：{}",
                        q.title,
                        q.type_label,
                        if q.my_answer.is_empty() { "(空)" } else { &q.my_answer },
                        if q.correct_answer.is_empty() { "(空)" } else { &q.correct_answer },
                    ));
                }
            }
            let score = parse_score(&html).unwrap_or(0.0);
            return Ok(Some(WorkDetail {
                all_correct,
                feedback,
                score,
                unknown,
            }));
        }
    }
    Ok(None)
}

/// 解析作答记录列表（对应 _parse_work_record_list）。
pub fn parse_work_record_list(html: &str) -> Vec<(i32, f64)> {
    let re_times = regex::Regex::new(r#"viewNum">第(\d+)次"#).unwrap();
    let re_scores = regex::Regex::new(r#"viewScore">([\d.]+)分"#).unwrap();
    let times: Vec<i32> = re_times
        .captures_iter(html)
        .filter_map(|c| c.get(1)?.as_str().parse().ok())
        .collect();
    let mut scores: Vec<f64> = re_scores
        .captures_iter(html)
        .filter_map(|c| c.get(1)?.as_str().parse().ok())
        .collect();
    if times.len() != scores.len() {
        log::warn!(
            "作答记录次数/成绩数量不匹配({}/{})，成绩按0处理",
            times.len(),
            scores.len()
        );
        scores = vec![0.0; times.len()];
    }
    times.into_iter().zip(scores).collect()
}

/// 单题作答详情（对应 _parse_work_record_detail 的元素）。
#[derive(Debug, Clone)]
pub struct RecordQuestion {
    pub id: String,
    pub title: String,
    pub type_label: String,
    pub my_answer: String,
    pub correct_answer: String,
    /// 两侧答案都解析到才算 true（避免空串比较误判全错）
    pub parse_ok: bool,
}

/// 解析作答详情页（对应 _parse_work_record_detail）。
///
/// 原实现用带前瞻的正则切分题目块；Rust regex 不支持前瞻，
/// 改为按 `<div class="TiMu` 出现位置手工切块，效果等价。
pub fn parse_work_record_detail(html: &str) -> Vec<RecordQuestion> {
    const MARK: &str = "<div class=\"TiMu";
    let mut out = Vec::new();
    let mut cursor = 0usize;
    while let Some(rel) = html[cursor..].find(MARK) {
        let start = cursor + rel;
        let next = html[start + 1..]
            .find(MARK)
            .map(|p| start + 1 + p)
            .unwrap_or(html.len());
        let chunk = &html[start..next];
        cursor = next;
        if next >= html.len() {
            // 处理完最后一块后退出
            if let Some(q) = parse_detail_chunk(chunk) {
                out.push(q);
            }
            break;
        }
        if let Some(q) = parse_detail_chunk(chunk) {
            out.push(q);
        }
    }
    out
}

fn parse_detail_chunk(chunk: &str) -> Option<RecordQuestion> {
    // 开标签必须含 singleQuesId，且带 data="数字"
    let open_end = chunk.find('>')?;
    let open_tag = &chunk[..open_end];
    if !open_tag.contains("singleQuesId") {
        return None;
    }
    let re_id = regex::Regex::new(r#"data="(\d+)""#).unwrap();
    let id = re_id.captures(open_tag)?.get(1)?.as_str().to_string();

    // 题型 + 题干
    let re_title =
        regex::RegexBuilder::new(r#"newZy_TItle">(.*?)</span>(.*?)</div>"#)
            .dot_matches_new_line(true)
            .build()
            .unwrap();
    let (type_label, title) = match re_title.captures(chunk) {
        Some(c) => (
            strip_tags(c.get(1).map(|m| m.as_str()).unwrap_or("")).trim().to_string(),
            strip_tags(c.get(2).map(|m| m.as_str()).unwrap_or("")),
        ),
        None => (String::new(), String::new()),
    };
    let title = regex::Regex::new(r"\s+")
        .unwrap()
        .replace_all(title.trim(), " ")
        .to_string();

    let extract = |label: &str| -> Option<String> {
        let patterns = [
            format!(
                r#"{label}[:：]</span>\s*<div class="fl answerCon">\s*(.*?)\s*</div>"#
            ),
            format!(
                r#"{label}[:：]\s*</span>\s*<div[^>]*class="[^"]*answerCon[^"]*"[^>]*>\s*(.*?)\s*</div>"#
            ),
            format!(r#"{label}[:：]\s*</span>\s*<span[^>]*>\s*(.*?)\s*</span>"#),
        ];
        for pat in patterns {
            let re = regex::RegexBuilder::new(&pat)
                .dot_matches_new_line(true)
                .build()
                .ok()?;
            if let Some(c) = re.captures(chunk) {
                let raw = c.get(1).map(|m| m.as_str()).unwrap_or("");
                return Some(strip_tags(raw).trim().to_string());
            }
        }
        None
    };

    let my_raw = extract("我的答案");
    let correct_raw = extract("正确答案");
    Some(RecordQuestion {
        id,
        title,
        type_label,
        my_answer: my_raw.clone().unwrap_or_default(),
        correct_answer: correct_raw.clone().unwrap_or_default(),
        parse_ok: my_raw.is_some() && correct_raw.is_some(),
    })
}

fn parse_score(html: &str) -> Option<f64> {
    let re = regex::Regex::new(r"本次成绩<i>([\d.]+)</i>分").unwrap();
    re.captures(html)?
        .get(1)?
        .as_str()
        .parse()
        .ok()
}

/// 答案归一化（对应 normalize_answer_text）。
pub fn normalize_answer_text(ans: &str) -> String {
    let re_ws = regex::Regex::new(r"\s+").unwrap();
    let s = re_ws.replace_all(ans, "").to_uppercase();
    const TRUE_SET: &[&str] = &["TRUE", "T", "1", "对", "正确", "√", "是", "YES", "Y"];
    const FALSE_SET: &[&str] = &[
        "FALSE", "F", "0", "错", "错误", "×", "X", "否", "NO", "N", "不对", "不正确",
    ];
    if TRUE_SET.contains(&s.as_str()) {
        return "TRUE".into();
    }
    if FALSE_SET.contains(&s.as_str()) {
        return "FALSE".into();
    }
    if regex::Regex::new(r"^[A-Z0-9]+$").unwrap().is_match(&s) {
        return s;
    }
    let re_prefix = regex::Regex::new(r"^[A-Z][.、:：)?）]").unwrap();
    let s = re_prefix.replace(&s, "").to_string();
    let re_punct = regex::Regex::new(r#"[，。、！？；：,.!?;:()（）\[\]【】"“”‘’\-_/\\|]"#).unwrap();
    re_punct.replace_all(&s, "").to_string()
}

fn strip_tags(s: &str) -> String {
    let re = regex::Regex::new(r"<[^>]+>").unwrap();
    re.replace_all(s, "").to_string()
}

fn short_title(title: &str) -> String {
    let t = title.trim();
    if t.chars().count() > 24 {
        let head: String = t.chars().take(24).collect();
        format!("{head}…")
    } else {
        t.to_string()
    }
}

fn json_bool(v: &Value) -> Option<bool> {
    match v {
        Value::Bool(b) => Some(*b),
        Value::Number(n) => Some(n.as_i64()? != 0),
        Value::String(s) => Some(matches!(s.as_str(), "true" | "1")),
        _ => None,
    }
}


#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_decode_questions_info() {
        let html = r#"
        <html><body>
        <form id="form1" action="/mooc-ans/work/addStudentWorkNew">
          <input type="hidden" name="workId" value="12345"/>
          <input type="hidden" name="ktoken" value="kt-abc"/>
          <input type="hidden" name="enc" value="enc-xyz"/>
          <input type="hidden" name="answerwqbid" value="ignored"/>
          <input type="hidden" name="pyFlag" value=""/>
          <div class="singleQuesId" data="111">
            <div class="TiMu" data="0">
              <div class="Zy_TItle">中国的首都是？</div>
              <ul>
                <li aria-label="A. 北京">A. 北京</li>
                <li aria-label="B. 上海">B. 上海</li>
                <li aria-label="C. 广州">C. 广州</li>
              </ul>
            </div>
          </div>
          <div class="singleQuesId" data="222">
            <div class="TiMu" data="3">
              <div class="Zy_TItle">地球是圆的</div>
            </div>
          </div>
        </form>
        </body></html>"#;
        let form = decode_questions_info(html).unwrap();
        assert_eq!(form.questions.len(), 2);
        // name 含 answer 的输入必须被跳过（answerwqbid 由代码单独补）
        assert!(form.fields.iter().all(|(k, _)| !k.contains("answer")));
        assert_eq!(form.get("workId"), Some("12345"));
        assert_eq!(form.get("ktoken"), Some("kt-abc"));

        let q0 = &form.questions[0];
        assert_eq!(q0.id, "111");
        assert_eq!(q0.q_type, "single");
        assert_eq!(q0.type_code, "0");
        assert_eq!(q0.title, "中国的首都是？");
        assert_eq!(q0.options, vec!["A. 北京", "B. 上海", "C. 广州"]);

        let q1 = &form.questions[1];
        assert_eq!(q1.q_type, "judgement");
        assert!(q1.options.is_empty());

        assert_eq!(form.answer_wqbid, "111,222,");
    }

    #[test]
    fn test_question_type() {
        assert_eq!(question_type("0"), "single");
        assert_eq!(question_type("1"), "multiple");
        assert_eq!(question_type("2"), "completion");
        assert_eq!(question_type("3"), "judgement");
        assert_eq!(question_type("4"), "shortanswer");
        assert_eq!(question_type("9"), "unknown");
    }

    #[test]
    fn test_parse_work_record_list() {
        let html = r#"
        <div class="viewNum">第1次</div><div class="viewScore">80.0分</div>
        <div class="viewNum">第2次</div><div class="viewScore">100分</div>"#;
        let records = parse_work_record_list(html);
        assert_eq!(records, vec![(1, 80.0), (2, 100.0)]);
    }

    #[test]
    fn test_parse_work_record_detail_exact() {
        let html = r#"<div class="TiMu singleQuesId" data="100">
            <div class="Zy_TItle"><div>题干</div></div>
            <span>我的答案：</span><div class="fl answerCon"> B </div>
            <span>正确答案：</span><div class="fl answerCon"> B </div>
        </div>"#;
        let qs = parse_work_record_detail(html);
        assert_eq!(qs.len(), 1);
        assert!(qs[0].parse_ok);
        assert_eq!(qs[0].my_answer, "B");
        assert_eq!(qs[0].id, "100");
    }

    #[test]
    fn test_parse_work_record_detail_variants() {
        // answerCon 带额外 class
        let html = r#"<div class="TiMu singleQuesId" data="101">
            <div class="Zy_TItle"><div>题干</div></div>
            <span>我的答案：</span><div class="fl answerCon colorDeep">A</div>
            <span>正确答案：</span><div class="fl answerCon colorGreen">B</div>
        </div>"#;
        let qs = parse_work_record_detail(html);
        assert!(qs[0].parse_ok);
        assert_eq!(qs[0].my_answer, "A");
        assert_eq!(qs[0].correct_answer, "B");

        // 答案写在 span
        let html2 = r#"<div class="TiMu singleQuesId" data="102">
            <div class="Zy_TItle"><div>题干</div></div>
            <span>我的答案：</span><span class="colorRed">true</span>
            <span>正确答案：</span><span class="colorGreen">对</span>
        </div>"#;
        let qs2 = parse_work_record_detail(html2);
        assert!(qs2[0].parse_ok);
        assert_eq!(qs2[0].my_answer, "true");
        assert_eq!(qs2[0].correct_answer, "对");
    }

    #[test]
    fn test_parse_detail_missing_answer_marks_unknown() {
        let html = r#"<div class="TiMu singleQuesId" data="103">
            <div class="Zy_TItle"><div>题干</div></div>
            <span>我的答案：</span><div class="fl answerCon">A</div>
        </div>"#;
        let qs = parse_work_record_detail(html);
        assert!(!qs[0].parse_ok);
        assert_eq!(qs[0].my_answer, "A");
        assert_eq!(qs[0].correct_answer, "");
    }

    #[test]
    fn test_parse_multiple_questions() {
        let html = r#"<div class="TiMu singleQuesId" data="1">
            <div class="Zy_TItle"><div>Q1</div></div>
            <span>我的答案：</span><div class="fl answerCon">A</div>
            <span>正确答案：</span><div class="fl answerCon">A</div>
        </div>
        <div class="TiMu singleQuesId" data="2">
            <div class="Zy_TItle"><div>Q2</div></div>
            <span>我的答案：</span><div class="fl answerCon">B</div>
            <span>正确答案：</span><div class="fl answerCon">C</div>
        </div>"#;
        let qs = parse_work_record_detail(html);
        assert_eq!(qs.len(), 2);
        assert_eq!(qs[0].id, "1");
        assert_eq!(qs[1].id, "2");
        assert_eq!(qs[1].my_answer, "B");
        assert_eq!(qs[1].correct_answer, "C");
    }

    #[test]
    fn test_normalize_answer_text() {
        // 对/错 与 true/false 归一
        assert_eq!(normalize_answer_text("true"), normalize_answer_text("对"));
        assert_eq!(normalize_answer_text("false"), normalize_answer_text("错误"));
        assert_ne!(normalize_answer_text("true"), normalize_answer_text("false"));
        // 单字母别名
        assert_eq!(normalize_answer_text("T"), "TRUE");
        assert_eq!(normalize_answer_text("F"), "FALSE");
        assert_eq!(normalize_answer_text("1"), "TRUE");
        assert_eq!(normalize_answer_text("0"), "FALSE");
        assert_eq!(normalize_answer_text("Y"), "TRUE");
        assert_eq!(normalize_answer_text("N"), "FALSE");
        assert_eq!(normalize_answer_text("X"), "FALSE");
        // 纯字母答案不能被前缀剥离破坏
        assert_eq!(normalize_answer_text("B"), "B");
        assert_eq!(normalize_answer_text("a"), "A");
        assert_eq!(normalize_answer_text("10"), "10");
        // 字母前缀剥离
        assert_eq!(
            normalize_answer_text("B. 按 ESC 键"),
            normalize_answer_text("按ESC键")
        );
        // 同格式多选
        assert_eq!(normalize_answer_text("A、B、C"), normalize_answer_text("A、B、C"));
        assert_eq!(normalize_answer_text("A,B,C"), normalize_answer_text("ABC"));
        // 空
        assert_eq!(normalize_answer_text(""), "");
    }

    #[test]
    fn test_parse_score() {
        assert_eq!(parse_score("本次成绩<i>88.0</i>分"), Some(88.0));
        assert_eq!(parse_score("没有成绩"), None);
    }

    #[test]
    fn test_extract_title_with_img() {
        let html = r#"<div class="Zy_TItle">请看图<img src="https://x/a.png"/> 回答问题</div>"#;
        let doc = Html::parse_fragment(html);
        let sel = Selector::parse("div.Zy_TItle").unwrap();
        let el = doc.select(&sel).next().unwrap();
        let title = extract_title(&el, None);
        assert_eq!(title, "请看图<img src=\"https://x/a.png\"> 回答问题");
    }
}

#[cfg(test)]
mod submit_tests {
    use super::*;

    fn sample_form() -> WorkForm {
        let html = r#"
        <form>
          <input type="hidden" name="workId" value="12345"/>
          <input type="hidden" name="workAnswerId" value="99"/>
          <input type="hidden" name="cpi" value="77"/>
          <input type="hidden" name="pyFlag" value="stale"/>
          <div class="singleQuesId" data="11">
            <div class="TiMu" data="0">
              <div class="Zy_TItle">中国的首都是？</div>
              <ul>
                <li aria-label="A. 北京">A. 北京</li>
                <li aria-label="B. 上海">B. 上海</li>
              </ul>
            </div>
          </div>
          <div class="singleQuesId" data="22">
            <div class="TiMu" data="3">
              <div class="Zy_TItle">地球是圆的</div>
            </div>
          </div>
        </form>"#;
        decode_questions_info(html).unwrap()
    }

    #[test]
    fn test_build_submit_fields_submit_mode() {
        let form = sample_form();
        let answers = vec![
            ("11".to_string(), "A".to_string()),
            ("22".to_string(), "true".to_string()),
        ];
        let hits = vec![true, true];
        let fields = build_submit_fields(&form, &answers, &hits, "");
        let get = |k: &str| fields.iter().find(|(n, _)| n == k).map(|(_, v)| v.as_str());

        assert_eq!(get("answerwqbid"), Some("11,22,"));
        assert_eq!(get("pyFlag"), Some(""));
        assert_eq!(get("answer11"), Some("A"));
        assert_eq!(get("answertype11"), Some("0"));
        assert_eq!(get("answer22"), Some("true"));
        assert_eq!(get("answertype22"), Some("3"));
        // 页面原有字段保留
        assert_eq!(get("workId"), Some("12345"));
        assert_eq!(get("workAnswerId"), Some("99"));
    }

    #[test]
    fn test_build_submit_fields_save_mode_blanks_random() {
        let form = sample_form();
        // 第 2 题没搜到（随机作答）→ 只保存模式下必须留空
        let answers = vec![
            ("11".to_string(), "A".to_string()),
            ("22".to_string(), "false".to_string()),
        ];
        let hits = vec![true, false];
        let fields = build_submit_fields(&form, &answers, &hits, "1");
        let get = |k: &str| fields.iter().find(|(n, _)| n == k).map(|(_, v)| v.as_str());
        assert_eq!(get("pyFlag"), Some("1"));
        assert_eq!(get("answer11"), Some("A"));
        assert_eq!(get("answer22"), Some(""));
    }

    #[test]
    fn test_decode_and_fill_end_to_end() {
        use crate::core::tiku::{fill_answer, TikuConfig};
        let form = sample_form();
        let cfg = TikuConfig::default();
        // 题库答案"北京"→ 选项 A
        let (v, hit) = fill_answer(&form.questions[0], Some("北京"), &cfg);
        assert_eq!(v, "A");
        assert!(hit);
        // 判断题
        let (v, hit) = fill_answer(&form.questions[1], Some("对"), &cfg);
        assert_eq!(v, "true");
        assert!(hit);
    }
}

/// 端到端 mock 测试：起一个本地 HTTP 服务器模拟学习通测验接口，
/// 用真实代码路径跑「取题 → 搜题（TikuAdapter）→ 填答 → 提交 → 查成绩」。
#[cfg(test)]
mod e2e_mock_tests {
    use super::*;
    use crate::core::events::{Emitter, PauseFlag, StopHandle};
    use crate::core::tiku::{Tiku, TikuConfig};
    use std::collections::HashMap;
    use std::io::{Read, Write};
    use std::sync::atomic::{AtomicBool, Ordering};
    use std::sync::{Arc, Mutex};

    const WORK_HTML: &str = r#"<html><body>
<form id="form1" action="/mooc-ans/work/addStudentWorkNew">
  <input type="hidden" name="workId" value="555"/>
  <input type="hidden" name="workAnswerId" value="9"/>
  <input type="hidden" name="cpi" value="77"/>
  <input type="hidden" name="pyFlag" value="stale"/>
  <div class="singleQuesId" data="1">
    <div class="TiMu" data="0">
      <div class="Zy_TItle">中国的首都是哪里？</div>
      <ul>
        <li aria-label="A. 北京">A. 北京</li>
        <li aria-label="B. 上海">B. 上海</li>
        <li aria-label="C. 广州">C. 广州</li>
      </ul>
    </div>
  </div>
  <div class="singleQuesId" data="2">
    <div class="TiMu" data="1">
      <div class="Zy_TItle">以下哪些是直辖市？</div>
      <ul>
        <li aria-label="A. 北京">A. 北京</li>
        <li aria-label="B. 上海">B. 上海</li>
        <li aria-label="C. 广州">C. 广州</li>
      </ul>
    </div>
  </div>
  <div class="singleQuesId" data="3">
    <div class="TiMu" data="3">
      <div class="Zy_TItle">地球是圆的</div>
    </div>
  </div>
</form></body></html>"#;

    const RECORD_LIST_HTML: &str =
        r#"<div class="viewNum">第1次</div><div class="viewScore">100分</div>"#;

    const RECORD_DETAIL_HTML: &str = r#"
<div class="TiMu singleQuesId" data="1">
  <div class="Zy_TItle"><span class="newZy_TItle">【单选题】</span>中国的首都是哪里？</div>
  <span>我的答案：</span><div class="fl answerCon">A</div>
  <span>正确答案：</span><div class="fl answerCon">A</div>
</div>
<div class="TiMu singleQuesId" data="2">
  <div class="Zy_TItle"><span class="newZy_TItle">【多选题】</span>以下哪些是直辖市？</div>
  <span>我的答案：</span><div class="fl answerCon">AB</div>
  <span>正确答案：</span><div class="fl answerCon">AB</div>
</div>
<div class="TiMu singleQuesId" data="3">
  <div class="Zy_TItle"><span class="newZy_TItle">【判断题】</span>地球是圆的</div>
  <span>我的答案：</span><div class="fl answerCon">true</div>
  <span>正确答案：</span><div class="fl answerCon">true</div>
</div>"#;

    struct MockServer {
        base: String,
        submitted: Arc<Mutex<Vec<String>>>,
        tiku_hits: Arc<Mutex<Vec<String>>>,
        shutdown: Arc<AtomicBool>,
    }

    fn find_sub(hay: &[u8], needle: &[u8]) -> Option<usize> {
        hay.windows(needle.len()).position(|w| w == needle)
    }

    fn read_request(stream: &mut std::net::TcpStream) -> (String, String) {
        let mut buf = Vec::new();
        let mut tmp = [0u8; 4096];
        let (mut head_end, mut content_len) = (None, 0usize);
        loop {
            let n = stream.read(&mut tmp).unwrap_or(0);
            if n == 0 {
                break;
            }
            buf.extend_from_slice(&tmp[..n]);
            if head_end.is_none() {
                if let Some(pos) = find_sub(&buf, b"\r\n\r\n") {
                    head_end = Some(pos);
                    let head = String::from_utf8_lossy(&buf[..pos]).to_ascii_lowercase();
                    content_len = head
                        .lines()
                        .find_map(|l| l.strip_prefix("content-length:"))
                        .and_then(|v| v.trim().parse().ok())
                        .unwrap_or(0);
                }
            }
            if let Some(pos) = head_end {
                if buf.len() >= pos + 4 + content_len {
                    break;
                }
            }
        }
        let pos = head_end.unwrap_or(buf.len());
        let head = String::from_utf8_lossy(&buf[..pos]).to_string();
        let path = head
            .lines()
            .next()
            .and_then(|l| l.split_whitespace().nth(1))
            .unwrap_or("/")
            .to_string();
        let body = String::from_utf8_lossy(&buf[(pos + 4).min(buf.len())..]).to_string();
        (path, body)
    }

    fn respond(stream: &mut std::net::TcpStream, status: &str, body: &str) {
        let resp = format!(
            "HTTP/1.1 {status}\r\nContent-Type: text/html; charset=utf-8\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
            body.as_bytes().len()
        );
        let _ = stream.write_all(resp.as_bytes());
        let _ = stream.flush();
    }

    fn start_mock() -> MockServer {
        let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        listener.set_nonblocking(true).unwrap();
        let base = format!("http://{}", listener.local_addr().unwrap());
        let submitted = Arc::new(Mutex::new(Vec::new()));
        let tiku_hits = Arc::new(Mutex::new(Vec::new()));
        let shutdown = Arc::new(AtomicBool::new(false));

        let (sub2, hit2, sd2) = (submitted.clone(), tiku_hits.clone(), shutdown.clone());
        std::thread::spawn(move || {
            while !sd2.load(Ordering::Relaxed) {
                match listener.accept() {
                    Ok((mut stream, _)) => {
                        let (path, body) = read_request(&mut stream);
                        if path.starts_with("/mooc-ans/api/work") {
                            respond(&mut stream, "200 OK", WORK_HTML);
                        } else if path.starts_with("/mooc-ans/work/addStudentWorkNew") {
                            sub2.lock().unwrap().push(body);
                            respond(&mut stream, "200 OK", r#"{"status":true,"msg":"ok"}"#);
                        } else if path.starts_with("/mooc-ans/work/record-list") {
                            respond(&mut stream, "200 OK", RECORD_LIST_HTML);
                        } else if path.starts_with("/mooc-ans/work/record-detail") {
                            respond(&mut stream, "200 OK", RECORD_DETAIL_HTML);
                        } else if path.starts_with("/tiku") {
                            hit2.lock().unwrap().push(body.clone());
                            let v: serde_json::Value =
                                serde_json::from_str(&body).unwrap_or_default();
                            let question = v.get("question").and_then(|q| q.as_str()).unwrap_or("");
                            let best: Vec<&str> = if question.contains("直辖市") {
                                vec!["北京", "上海"]
                            } else if question.contains("地球是圆的") {
                                vec!["正确"]
                            } else {
                                vec!["北京"]
                            };
                            let json = serde_json::json!({"answer": {"bestAnswer": best}});
                            respond(&mut stream, "200 OK", &json.to_string());
                        } else {
                            respond(&mut stream, "404 Not Found", "nf");
                        }
                    }
                    Err(ref e) if e.kind() == std::io::ErrorKind::WouldBlock => {
                        std::thread::sleep(std::time::Duration::from_millis(5));
                    }
                    Err(_) => break,
                }
            }
        });

        MockServer {
            base,
            submitted,
            tiku_hits,
            shutdown,
        }
    }

    fn parse_form(body: &str) -> HashMap<String, String> {
        body.split('&')
            .filter_map(|kv| kv.split_once('='))
            .map(|(k, v)| (k.to_string(), percent_decode(v)))
            .collect()
    }

    fn percent_decode(s: &str) -> String {
        let bytes = s.as_bytes();
        let mut out = Vec::new();
        let mut i = 0;
        while i < bytes.len() {
            match bytes[i] {
                b'%' if i + 2 < bytes.len() => {
                    let hex = std::str::from_utf8(&bytes[i + 1..i + 3]).unwrap_or("");
                    if let Ok(b) = u8::from_str_radix(hex, 16) {
                        out.push(b);
                        i += 3;
                        continue;
                    }
                    out.push(bytes[i]);
                    i += 1;
                }
                b'+' => {
                    out.push(b' ');
                    i += 1;
                }
                b => {
                    out.push(b);
                    i += 1;
                }
            }
        }
        String::from_utf8_lossy(&out).to_string()
    }

    #[test]
    fn test_study_work_end_to_end_with_mock_server() {
        let mock = start_mock();
        // 环境变量是进程级的；本测试独占使用（其他测试不碰 work 端点）
        unsafe {
            std::env::set_var("FXT_MOCK_BASE", &mock.base);
        }

        let rt = tokio::runtime::Runtime::new().unwrap();
        let result = rt.block_on(async {
            let session = std::sync::Arc::new(crate::core::session::CxSession::new().unwrap());
            let data_dir = std::env::temp_dir().join("fxt-e2e-tiku-cache");
            let cfg = TikuConfig {
                enabled: true,
                providers: "TikuAdapter".into(),
                adapter_url: format!("{}/tiku", mock.base),
                submit: true,
                cover_rate: 0.9,
                delay: 0.0,
                ..Default::default()
            };
            let tiku = Tiku::new(cfg.clone(), &data_dir).expect("题库应可用");

            let course = crate::core::runner::CourseRef {
                course_id: "100".into(),
                clazz_id: "200".into(),
                cpi: "300".into(),
            };
            let job = crate::core::decode::CxJob {
                job_type: crate::core::decode::JobType::WorkId,
                jobid: "work-555".into(),
                name: String::new(),
                otherinfo: String::new(),
                mid: String::new(),
                objectid: String::new(),
                aid: String::new(),
                play_time_ms: 0,
                rt: String::new(),
                video_double_speed: true,
                att_duration: String::new(),
                att_duration_enc: String::new(),
                face_capture_enc: String::new(),
                jtoken: String::new(),
                enc: "enc-x".into(),
            };
            let info = crate::core::decode::JobInfo {
                ktoken: "kt".into(),
                knowledgeid: "888".into(),
                cpi: "300".into(),
                report_time_interval: 60,
                school_double_speed: true,
            };
            let stop = StopHandle::new();
            let pause = PauseFlag::new();
            let emit = Emitter::new(std::sync::Arc::new(|_| {}));
            let mut rollback = 0u32;

            study_work(
                &session,
                &tiku,
                &cfg,
                &course.course_id,
                &course.clazz_id,
                &course.cpi,
                &job,
                &info,
                &mut rollback,
                &stop.token(),
                &pause.token(),
                &emit,
            )
            .await
        });

        // 清理环境变量
        unsafe {
            std::env::remove_var("FXT_MOCK_BASE");
        }
        mock.shutdown.store(true, Ordering::Relaxed);

        match result {
            Ok(WorkResult::Done {
                total,
                found,
                submitted,
                score,
            }) => {
                assert_eq!(total, 3, "应识别 3 道题");
                assert_eq!(found, 3, "题库应命中 3 道题");
                assert!(submitted, "应提交");
                assert_eq!(score, Some(100.0), "应判 100 分");
            }
            other => panic!("端到端结果异常: {other:?}"),
        }

        // 校验提交表单内容
        let bodies = mock.submitted.lock().unwrap();
        assert_eq!(bodies.len(), 1, "应只提交一次");
        let form = parse_form(&bodies[0]);
        assert_eq!(form.get("answerwqbid").map(|s| s.as_str()), Some("1,2,3,"));
        assert_eq!(
            form.get("pyFlag").map(|s| s.as_str()),
            Some(""),
            "应走提交模式"
        );
        assert_eq!(form.get("answer1").map(|s| s.as_str()), Some("A"));
        assert_eq!(form.get("answer2").map(|s| s.as_str()), Some("AB"));
        assert_eq!(form.get("answer3").map(|s| s.as_str()), Some("true"));
        assert_eq!(form.get("answertype2").map(|s| s.as_str()), Some("1"));

        // 题库确实被查询过（3 道题各一次）
        assert_eq!(mock.tiku_hits.lock().unwrap().len(), 3, "3 道题都应查题库");
    }
}
