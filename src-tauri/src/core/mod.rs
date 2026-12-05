//! FuckXuexitongPro 核心引擎。
//!
//! 模块对应关系：
//! - [`crypto`]:  api/cipher.py（登录 AES）+ api/base.py::get_enc（心跳 MD5）
//! - [`cookies`]: 自实现可导出的 Cookie 存储（requests.Session 的替代）
//! - [`session`]: HTTP 会话与统一请求封装（api/base.py::SessionManager）
//! - [`login`]:   账号密码登录（fanyalogin）+ 扫码登录（refreshQRCode/getauthstatus）
//! - [`decode`]:  api/decode.py（课程列表/章节树/任务卡片 mArg 解析）
//! - [`cxfont`]:   api/cxsecret_font.py + font_decoder.py（章节测验字体反混淆）
//! - [`tiku`]:     api/answer.py（题库 provider 链 / 答案匹配 / 缓存）
//! - [`work`]:     api/base.py::study_work（章节测验：搜题、填答、提交、判分重做）
//! - [`courses`]: 课程列表（courselistdata + 文件夹遍历）
//! - [`runner`]:  单课程刷课执行器（视频模拟播放 + 心跳上报 + 文档/阅读）
//! - [`hybrid`]:  混合播放模式（真实 WebView 播放器，针对纯 HTTP 不记账的课程）
//! - [`engine`]:  任务调度（启动/停止，事件转发）

pub mod cookies;
pub mod crypto;
pub mod cxfont;
pub mod decode;
pub mod engine;
pub mod error;
pub mod events;
pub mod courses;
pub mod hybrid;
pub mod login;
pub mod runner;
pub mod session;
pub mod tiku;
pub mod work;

// 内嵌浏览器登录依赖 WebView2 CookieManager，仅 Windows 可用；
// macOS 上扫码登录完全够用（见 commands.rs 的 open_browser_login 桩）。
#[cfg(windows)]
pub mod browser_login;
