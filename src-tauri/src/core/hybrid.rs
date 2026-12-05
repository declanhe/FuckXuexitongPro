//! 混合播放模式 —— 对"纯 HTTP 心跳被服务器接受但不记账"的课程
//! （多为学校禁倍速的国家安全教育类特殊课程），改用真实 WebView2
//! 打开学习页面，让**真实播放器**完成播放与心跳（Autovisor 架构）。
//!
//! 流程：
//! 1. `setup_player_window`：创建独立播放器窗口，把 reqwest 会话 cookie
//!    注入 WebView2（CookieManager COM），完成后显示窗口（用户能看见真实播放）
//! 2. 逐知识点把窗口导航到 knowledge/cards 页面 —— 页面 JS 会自行构建
//!    真实播放器 iframe（同源，可直接操控）
//! 3. JS 驱动播放（静音、1x），状态经 location.hash 回传，
//!    播放结束后导航下一卡片页
//!
//! ⚠️ 线程纪律（2026-11-22 卡死事故的教训）：Tauri 的**同步命令跑在主线程**
//! （IPC 自定义协议处理器内联执行），绝不能在同步命令里建窗口/sleep/长阻塞 ——
//! 否则整个 UI（含退出登录、关闭窗口、托盘）一起冻死。本模块所有函数均为
//! async，窗口创建与 cookie 注入都经事件循环消息排队完成，主线程零阻塞。

use std::sync::Arc;
use std::time::{Duration, Instant};

use tauri::{AppHandle, Manager as _, WebviewUrl, WebviewWindowBuilder};

use super::decode;
use super::error::{Result, CxError};
use super::events::{sleep_or_stop, CourseEvent, Emitter, PauseToken, StopToken};
use super::runner::{CourseRef, CxRunner};
use super::session::CxSession;

/// 播放器窗口标签（lib.rs 的窗口关闭逻辑依赖此命名）
pub const PLAYER_LABEL: &str = "player";

/// WebView2 浏览器参数（主窗口与播放器窗口共用同一套，保证环境一致）。
///
/// ⚠️ 播放器窗口在屏幕外"隐形"运行：Chromium 默认会把被遮挡/不可见窗口
/// 判定为 hidden 并激进节流计时器（官方播放器的心跳就会被拖慢）——
/// 关闭原生遮挡计算 + 防后台降速，让页面始终自认 visible、满速跑。
/// 前三个 feature 是 wry 默认串（自定义 args 会整体替换默认值，必须带上）。
pub const BROWSER_ARGS: &str = "--disable-features=msWebOOUI,msPdfOOUI,msSmartScreenProtection,CalculateNativeWinOcclusion --disable-backgrounding-occluded-windows --disable-renderer-backgrounding --autoplay-policy=no-user-gesture-required";

const CARDS_URL: &str = "https://mooc1.chaoxing.com/mooc-ans/knowledge/cards";
/// 章节树接口（与 runner.rs 相同）
const POINT_URL: &str = "https://mooc2-ans.chaoxing.com/mooc2-ans/mycourse/studentcourse";
const POLL_SECS: f64 = 2.0;

/// 一次性构造卡片页 URL（不含 num，由调用方拼）
fn cards_url(course: &CourseRef, knowledge_id: &str, num: u8) -> String {
    format!(
        "{CARDS_URL}?clazzid={}&courseid={}&knowledgeid={}&ut=s&cpi={}&v=2025-0424-1038-3&mooc2=1&num={num}",
        course.clazz_id, course.course_id, knowledge_id, course.cpi
    )
}

/// 创建（或复用）播放器窗口并注入会话 cookie。
///
/// 可在任意线程调用（async 上下文安全）：窗口创建与 cookie 注入都通过
/// Tauri 事件循环消息排队，不阻塞调用线程，更不阻塞主线程。
///
/// 播放方式：**屏幕外静默后台播放**（用户要求，2026-11-22）——窗口定位到
/// -32000,-32000 且不进任务栏，配合 BROWSER_ARGS 关闭遮挡节流，页面自认
/// visible、视频满速播放、官方播放器心跳不受影响。
///
/// ⚠️ 播放器窗口必须与主窗口共用同一 WebView2 用户数据目录（与 browser_login
/// 同款约定）：实测另起 UDF 会在主环境已运行时创建失败（0x800700AA 资源占用），
/// 且共用后与浏览器登录的 cookie 天然互通。浏览器参数只在环境首次创建时生效，
/// 所以整套 args 由主窗口（最早创建）带上，见 [`BROWSER_ARGS`]。
pub async fn setup_player_window(app: &AppHandle, session: &CxSession) -> Result<()> {
    if let Some(w) = app.get_webview_window(PLAYER_LABEL) {
        return Ok(());
    }
    let blank: tauri::Url = "about:blank"
        .parse()
        .map_err(|e| CxError::msg(format!("内部错误: {e}")))?;
    let mut builder = WebviewWindowBuilder::new(app, PLAYER_LABEL, WebviewUrl::External(blank))
        .title("FXXT Pro - 浏览器播放")
        .inner_size(1020.0, 660.0)
        .visible(false)
        // 屏幕外定位不能在建窗参数里给：tao 对不在任何显示器内的坐标
        // 会回退 CW_USEDEFAULT，必须建完后 set_position（见下方）。
        // 任务栏/Alt-Tab 隐藏也靠建后手动加 WS_EX_TOOLWINDOW
        //（Windows 上 tauri 的 skip_taskbar 是静默空操作）。
        .additional_browser_args(BROWSER_ARGS);
    if let Some(udf) = app
        .try_state::<crate::commands::AppState>()
        .and_then(|s| s.webview_data_dir.clone())
    {
        builder = builder.data_directory(udf);
    }
    let win = builder
        .build()
        .map_err(|e| CxError::msg(format!("创建播放器窗口失败: {e}")))?;

    // 等 WebView2 控制器就绪（build 返回时环境已创建完成，留缓冲给页面初始化）
    tokio::time::sleep(Duration::from_millis(900)).await;

    let cookies = session.export_cookie_list();
    // off-main 调用 with_webview：fire-and-forget 投递到事件循环执行，不阻塞。
    // 同队列后续的导航 eval 天然排在注入之后，cookie 必先于首个请求生效。
    #[cfg(windows)]
    win.with_webview(move |platform| {
        // 注入会话 cookie（CookieManager COM，Windows/WebView2 专属）
        let _ = (|| -> std::result::Result<(), Box<dyn std::error::Error>> {
            unsafe {
                use webview2_com::Microsoft::Web::WebView2::Win32::*;
                use windows::core::{HSTRING, PCWSTR, Interface};

                let core = platform.controller().CoreWebView2()?;
                let core2: ICoreWebView2_2 = core.cast()?;
                let cm = core2.CookieManager()?;
                for c in &cookies {
                    let domain = if c.host_only {
                        c.domain.clone()
                    } else {
                        format!(".{}", c.domain)
                    };
                    let name_h = HSTRING::from(&c.name);
                    let value_h = HSTRING::from(&c.value);
                    let domain_h = HSTRING::from(domain);
                    let path_h = HSTRING::from(if c.path.is_empty() { "/" } else { &c.path });
                    if let Ok(ck) = cm.CreateCookie(&name_h, &value_h, &domain_h, &path_h) {
                        let _ = cm.AddOrUpdateCookie(&ck)?;
                    }
                }
            }
            Ok(())
        })();
    })
    .map_err(|e| CxError::msg(format!("cookie 注入失败: {e}")))?;
    #[cfg(not(windows))]
    let _ = cookies;

    // 给注入消息一点处理时间，然后挪到屏幕外并显示（不抢焦点）。
    // set_position 用物理坐标：-32000 远超任何显示器范围。注意实际落点会经
    // DPI 换算（约 -32000/缩放比），仍远在所有显示器之外，无碍。
    tokio::time::sleep(Duration::from_millis(600)).await;
    let _ = win.set_position(tauri::PhysicalPosition::new(-32000, -32000));
    // tauri/tao 在 Windows 上不实现 builder 的 skip_taskbar（静默忽略），
    // 必须建后调用运行时方法：走 ITaskbarList::DeleteTab 且记录状态，
    // 不会被 tao 的样式刷新机制冲掉（手动改 WS_EX_TOOLWINDOW 会被冲掉）
    let _ = win.set_skip_taskbar(true);
    let _ = win.show();
    Ok(())
}

/// 关闭播放器窗口（任务结束/停止/退出登录时调用；窗口不存在时为空操作）。
pub fn close_player(app: &AppHandle) {
    if let Some(w) = app.get_webview_window(PLAYER_LABEL) {
        let _ = w.destroy();
    }
}

fn player_alive(app: &AppHandle) -> bool {
    app.get_webview_window(PLAYER_LABEL).is_some()
}

/// 在播放器窗口执行 JS（fire-and-forget）。
fn player_eval(app: &AppHandle, js: &str) -> Result<()> {
    let Some(w) = app.get_webview_window(PLAYER_LABEL) else {
        return Err(CxError::Stopped);
    };
    w.eval(js)
        .map_err(|e| CxError::msg(format!("eval 失败: {e}")))
}

/// 读取状态回传 hash。返回 Some((marker, currentTime, ended, paused, videoDuration))。
/// marker 是写入 hash 的卡片页序号，用于丢弃导航切换期间旧页面写入的陈旧状态。
fn read_state(app: &AppHandle) -> Option<(u8, i64, bool, bool, i64)> {
    let w = app.get_webview_window(PLAYER_LABEL)?;
    let url = w.url().ok()?;
    let frag = url.fragment()?;
    // 格式: t=<秒>&e=<0|1>&p=<0|1>&d=<时长秒>&u=<页序号>
    let mut t = None;
    let mut e = false;
    let mut p = false;
    let mut d = 0i64;
    let mut u = None;
    for part in frag.split('&') {
        let (k, v) = part.split_once('=')?;
        match k {
            "t" => t = v.parse::<i64>().ok(),
            "e" => e = v == "1",
            "p" => p = v == "1",
            "d" => d = v.parse::<i64>().unwrap_or(0),
            "u" => u = v.parse::<u8>().ok(),
            _ => {}
        }
    }
    Some((u?, t?, e, p, d))
}

async fn sleep(secs: f64) {
    tokio::time::sleep(Duration::from_secs_f64(secs)).await;
}

/// hash 回写 JS（带页序号防串页：导航期间旧页面的迟到写入会被 marker 过滤）
fn hash_write_js(num: u8) -> String {
    format!(
        "(function(u){{const f=document.querySelector('iframe.ans-attach-online,iframe[module=insertvideo]');let v=null;try{{v=f&&f.contentDocument.querySelector('video')}}catch(e){{}}if(!v){{location.hash='#t=-1&u='+u;return}}location.hash='#t='+Math.floor(v.currentTime)+'&e='+(v.ended?1:0)+'&p='+(v.paused?1:0)+'&d='+Math.floor(v.duration||0)+'&u='+u}})({num})"
    )
}

const PLAY_JS: &str = "(function(){const f=document.querySelector('iframe.ans-attach-online,iframe[module=insertvideo]');try{const v=f.contentDocument.querySelector('video');v.muted=true;try{v.playbackRate=1}catch(e){}const p=v.play();if(p&&p.catch)p.catch(()=>{})}catch(e){}})()";
const PAUSE_JS: &str = "(function(){const f=document.querySelector('iframe.ans-attach-online,iframe[module=insertvideo]');try{const v=f.contentDocument.querySelector('video');if(v&&!v.paused)v.pause()}catch(e){}})()";

/// 等待卡片页的播放器就绪（video 元素出现且 duration 有效）。
/// 返回 Some(videoDuration)；None = 该卡片页没有视频任务
/// （页面加载完且连续两次确认无播放器 → 尽快跳过，不傻等超时）。
///
/// ⚠️ 学习通播放器的 video 是 preload="none"：不点播放就永远不加载元数据
/// （duration 恒 NaN）。若只等 d>0 再点播放就是死锁（2026-11-22 实测：
/// 进度条彻底消失的根因）。所以等待期间持续尝试点播放，play() 会强制
/// 触发加载，元数据到位后本函数即返回。
async fn wait_video_ready(app: &AppHandle, num: u8, timeout_secs: u64) -> Result<Option<i64>> {
    let deadline = Instant::now() + Duration::from_secs(timeout_secs);
    let mut no_video_seen = 0u32;
    loop {
        player_eval(&app, &hash_write_js(num))?;
        player_eval(&app, PLAY_JS)?;
        tokio::time::sleep(Duration::from_millis(600)).await;
        if let Some((u, t, _e, _p, d)) = read_state(&app) {
            if u == num {
                if t >= 0 && d > 0 {
                    return Ok(Some(d));
                }
                if t < 0 {
                    no_video_seen += 1;
                    if no_video_seen >= 2 {
                        return Ok(None);
                    }
                }
            }
        }
        if Instant::now() >= deadline {
            return Ok(None);
        }
    }
}

/// 混合模式刷整门课程（阻塞到课程结束）。
#[allow(clippy::too_many_arguments)]
pub async fn run_hybrid_course(
    app: AppHandle,
    session: Arc<CxSession>,
    composite_id: &str,
    name: &str,
    limit_seconds: u64,
    stop: StopToken,
    pause: PauseToken,
    emit: &Emitter,
) -> Result<()> {
    let course = CourseRef::parse(composite_id)?;
    emit.emit(CourseEvent::logc(
        "loading_course",
        format!("正在加载课程 {name} …"),
        name,
    ));

    let html = session
        .get_html(
            POINT_URL,
            &[
                ("courseid".into(), course.course_id.clone()),
                ("clazzid".into(), course.clazz_id.clone()),
                ("cpi".into(), course.cpi.clone()),
                ("ut".into(), "s".into()),
            ],
            &[],
        )
        .await?;
    let tree = decode::decode_course_point(&html);
    if tree.points.is_empty() {
        return Err(CxError::msg("未读取到课程章节，可能登录已失效"));
    }
    emit.emit(CourseEvent::logc(
        "hybrid_mode",
        format!("浏览器模式：{name}（真实播放器逐章播放，时长较长属正常）"),
        name,
    ));
    emit.emit(CourseEvent::logc("start_course", format!("开始刷课：{name}"), name));

    let mut fucked_time: u64 = 0;
    let check_limit = |fucked: u64| -> Result<()> {
        if limit_seconds > 0 && fucked >= limit_seconds {
            return Err(CxError::TimeLimit);
        }
        Ok(())
    };

    for point in tree.points.clone() {
        pause.wait_resume().await;
        if let Err(CxError::TimeLimit) = check_limit(fucked_time) {
            emit.emit(CourseEvent::LimitReached);
            return Ok(());
        }
        if stop.is_stopped() {
            return Err(CxError::Stopped);
        }
        if !player_alive(&app) {
            return Err(CxError::Stopped);
        }

        emit.emit(CourseEvent::Chapter {
            name: point.title.clone(),
        });

        // 已完成章节无条件跳过
        if point.has_finished {
            emit.emit(CourseEvent::Skipped {
                name: point.title.clone(),
                reason: "watched".into(),
            });
            continue;
        }
        if point.need_unlock {
            emit.emit(CourseEvent::Skipped {
                name: point.title.clone(),
                reason: "locked".into(),
            });
            continue;
        }

        // 章节测验 / 文档 / 阅读等非视频任务：浏览器只负责视频，
        // 这些纯接口任务用 HTTP 补做（否则章节任务点不齐、后续章节解锁不了）
        {
            let tiku = app
                .try_state::<crate::commands::AppState>()
                .and_then(|s| s.build_tiku());
            let mut side = CxRunner::new(
                session.clone(),
                1.0,
                1.0,
                0,
                stop.clone(),
                pause.clone(),
                tiku,
            );
            match side.run_side_jobs(&course, &point, emit).await {
                Ok(()) => {}
                Err(CxError::Stopped) => return Err(CxError::Stopped),
                Err(CxError::Captcha) => {
                    emit.emit(CourseEvent::CaptchaRequired);
                    return Err(CxError::Captcha);
                }
                Err(CxError::TimeLimit) => {
                    emit.emit(CourseEvent::LimitReached);
                    return Ok(());
                }
                Err(e) => {
                    emit.emit(CourseEvent::Failed {
                        msg: format!("非视频任务处理失败: {e}"),
                    });
                }
            }
        }

        // 该知识点的各卡片页（num=0..6），逐页真实播放
        for num in 0..=6u8 {
            if stop.is_stopped() || !player_alive(&app) {
                return Err(CxError::Stopped);
            }
            pause.wait_resume().await;
            if let Err(CxError::TimeLimit) = check_limit(fucked_time) {
                emit.emit(CourseEvent::LimitReached);
                return Ok(());
            }

            // 导航到卡片页（页面 JS 自行构建真实播放器）
            let target = cards_url(&course, &point.id, num);
            player_eval(&app, &format!("location.replace('{target}')"))?;
            sleep(0.5).await;

            // 等播放器就绪
            let video_duration = match wait_video_ready(&app, num, 20).await? {
                Some(d) => d,
                None => continue, // 该卡片页无视频任务
            };

            // 点播放
            player_eval(&app, PLAY_JS)?;
            emit.emit(CourseEvent::VideoStart {
                video_id: format!("{}-{num}", point.id),
                name: point.title.clone(),
                played: 0.0,
                total: video_duration as f64,
            });

            // 轮询播放状态直到播完（真实播放器自行心跳记账）
            let deadline =
                Instant::now() + Duration::from_secs(video_duration as u64 + 150);
            loop {
                if sleep_or_stop(POLL_SECS, &stop).await {
                    return Err(CxError::Stopped);
                }
                fucked_time += POLL_SECS as u64;
                if let Err(CxError::TimeLimit) = check_limit(fucked_time) {
                    emit.emit(CourseEvent::LimitReached);
                    return Ok(());
                }
                player_eval(&app, &hash_write_js(num))?;
                tokio::time::sleep(Duration::from_millis(400)).await;
                let Some((u, t, ended, _paused, _d)) = read_state(&app) else {
                    continue;
                };
                if u != num || t < 0 {
                    continue;
                }
                if pause.is_paused() {
                    let _ = player_eval(&app, PAUSE_JS);
                    emit.emit(CourseEvent::VideoProgress {
                        video_id: format!("{}-{num}", point.id),
                        played: t as f64,
                        total: video_duration as f64,
                        paused: true,
                        quiz: false,
                    });
                    continue;
                }
                let _ = player_eval(&app, PLAY_JS);
                emit.emit(CourseEvent::VideoProgress {
                    video_id: format!("{}-{num}", point.id),
                    played: t as f64,
                    total: video_duration as f64,
                    paused: false,
                    quiz: false,
                });
                if ended || t >= video_duration {
                    break;
                }
                if Instant::now() >= deadline {
                    emit.emit(CourseEvent::Failed {
                        msg: format!("{} 播放超时，跳过该卡片页", point.title),
                    });
                    break;
                }
            }

            // 播完缓冲：真实播放器判定有边界延迟
            for _ in 0..4 {
                player_eval(&app, &hash_write_js(num))?;
                tokio::time::sleep(Duration::from_millis(1200)).await;
                if let Some((u, t, ended, _p, _d)) = read_state(&app) {
                    if u == num && (ended || t >= video_duration) {
                        break;
                    }
                }
            }
            emit.emit(CourseEvent::VideoDone {
                video_id: format!("{}-{num}", point.id),
                name: point.title.clone(),
            });
        }
    }

    close_player(&app);
    emit.emit(CourseEvent::done(
        "course_finished",
        format!("课程 {name} 已完成"),
    ));
    Ok(())
}
