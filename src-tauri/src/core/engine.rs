//! 课程任务调度引擎：课程串行队列（一次只刷一门，防风控），转发进度事件到前端。
//!
//! 与 FZHS 相同的调度语义：`start_courses` 只是入队，监督任务逐门执行——
//! 当前课程刷完（或被跳过）后才自动开始队列里的下一门。

use std::sync::{Arc, Mutex};

use serde::Serialize;
use serde_json::json;
use tauri::{AppHandle, Emitter as _, Manager as _};

use super::error::{Result, CxError};
use super::events::{CourseEvent, Emitter, PauseFlag, PauseToken, StopHandle, StopToken};
use super::runner::CxRunner;
use super::session::CxSession;
use crate::commands::AppState;

/// 队列中的一门课程。
#[derive(Debug, Clone, Serialize)]
pub struct QueuedCourse {
    pub id: String,
    pub name: String,
}

/// 单个刷课任务的运行配置。
#[derive(Debug, Clone)]
pub struct TaskConfig {
    /// 倍速（<= 0 = 平台最高）
    pub speed: f64,
    /// 完成阈值
    pub end_thre: f64,
    /// 单课时限（分钟，0 = 不限）
    pub limit_minutes: u64,
}

/// 队列快照（发给前端 / 供命令查询）。
#[derive(Debug, Clone, Serialize)]
pub struct QueueState {
    pub current: Option<QueuedCourse>,
    pub pending: Vec<QueuedCourse>,
    pub paused: bool,
    /// 一次性通知码（如 captcha_cleared），通常为 null
    pub notice: Option<String>,
}

/// 引擎共享状态的引用克隆（监督任务持有）。
#[derive(Clone)]
struct QueueRefs {
    current: Arc<Mutex<Option<(QueuedCourse, Arc<StopHandle>)>>>,
    queue: Arc<Mutex<Vec<QueuedCourse>>>,
    paused: PauseFlag,
}

impl QueueRefs {
    fn snapshot(&self, notice: Option<String>) -> QueueState {
        let current = self
            .current
            .lock()
            .unwrap()
            .as_ref()
            .map(|(c, _)| c.clone());
        let pending = self.queue.lock().unwrap().clone();
        QueueState {
            current,
            pending,
            paused: self.paused.is_paused(),
            notice,
        }
    }

    fn emit(&self, app: &AppHandle, notice: Option<String>) {
        let _ = app.emit("queue-state", self.snapshot(notice));
    }
}

/// 引擎状态：串行课程队列。
pub struct Engine {
    refs: QueueRefs,
    supervisor_alive: Arc<Mutex<bool>>,
}

impl Default for Engine {
    fn default() -> Self {
        Self::new()
    }
}

impl Engine {
    pub fn new() -> Self {
        Self {
            refs: QueueRefs {
                current: Arc::new(Mutex::new(None)),
                queue: Arc::new(Mutex::new(Vec::new())),
                paused: PauseFlag::new(),
            },
            supervisor_alive: Arc::new(Mutex::new(false)),
        }
    }

    pub fn queue_state(&self) -> QueueState {
        self.refs.snapshot(None)
    }

    /// 正在刷的课程 ID（不含排队中的）。
    pub fn running_ids(&self) -> Vec<String> {
        let mut ids = Vec::new();
        if let Some((c, _)) = self.refs.current.lock().unwrap().as_ref() {
            ids.push(c.id.clone());
        }
        ids
    }

    /// 课程入队（按传入顺序串行执行）。返回入队失败的课程 ID（重复）。
    pub fn enqueue(
        &self,
        app: AppHandle,
        session: Arc<CxSession>,
        courses: Vec<(String, String)>,
        cfg: TaskConfig,
    ) -> Vec<String> {
        let mut failed = Vec::new();
        {
            let mut queue = self.refs.queue.lock().unwrap();
            let cur_id = self
                .refs
                .current
                .lock()
                .unwrap()
                .as_ref()
                .map(|(c, _)| c.id.clone());
            for (id, name) in courses {
                if cur_id.as_deref() == Some(id.as_str()) || queue.iter().any(|c| c.id == id) {
                    failed.push(id);
                    continue;
                }
                queue.push(QueuedCourse { id, name });
            }
        }
        self.refs.emit(&app, None);
        self.spawn_supervisor(app, session, cfg);
        failed
    }

    /// 停止指定课程：正在刷 -> 停止并跳到下一门；排队中 -> 移出队列。
    pub fn stop(&self, app: &AppHandle, course_id: &str) -> bool {
        {
            let cur = self.refs.current.lock().unwrap();
            if let Some((c, handle)) = cur.as_ref() {
                if c.id == course_id {
                    handle.stop();
                    return true;
                }
            }
        }
        let removed = {
            let mut queue = self.refs.queue.lock().unwrap();
            let before = queue.len();
            queue.retain(|c| c.id != course_id);
            queue.len() != before
        };
        if removed {
            self.refs.emit(app, None);
        }
        removed
    }

    /// 停止全部：清空队列 + 停止当前课程 + 关闭播放器窗口，并解除暂停。
    pub fn stop_all(&self, app: &AppHandle) {
        self.refs.queue.lock().unwrap().clear();
        self.refs.paused.set(false);
        if let Some((_, handle)) = self.refs.current.lock().unwrap().as_ref() {
            handle.stop();
        }
        super::hybrid::close_player(app);
        self.refs.emit(app, None);
    }

    /// 暂停/继续：暂停时当前视频冻结进度，队列不开下一门。
    pub fn set_paused(&self, app: &AppHandle, paused: bool) {
        self.refs.paused.set(paused);
        self.refs.emit(app, None);
    }

    /// 清空排队中的课程（不影响正在刷的）。
    pub fn clear_queue(&self, app: &AppHandle) {
        self.refs.queue.lock().unwrap().clear();
        self.refs.emit(app, None);
    }

    /// 启动监督任务：逐门取出队列课程执行；没有课程或遇到账号限制时结束。
    fn spawn_supervisor(&self, app: AppHandle, session: Arc<CxSession>, cfg: TaskConfig) {
        {
            let mut alive = self.supervisor_alive.lock().unwrap();
            if *alive {
                return;
            }
            *alive = true;
        }
        let refs = self.refs.clone();
        let alive = self.supervisor_alive.clone();

        tauri::async_runtime::spawn(async move {
            loop {
                // 暂停中不开新课程（等恢复）
                refs.paused.token().wait_resume().await;
                // 取队首：按用户拖拽的顺序先刷排在前面的课
                //（此前误用 Vec::pop 变成后进先出，用户排的 1 号反而最后刷）
                let next = {
                    let mut queue = refs.queue.lock().unwrap();
                    if queue.is_empty() {
                        None
                    } else {
                        Some(queue.remove(0))
                    }
                };
                let Some(course) = next else {
                    break;
                };
                let stop_handle = Arc::new(StopHandle::new());
                {
                    let mut cur = refs.current.lock().unwrap();
                    if cur.is_some() {
                        // 不应发生：上一个任务尚未清理。放回队列，退出监督。
                        refs.queue.lock().unwrap().insert(0, course);
                        break;
                    }
                    *cur = Some((course.clone(), stop_handle.clone()));
                }
                refs.emit(&app, None);

                // 每门课开始前重读配置：改倍速等设置对下一门课即时生效
                let cfg_now = app
                    .try_state::<AppState>()
                    .map(|s| s.task_config())
                    .unwrap_or_else(|| cfg.clone());

                let result = run_one_course(
                    app.clone(),
                    session.clone(),
                    course.clone(),
                    cfg_now,
                    stop_handle.token(),
                    refs.paused.token(),
                )
                .await;

                *refs.current.lock().unwrap() = None;
                match result {
                    // 账号受限：清空排队课程并停止调度，等用户人工处理
                    Err(CxError::Captcha) => {
                        refs.queue.lock().unwrap().clear();
                        refs.emit(&app, Some("captcha_cleared".to_string()));
                        break;
                    }
                    _ => {
                        refs.emit(&app, None);
                    }
                }
            }
            *alive.lock().unwrap() = false;
            refs.emit(&app, None);
        });
    }
}

/// 执行一门课程（阻塞到课程结束），返回课程最终结果供监督任务决策。
async fn run_one_course(
    _app: AppHandle,
    session: Arc<CxSession>,
    course: QueuedCourse,
    cfg: TaskConfig,
    stop: StopToken,
    pause: PauseToken,
) -> Result<()> {
    let emit_app = _app.clone();
    let emit_id = course.id.clone();
    let emit_name = course.name.clone();
    let emitter = Emitter::new(Arc::new(move |ev: CourseEvent| {
        let _ = emit_app.emit(
            "course-event",
            json!({
                "courseId": emit_id,
                "courseName": emit_name,
                "event": ev,
            }),
        );
    }));

    emitter.emit(CourseEvent::logc("task_start", "任务开始", ""));
    // 每门课开始前重读配置并构建题库（设置改动即时生效）
    let tiku = _app.try_state::<AppState>().and_then(|s| s.build_tiku());
    // 先走协议模拟（可倍速，快）；若该课程的服务器"接受但不记账"，
    // 自动切换浏览器真实播放重刷 —— 用户无需判断课程属于哪一类
    let result = {
        let mut runner = CxRunner::new(
            session.clone(),
            cfg.speed,
            cfg.end_thre,
            cfg.limit_minutes,
            stop.clone(),
            pause.clone(),
            tiku,
        );
        runner.run_course(&course.id, &course.name, &emitter).await
    };

    // 协议模式刷完但服务器不记账 → 自动切换浏览器真实播放
    let result = match result {
        Err(CxError::NeedsBrowser) => {
            emitter.emit(CourseEvent::logc(
                "hybrid_mode",
                format!(
                    "已切换浏览器后台静默播放：{}（无窗口弹出，官方页面自己记账，原速播放耗时较长属正常）",
                    course.name
                ),
                course.name.clone(),
            ));
            if let Err(e) =
                crate::core::hybrid::setup_player_window(&_app, &session).await
            {
                Err(e)
            } else {
                let r = crate::core::hybrid::run_hybrid_course(
                    _app.clone(),
                    session.clone(),
                    &course.id,
                    &course.name,
                    cfg.limit_minutes * 60,
                    stop.clone(),
                    pause.clone(),
                    &emitter,
                )
                .await;
                // 无论成败都收掉播放器窗口（下一门课需要时会重建）
                crate::core::hybrid::close_player(&_app);
                r
            }
        }
        other => other,
    };

    match &result {
        Ok(()) => {
            emitter.emit(CourseEvent::done("finished", "任务结束"));
        }
        Err(CxError::NotLoggedIn) => {
            // 登录态中途失效：回登录页提示重新登录
            let _ = _app.emit("session-expired", ());
            emitter.emit(CourseEvent::done(
                "not_logged_in",
                "登录已失效，请重新登录",
            ));
        }
        Err(CxError::Stopped) => {
            emitter.emit(CourseEvent::done("stopped", "任务已停止"));
        }
        Err(CxError::Captcha) => {
            // 账号受限：runner 已 emit CaptchaRequired（前端展示恢复引导）。
            // 这里不重复发事件，也不走 Failed/异常文案——这是账号保护，不是软件故障。
            emitter.emit(CourseEvent::done(
                "captcha",
                "任务已暂停：账号被学习通临时限制（见上方提示）",
            ));
        }
        Err(e) => {
            emitter.emit(CourseEvent::Failed { msg: e.to_string() });
            emitter.emit(CourseEvent::done("error", format!("任务异常结束: {e}")));
        }
    }
    result
}
