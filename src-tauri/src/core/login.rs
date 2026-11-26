//! 登录模块 —— 对应 chaoxing `api/base.py::login` + 官网登录页 JS 的扫码协议。
//!
//! - 账号密码登录：POST /fanyalogin，uname/password 用 AES-128-CBC 加密
//!   （key == iv == "u2oh6Vu^HWe4_AES"，协议经实测验证）
//! - 扫码登录：POST /refreshQRCode 取 (uuid, enc) → GET /createqr 出图 →
//!   POST /getauthstatus/v2 轮询；成功响应带 Set-Cookie 完成登录
//!   （协议从 passport2 登录页脚本逆向 + 实测，type 语义见下）

use base64::engine::general_purpose::STANDARD as B64;
use base64::Engine as _;
use serde_json::Value;

use super::crypto::aes_encrypt_cx;
use super::error::{Result, CxError};
use super::session::CxSession;

const LOGIN_PAGE: &str = "https://passport2.chaoxing.com/login?newversion=true&refer=http%3A%2F%2Fi.chaoxing.com";
const FANYA_URL: &str = "https://passport2.chaoxing.com/fanyalogin";
const REFRESH_QR_URL: &str = "https://passport2.chaoxing.com/refreshQRCode";
const CREATE_QR_URL: &str = "https://passport2.chaoxing.com/createqr";
const AUTH_STATUS_URL: &str = "https://passport2.chaoxing.com/getauthstatus/v2";
const SPACE_URL: &str = "https://i.chaoxing.com/space/index";

const LOGIN_HEADERS: &[(&str, &str)] = &[
    ("Origin", "https://passport2.chaoxing.com"),
    ("Referer", "https://passport2.chaoxing.com/login?newversion=true"),
];

/// 二维码轮询状态。
#[derive(Debug)]
pub enum QrStatus {
    /// 尚未扫码
    Waiting,
    /// 已扫码，等待手机确认（msg 为昵称等提示）
    Scanned(String),
    /// 登录成功
    Success,
}

/// 账号密码登录（对应 fanyalogin）。
pub async fn login_password(session: &CxSession, username: &str, password: &str) -> Result<()> {
    // 访问登录页建立会话（可能不是 JSON，忽略解析错误）
    let _ = session
        .get_html(LOGIN_PAGE, &[], LOGIN_HEADERS)
        .await;

    let form = vec![
        ("fid".to_string(), "-1".to_string()),
        ("uname".to_string(), aes_encrypt_cx(username)),
        ("password".to_string(), aes_encrypt_cx(password)),
        (
            "refer".to_string(),
            "https%3A%2F%2Fi.chaoxing.com".to_string(),
        ),
        ("t".to_string(), "true".to_string()),
        ("forbidotherlogin".to_string(), "0".to_string()),
        ("validate".to_string(), String::new()),
        ("doubleFactorLogin".to_string(), "0".to_string()),
        ("independentId".to_string(), "0".to_string()),
    ];
    let resp = session.post_form_json(FANYA_URL, &form, LOGIN_HEADERS).await?;

    if resp.get("status").and_then(|s| s.as_bool()).unwrap_or(false) {
        session.finalize_login()?;
        return Ok(());
    }
    // 失败信息在 msg2（实测：{"msg2":"用户名或密码错误","status":false}）
    let msg2 = resp
        .get("msg2")
        .and_then(|m| m.as_str())
        .unwrap_or("登录失败")
        .to_string();
    if msg2.contains("验证码") {
        return Err(CxError::NeedCaptcha);
    }
    if msg2.contains("用户名或密码") {
        return Err(CxError::BadCredentials);
    }
    Err(CxError::msg(msg2))
}

/// 获取登录二维码。
/// 返回 (qrToken, base64 图片)。qrToken 编码为 "uuid:enc"（轮询需要两个字段）。
pub async fn qr_start(session: &CxSession) -> Result<(String, String)> {
    let r = session
        .post_form_json(REFRESH_QR_URL, &[], LOGIN_HEADERS)
        .await?;
    let uuid = r
        .get("uuid")
        .and_then(|v| v.as_str())
        .ok_or_else(|| CxError::msg("二维码获取失败：响应缺少 uuid"))?
        .to_string();
    let enc = r
        .get("enc")
        .and_then(|v| v.as_str())
        .unwrap_or("")
        .to_string();
    let img = fetch_qr_image(session, &uuid).await?;
    Ok((format!("{uuid}:{enc}"), img))
}

/// 拉取二维码图片（JPEG），转 base64 给前端 <img>。
async fn fetch_qr_image(session: &CxSession, uuid: &str) -> Result<String> {
    let query = vec![
        ("uuid".to_string(), uuid.to_string()),
        ("fid".to_string(), "-1".to_string()),
    ];
    let bytes = session.get_bytes(CREATE_QR_URL, &query, LOGIN_HEADERS).await?;
    Ok(B64.encode(&bytes))
}

/// 轮询二维码状态（对应登录页 loopStatus）。
/// type 语义（实测 + 页面 JS）：1=未扫码 4=已扫码待确认 6=已取消 7=出错
/// 2=二维码/会话已失效；status=true 即登录成功。
pub async fn qr_poll(session: &CxSession, qr_token: &str) -> Result<QrStatus> {
    let (uuid, enc) = qr_token
        .split_once(':')
        .ok_or_else(|| CxError::msg("二维码令牌格式错误，请刷新二维码"))?;

    let form = vec![
        ("enc".to_string(), enc.to_string()),
        ("uuid".to_string(), uuid.to_string()),
        ("doubleFactorLogin".to_string(), "0".to_string()),
        ("forbidotherlogin".to_string(), "0".to_string()),
    ];
    let resp = session
        .post_form_json(AUTH_STATUS_URL, &form, LOGIN_HEADERS)
        .await?;

    // 成功：响应带 Set-Cookie（登录态），再按官网行为访问一次空间页补齐会话
    if resp.get("status").and_then(|s| s.as_bool()).unwrap_or(false) {
        // 开启二次验证的账号：此处是"待二次验证"的半登录态，cookies 里
        // 不会有 _uid，必须引导用户走浏览器登录完成验证
        if resp
            .get("containTwoFactorLogin")
            .and_then(|v| v.as_bool())
            .unwrap_or(false)
        {
            return Err(CxError::msg(
                "该账号开启了二次验证，请在手机上完成验证后重试，或改用「浏览器登录」",
            ));
        }
        let _ = session.get_html(SPACE_URL, &[], &[]).await;
        session.finalize_login()?;
        return Ok(QrStatus::Success);
    }

    let typ = json_str(&resp, "type");
    match typ.as_str() {
        // 已扫码待确认（响应带昵称/uid）
        "4" => Ok(QrStatus::Scanned(json_str_opt(&resp, "nickname").unwrap_or_else(
            || json_str_opt(&resp, "mes").unwrap_or_default(),
        ))),
        // 客户端取消
        "6" => Err(CxError::QrCancelled),
        // 二维码/会话已失效（2）与出错（7）：官网 JS 对这两种都调 refreshQRCode()
        // 换新码，这里统一映射为过期，让前端自动刷新
        "2" | "7" => Err(CxError::QrExpired),
        // 未扫码（type=1 或无 type）继续等
        _ => Ok(QrStatus::Waiting),
    }
}

/// 恢复已保存的登录态（cookies.json）。
pub async fn restore_session(session: &CxSession, cookies: Value) -> Result<()> {
    session.import_cookies(cookies)?;
    if session.uid().is_none() {
        return Err(CxError::NotLoggedIn);
    }
    Ok(())
}

fn json_str(v: &Value, key: &str) -> String {
    match v.get(key) {
        Some(Value::String(s)) => s.clone(),
        Some(Value::Number(n)) => n.to_string(),
        _ => String::new(),
    }
}

fn json_str_opt(v: &Value, key: &str) -> Option<String> {
    let s = json_str(v, key);
    if s.is_empty() {
        None
    } else {
        Some(s)
    }
}
