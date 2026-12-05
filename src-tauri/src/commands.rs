//! Tauri 命令层 —— 前端通过 `invoke()` 调用这些函数。

use std::path::PathBuf;
use std::sync::{Arc, Mutex};

use serde::{Deserialize, Serialize};
use tauri::{AppHandle, State};

use crate::config::AppConfig;
use crate::core::engine::{Engine, TaskConfig};
use crate::core::error::CxError;
use crate::core::login::{self, QrStatus};
use crate::core::session::CxSession;
use crate::core::tiku::{DirectOutcome, Question, Tiku};

/// 全局应用状态。
pub struct AppState {
    pub session: Arc<CxSession>,
    pub config: Mutex<AppConfig>,
    pub engine: Engine,
    pub data_dir: PathBuf,
    /// WebView2 用户数据目录（内嵌登录窗口与其共用，保证 cookie 互通）
    pub webview_data_dir: Option<PathBuf>,
}

impl AppState {
    fn cookies_path(&self) -> PathBuf {
        self.data_dir.join("cookies.json")
    }

    pub fn save_cookies(&self) {
        let path = self.cookies_path();
        let json = serde_json::to_string_pretty(&self.session.export_cookies()).unwrap_or_default();
        let _ = std::fs::write(path, json);
    }

    pub fn task_config(&self) -> TaskConfig {
        let cfg = self.config.lock().unwrap();
        TaskConfig {
            speed: cfg.speed,
            end_thre: cfg.end_threshold,
            limit_minutes: cfg.limit_minutes,
        }
    }

    /// 按当前配置构建题库（未启用/配置不完整时返回 None）。
    pub fn build_tiku(&self) -> Option<Tiku> {
        let cfg = self.config.lock().unwrap().tiku.clone();
        Tiku::new(cfg, &self.data_dir)
    }
}

/// 登录状态。
#[derive(Serialize)]
pub struct LoginState {
    pub logged_in: bool,
    pub uid: Option<String>,
}

/// 课程条目。
#[derive(Serialize, Deserialize)]
pub struct CourseItem {
    pub name: String,
    pub id: String,
}

/// 扫码状态。
#[derive(Serialize)]
#[serde(tag = "status", rename_all = "snake_case")]
pub enum QrPoll {
    Waiting,
    Scanned { msg: String },
    Success,
}

fn err_to_string(e: CxError) -> String {
    serde_json::json!({ "kind": e.kind(), "message": e.to_string() }).to_string()
}

// ---------------- 登录 ----------------

#[tauri::command]
pub fn get_login_state(state: State<'_, AppState>) -> LoginState {
    LoginState {
        logged_in: state.session.is_logged_in(),
        uid: state.session.uid(),
    }
}

#[tauri::command]
pub async fn login_with_password(
    state: State<'_, AppState>,
    username: String,
    password: String,
) -> std::result::Result<(), String> {
    login::login_password(&state.session, &username, &password)
        .await
        .map_err(err_to_string)?;
    state.save_cookies();
    Ok(())
}

/// 主窗口直接导航到超星登录页（网页里完成账密/扫码/滑块验证），
/// 成功后自动抓 cookie 并导航回应用；前端监听 browser-login-success 事件。
/// 依赖 WebView2 CookieManager，仅 Windows 实现；macOS 上前端直接隐藏该入口。
#[cfg(windows)]
#[tauri::command]
pub fn open_browser_login(app: tauri::AppHandle, state: State<'_, AppState>) -> std::result::Result<(), String> {
    let udf = state
        .webview_data_dir
        .clone()
        .ok_or_else(|| "内部错误：webview 数据目录未记录".to_string())?;
    crate::core::browser_login::start_browser_login(&app, udf).map_err(err_to_string)
}

/// macOS 桩：没有 WebView2。扫码登录完全覆盖需求，前端已隐藏该入口，兜底提示。
#[cfg(not(windows))]
#[tauri::command]
pub fn open_browser_login() -> std::result::Result<(), String> {
    Err("浏览器登录暂只支持 Windows，请用「扫码登录」～".to_string())
}

#[tauri::command]
pub async fn qr_login_start(state: State<'_, AppState>) -> std::result::Result<serde_json::Value, String> {
    let (token, img) = login::qr_start(&state.session).await.map_err(err_to_string)?;
    Ok(serde_json::json!({ "qrToken": token, "img": img }))
}

#[tauri::command]
pub async fn qr_login_poll(
    state: State<'_, AppState>,
    qr_token: String,
) -> std::result::Result<QrPoll, String> {
    match login::qr_poll(&state.session, &qr_token).await {
        Ok(QrStatus::Waiting) => Ok(QrPoll::Waiting),
        Ok(QrStatus::Scanned(msg)) => Ok(QrPoll::Scanned { msg }),
        Ok(QrStatus::Success) => {
            state.save_cookies();
            Ok(QrPoll::Success)
        }
        // 过期/出错都把错误透传给前端：前端据此自动刷新二维码
        // （此前把 QrExpired 吞成 Waiting，会导致过期二维码一直挂着不刷新）
        Err(e) => Err(err_to_string(e)),
    }
}

#[tauri::command]
pub fn logout(app: AppHandle, state: State<'_, AppState>) {
    state.session.logout();
    let _ = std::fs::remove_file(state.cookies_path());
    state.engine.stop_all(&app); // 含关闭播放器窗口
}

#[tauri::command]
pub async fn restore_login(state: State<'_, AppState>) -> std::result::Result<bool, String> {
    let path = state.cookies_path();
    if !path.exists() {
        return Ok(false);
    }
    let raw = std::fs::read_to_string(&path).unwrap_or_default();
    let Ok(cookies) = serde_json::from_str::<serde_json::Value>(&raw) else {
        return Ok(false);
    };
    match login::restore_session(&state.session, cookies).await {
        Ok(()) => Ok(true),
        Err(_) => Ok(false),
    }
}

// ---------------- 课程 ----------------

#[tauri::command]
pub async fn get_courses(
    app: AppHandle,
    state: State<'_, AppState>,
) -> std::result::Result<serde_json::Value, String> {
    if !state.session.is_logged_in() {
        let _ = tauri::Emitter::emit(&app, "session-expired", ());
        return Err(err_to_string(CxError::NotLoggedIn));
    }
    let list = match crate::core::courses::get_course_list(&state.session).await {
        Ok(list) => list,
        Err(e) => {
            // 服务器判定登录失效（cookies 过期）：广播给前端回登录页
            if matches!(e, CxError::NotLoggedIn) {
                let _ = tauri::Emitter::emit(&app, "session-expired", ());
            }
            return Err(err_to_string(e));
        }
    };
    let courses: Vec<CourseItem> = list
        .into_iter()
        .map(|(name, id)| CourseItem { name, id })
        .collect();
    Ok(serde_json::json!({ "courses": courses }))
}

/// 课程入队（串行刷课：按传入顺序一门一门刷）。返回入队失败的 ID（重复）。
///
/// ⚠️ 必须保持 async：Tauri 的同步命令跑在主线程，而入队后可能触发
/// 播放器窗口创建（hybrid 自动切换）——绝不能阻塞主线程（UI 会整体冻死，
/// 退出登录/关闭窗口全部无响应，2026-11-22 事故）。
#[tauri::command]
pub async fn start_courses(
    app: AppHandle,
    state: State<'_, AppState>,
    courses: Vec<CourseItem>,
) -> std::result::Result<Vec<String>, String> {
    if !state.session.is_logged_in() {
        return Err(err_to_string(CxError::NotLoggedIn));
    }
    let cfg = state.task_config();
    let courses: Vec<(String, String)> = courses
        .into_iter()
        .map(|c| (c.id, c.name))
        .collect();
    Ok(state
        .engine
        .enqueue(app, state.session.clone(), courses, cfg))
}

/// 停止指定课程：正在刷的 -> 跳到下一门；排队中的 -> 移出队列。
#[tauri::command]
pub fn stop_course(app: AppHandle, state: State<'_, AppState>, course_id: String) -> bool {
    state.engine.stop(&app, &course_id)
}

/// 停止全部：清空队列 + 停止当前课程（含关闭播放器窗口）。
#[tauri::command]
pub fn stop_all_courses(app: AppHandle, state: State<'_, AppState>) {
    state.engine.stop_all(&app)
}

/// 正在刷的课程 ID。
#[tauri::command]
pub fn get_running(state: State<'_, AppState>) -> Vec<String> {
    state.engine.running_ids()
}

/// 队列状态：当前课程 + 排队课程 + 是否暂停。
#[tauri::command]
pub fn get_queue_state(state: State<'_, AppState>) -> crate::core::engine::QueueState {
    state.engine.queue_state()
}

/// 暂停/继续刷课（当前视频冻结进度，队列不开下一门）。
#[tauri::command]
pub fn set_queue_paused(app: AppHandle, state: State<'_, AppState>, paused: bool) {
    state.engine.set_paused(&app, paused)
}

/// 清空排队中的课程（不影响正在刷的）。
#[tauri::command]
pub fn clear_queue(app: AppHandle, state: State<'_, AppState>) {
    state.engine.clear_queue(&app)
}

// ---------------- 题库 ----------------

/// 题库连通性测试：用一道真实常见题直查（不走缓存），
/// 并区分"搜到答案 / 题库可用但未收录示例题 / 额度流控 / 完全不可达"。
#[tauri::command]
pub async fn test_tiku(
    state: State<'_, AppState>,
) -> std::result::Result<serde_json::Value, String> {
    let tiku = state
        .build_tiku()
        .ok_or_else(|| "自动答题未启用或题库配置不完整（请检查 provider 与 token/key）".to_string())?;
    let providers = tiku
        .provider_names()
        .iter()
        .map(|s| s.to_string())
        .collect::<Vec<_>>();
    // 示例题用真实常见题（题库普遍收录），比自造的"1+1"更能验证连通性
    let q = Question {
        id: "selftest".into(),
        title: "中国的首都是哪里？".into(),
        options: vec![
            "A. 北京".into(),
            "B. 上海".into(),
            "C. 广州".into(),
            "D. 深圳".into(),
        ],
        q_type: "single".into(),
        type_code: "0".into(),
    };
    match tiku.query_direct(&q).await {
        DirectOutcome::Hit { answer, provider } => Ok(serde_json::json!({
            "ok": true,
            "providers": providers,
            "provider": provider,
            "answer": answer,
        })),
        // 题库有正常响应但没这道题：配置/网络没问题，属于命中率问题
        DirectOutcome::Responded { provider } => Ok(serde_json::json!({
            "ok": true,
            "providers": providers,
            "provider": provider,
            "note": "no_answer",
        })),
        DirectOutcome::Throttled { provider, message } => Ok(serde_json::json!({
            "ok": false,
            "providers": providers,
            "provider": provider,
            "reason": "throttled",
            "message": message,
        })),
        DirectOutcome::Unavailable { detail } => Ok(serde_json::json!({
            "ok": false,
            "providers": providers,
            "reason": "unreachable",
            "message": if detail.is_empty() {
                "题库没有返回任何可用内容（网络异常或配置有误）".to_string()
            } else {
                detail
            },
        })),
    }
}

/// 真站点只读自检：找一门课里的第一个章节测验，取题 + 字体解密 + 题库查询，
/// **绝不提交**（用于验证真实页面解析/答题链路是否正常）。
#[tauri::command]
pub async fn diagnose_quiz(
    state: State<'_, AppState>,
) -> std::result::Result<serde_json::Value, String> {
    if !state.session.is_logged_in() {
        return Err(err_to_string(CxError::NotLoggedIn));
    }
    let tiku = state
        .build_tiku()
        .ok_or_else(|| "自动答题未启用或题库配置不完整".to_string())?;
    let emit = crate::core::events::Emitter::new(std::sync::Arc::new(|_| {}));
    match crate::core::work::find_and_preview_quiz(
        &state.session,
        &tiku,
        tiku.config(),
        2,
        8,
        &emit,
    )
    .await
    {
        Ok(Some(pv)) => Ok(serde_json::json!({
            "found": true,
            "course": pv.course,
            "chapter": pv.chapter,
            "count": pv.questions.len(),
            "hit": pv.questions.iter().filter(|q| q.from_bank).count(),
            "questions": pv.questions,
        })),
        Ok(None) => Ok(serde_json::json!({
            "found": false,
            "message": "前 2 门课、每门前 8 个未完成小节里都没有找到章节测验（可能课程没有测验或都已做完）",
        })),
        Err(e) => Err(err_to_string(e)),
    }
}

// ---------------- 配置 ----------------

#[tauri::command]
pub fn get_config(state: State<'_, AppState>) -> AppConfig {
    state.config.lock().unwrap().clone()
}

#[tauri::command]
pub fn save_config(state: State<'_, AppState>, config: AppConfig) {
    *state.config.lock().unwrap() = config.clone();
    let _ = config.save(&state.data_dir);
}

// ---------------- 杂项 ----------------

/// 测试核心加密逻辑的自检。
#[tauri::command]
pub fn self_test() -> bool {
    // 登录 AES 往返 + 心跳 enc 已知向量（与 node crypto 交叉验证值）
    let ct = crate::core::crypto::aes_encrypt_cx("test");
    let ok_aes = crate::core::crypto::aes_decrypt_cx(&ct)
        .map(|s| s == "test")
        .unwrap_or(false);
    let ok_enc = crate::core::crypto::video_enc("123", "456", "job-1", "obj1", 30, 100)
        == "70c69470ec24156c80992000dc915bf0";
    ok_aes && ok_enc
}

/// 数据目录路径（前端展示"日志/数据保存位置"）。
#[tauri::command]
pub fn get_data_dir(state: State<'_, AppState>) -> String {
    state.data_dir.to_string_lossy().to_string()
}
