//! HTTP 会话层 —— 对应 chaoxing `api/base.py::SessionManager` + `Chaoxing` 的请求封装。
//!
//! - [`CxSession::get_json` / `post_form_json`]: JSON 接口（登录/心跳/ananas 状态）
//! - [`CxSession::get_html`]:                   HTML 接口（课程列表/章节树/任务卡片）
//! - [`CxSession::get_raw`]:                    原始响应（心跳 403/验证码拦截自判）

use std::sync::{Arc, Mutex};
use std::time::Duration;

use reqwest::header::{HeaderMap, HeaderValue};
use reqwest::{Client, Url};
use serde_json::{json, Value};

use super::cookies::MemoryCookieStore;
use super::error::{Result, CxError};

/// 与 chaoxing 脚本一致的 UA（api/config.py::GlobalConst.HEADERS）
const UA: &str = "Mozilla/5.0 (Windows NT 10.0; Win64; x64) AppleWebKit/537.36 (KHTML, like Gecko) Chrome/118.0.0.0 Safari/537.36";

/// 当前毫秒时间戳（对应 get_timestamp）。
pub fn now_ms() -> i64 {
    chrono::Utc::now().timestamp_millis()
}

/// 视频心跳的 Referer（ananas 播放器页）
pub const VIDEO_REFERER: &str =
    "https://mooc1.chaoxing.com/ananas/modules/video/index.html?v=2025-0725-1842";
/// 音频心跳的 Referer
pub const AUDIO_REFERER: &str =
    "https://mooc1.chaoxing.com/ananas/modules/audio/index_new.html?v=2025-0725-1842";

pub struct CxSession {
    client: Client,
    store: Arc<MemoryCookieStore>,
    uid: Mutex<Option<String>>,
}

impl Default for CxSession {
    fn default() -> Self {
        Self::new().expect("failed to create http client")
    }
}

impl CxSession {
    pub fn new() -> Result<Self> {
        let store = Arc::new(MemoryCookieStore::new());
        let mut headers = HeaderMap::new();
        headers.insert("Accept", HeaderValue::from_static("*/*"));
        headers.insert(
            "sec-ch-ua",
            HeaderValue::from_static(
                "\"Chromium\";v=\"118\", \"Google Chrome\";v=\"118\", \"Not=A?Brand\";v=\"99\"",
            ),
        );
        headers.insert("sec-ch-ua-mobile", HeaderValue::from_static("?0"));
        headers.insert(
            "sec-ch-ua-platform",
            HeaderValue::from_static("\"Windows\""),
        );
        headers.insert("Accept-Language", HeaderValue::from_static("zh-CN,zh;q=0.9"));
        let client = Client::builder()
            .user_agent(UA)
            .default_headers(headers)
            .cookie_provider(store.clone())
            .connect_timeout(Duration::from_secs(15))
            .timeout(Duration::from_secs(30))
            .redirect(reqwest::redirect::Policy::limited(10))
            .build()?;
        Ok(Self {
            client,
            store,
            uid: Mutex::new(None),
        })
    }

    /// HTTP 客户端（特殊请求直接使用）。
    pub fn http(&self) -> &Client {
        &self.client
    }

    /// 当前登录 uid（对应 get_uid：优先 `_uid`，其次 `UID` cookie）。
    pub fn uid(&self) -> Option<String> {
        self.uid.lock().unwrap().clone()
    }

    /// 机构 ID（对应 get_fid：`fid` cookie，缺省 1024）。
    pub fn fid(&self) -> String {
        let url: Url = "https://passport2.chaoxing.com/".parse().unwrap();
        self.store
            .get(&url, "fid")
            .unwrap_or_else(|| "1024".to_string())
    }

    /// 登录成功后调用：从 cookies 解析 uid（对应 cookies.txt 里的 `_uid`/`UID`）。
    pub fn finalize_login(&self) -> Result<()> {
        let url: Url = "https://passport2.chaoxing.com/".parse().unwrap();
        let uid = self
            .store
            .get(&url, "_uid")
            .or_else(|| self.store.get(&url, "UID"))
            .filter(|s| !s.is_empty())
            .ok_or_else(|| CxError::msg("登录会话无效：cookies 中没有 _uid/UID"))?;
        *self.uid.lock().unwrap() = Some(uid);
        Ok(())
    }

    /// 导出全部 cookie（持久化用）。
    pub fn export_cookie_list(&self) -> Vec<super::cookies::StoredCookie> {
        self.store.export()
    }

    pub fn export_cookies(&self) -> Value {
        json!(self.store.export())
    }

    /// 导入 cookie（恢复登录态）。uid 解析失败不报错（可能 cookie 已过期）。
    pub fn import_cookies(&self, cookies: Value) -> Result<()> {
        let list: Vec<super::cookies::StoredCookie> = serde_json::from_value(cookies)
            .map_err(|e| CxError::msg(format!("cookies 格式错误: {e}")))?;
        self.store.import(list);
        let _ = self.finalize_login();
        Ok(())
    }

    /// 清空登录态。
    pub fn logout(&self) {
        self.store.import(Vec::new());
        *self.uid.lock().unwrap() = None;
    }

    pub fn is_logged_in(&self) -> bool {
        self.uid.lock().unwrap().is_some() && !self.store.export().is_empty()
    }

    /// 登录态失效时，服务器常返回跳转登录页的 HTML 而非 JSON。
    fn guard_html(text: &str) -> Result<()> {
        if text.trim_start().starts_with('<')
            || text.contains("passport2.chaoxing.com/login")
        {
            return Err(CxError::NotLoggedIn);
        }
        Ok(())
    }

    /// GET 并解析 JSON（带登录失效守卫）。
    pub async fn get_json(
        &self,
        url: &str,
        query: &[(String, String)],
        extra_headers: &[(&str, &str)],
    ) -> Result<Value> {
        let mut req = self.client.get(url).query(query);
        for (k, v) in extra_headers {
            req = req.header(*k, *v);
        }
        let resp = req.send().await?;
        let resp = resp.error_for_status()?;
        let text = resp.text().await?;
        Self::guard_html(&text)?;
        Ok(serde_json::from_str::<Value>(&text).map_err(|e| {
            CxError::msg(format!("响应不是有效 JSON: {e}；内容开头: {}", {
                let head: String = text.chars().take(120).collect();
                head
            }))
        })?)
    }

    /// POST 表单并解析 JSON（带登录失效守卫）。
    pub async fn post_form_json(
        &self,
        url: &str,
        form: &[(String, String)],
        extra_headers: &[(&str, &str)],
    ) -> Result<Value> {
        let mut req = self.client.post(url);
        for (k, v) in extra_headers {
            req = req.header(*k, *v);
        }
        let resp = req.form(form).send().await?;
        let resp = resp.error_for_status()?;
        let text = resp.text().await?;
        Self::guard_html(&text)?;
        Ok(serde_json::from_str::<Value>(&text).map_err(|e| {
            CxError::msg(format!("响应不是有效 JSON: {e}；内容开头: {}", {
                let head: String = text.chars().take(120).collect();
                head
            }))
        })?)
    }

    /// GET 返回 HTML 文本（课程列表/章节树/任务卡片等解析用）。
    pub async fn get_html(
        &self,
        url: &str,
        query: &[(String, String)],
        extra_headers: &[(&str, &str)],
    ) -> Result<String> {
        let mut req = self.client.get(url).query(query);
        for (k, v) in extra_headers {
            req = req.header(*k, *v);
        }
        let resp = req.send().await?;
        let resp = resp.error_for_status()?;
        Ok(resp.text().await?)
    }

    /// POST 表单返回 HTML 文本（courselistdata 等以 POST 出参的页面接口）。
    pub async fn post_form_html(
        &self,
        url: &str,
        form: &[(String, String)],
        extra_headers: &[(&str, &str)],
    ) -> Result<String> {
        let mut req = self.client.post(url);
        for (k, v) in extra_headers {
            req = req.header(*k, *v);
        }
        let resp = req.form(form).send().await?;
        let resp = resp.error_for_status()?;
        Ok(resp.text().await?)
    }

    /// GET 返回原始 (状态码, 文本)，不抛 4xx/5xx —— 心跳上报需要自己处理 403。
    pub async fn get_raw(
        &self,
        url: &str,
        query: &[(String, String)],
        extra_headers: &[(&str, &str)],
    ) -> Result<(u16, String)> {
        let mut req = self.client.get(url).query(query);
        for (k, v) in extra_headers {
            req = req.header(*k, *v);
        }
        let resp = req.send().await?;
        let status = resp.status().as_u16();
        let text = resp.text().await?;
        Ok((status, text))
    }

    /// GET 返回原始字节（扫码二维码图片用）。
    pub async fn get_bytes(
        &self,
        url: &str,
        query: &[(String, String)],
        extra_headers: &[(&str, &str)],
    ) -> Result<Vec<u8>> {
        let mut req = self.client.get(url).query(query);
        for (k, v) in extra_headers {
            req = req.header(*k, *v);
        }
        let resp = req.send().await?;
        let resp = resp.error_for_status()?;
        Ok(resp.bytes().await?.to_vec())
    }
}

/// 将 JSON 对象压平为 (key, value) 字符串对（构建表单用）。
pub fn value_to_pairs(v: &Value) -> Vec<(String, String)> {
    let mut out = Vec::new();
    if let Value::Object(map) = v {
        for (k, val) in map {
            out.push((k.clone(), json_value_to_string(val)));
        }
    }
    out
}

fn json_value_to_string(v: &Value) -> String {
    match v {
        Value::String(s) => s.clone(),
        Value::Number(n) => n.to_string(),
        Value::Bool(b) => {
            if *b {
                "true".into() // 超星接口的 t 参数为 JS 布尔语义
            } else {
                "false".into()
            }
        }
        Value::Null => String::new(),
        other => other.to_string(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_value_to_pairs() {
        let v = json!({"a": "x", "b": 1, "c": true});
        let pairs = value_to_pairs(&v);
        assert!(pairs.contains(&("a".into(), "x".into())));
        assert!(pairs.contains(&("b".into(), "1".into())));
        assert!(pairs.contains(&("c".into(), "true".into())));
    }
}
