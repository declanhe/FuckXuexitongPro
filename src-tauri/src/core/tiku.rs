//! 题库 —— 对应 `api/answer.py`（Tiku 基类 + 6 个 provider + 缓存 + 答案校验）。
//!
//! 支持的 provider（配置名与原项目保持一致）：
//! - `TikuYanxi`     言溪题库（需 token）
//! - `TikuLike`      LIKE 知识库（需 token，AI 检索）
//! - `TikuAdapter`   TikuAdapter 自建服务（需 url）
//! - `AI`            OpenAI 兼容大模型（需 endpoint/key/model）
//! - `SiliconFlow`   硅基流动大模型（需 siliconflow_key）
//! - `TikuGo`        GO 题（网课小工具题库）
//!
//! 多个 provider 用逗号分隔 → 组成回退链（对应 TikuFallback）：
//! 按顺序查询，第一个给出"类型匹配"答案的胜出。
//!
//! 另含：答案缓存（对应 CacheDAO，默认存数据目录 cache.json）、
//! 答案类型校验（对应 api/answer_check.py）、判断题归一、选项匹配。

use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::Mutex;
use std::time::Duration;

use serde::{Deserialize, Serialize};
use serde_json::{json, Value};



/// 题目信息（对应 decode_questions_info 的 question）。
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Question {
    /// 题目 ID（div.singleQuesId 的 data 属性）
    pub id: String,
    /// 题干（已解密；含 <img> 标签时保留 src）
    pub title: String,
    /// 选项，每项形如 `A. 内容`（已解密），按字母排序后以 \n 连接
    pub options: Vec<String>,
    /// 题型：single / multiple / completion / judgement / shortanswer / unknown
    pub q_type: String,
    /// 题型代码（提交表单的 answertype）
    pub type_code: String,
}

impl Question {
    /// 选项文本（去掉 `A. ` 前缀）。
    pub fn option_texts(&self) -> Vec<String> {
        self.options
            .iter()
            .map(|o| strip_option_prefix(o))
            .collect()
    }
}

/// 题库配置（对应 config.ini 的 `[tiku]` 段）。
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(default)]
pub struct TikuConfig {
    /// 是否启用自动答题（关闭则章节测验跳过，与原项目"未配置题库即跳过"一致）
    pub enabled: bool,
    /// provider 列表，逗号分隔（可多个，按顺序回退）
    pub providers: String,
    /// 是否提交（false = 只保存不提交，由用户自行检查修改）
    pub submit: bool,
    /// 最低题库覆盖率（0~1），达标才提交，否则只保存
    pub cover_rate: f64,
    /// 连续搜题间隔（秒）
    pub delay: f64,
    /// 言溪 / LIKE 知识库的 token（逗号分隔多个）
    pub tokens: String,
    /// LIKE 知识库：联网搜索
    pub like_search: bool,
    /// LIKE 知识库：视觉能力（识别图片题）
    pub like_vision: bool,
    /// LIKE 知识库：模型名
    pub like_model: String,
    /// TikuAdapter 服务地址
    pub adapter_url: String,
    /// OpenAI 兼容大模型：endpoint / key / model
    pub ai_endpoint: String,
    pub ai_key: String,
    pub ai_model: String,
    /// 大模型请求最小间隔（秒）
    pub min_interval_seconds: f64,
    /// 大模型代理（可选）
    pub http_proxy: String,
    /// 硅基流动：key / model / endpoint
    pub siliconflow_key: String,
    pub siliconflow_model: String,
    pub siliconflow_endpoint: String,
    /// GO 题：Authorization 与节流
    pub go_authorization: String,
    pub go_min_interval: f64,
    /// 判断题"正确"词表（逗号分隔）
    pub true_list: String,
    /// 判断题"错误"词表（逗号分隔）
    pub false_list: String,
    /// 答错后自动重做（把错题反馈给 AI 重新作答）
    pub redo_enabled: bool,
    /// 最大重做轮数
    pub max_retries: u32,
}

impl Default for TikuConfig {
    /// 零配置默认：GO 题免费无 Key，开箱即用；submit 默认开（有覆盖率
    /// 保护：题库命中 >= cover_rate 才提交，不够只保存，不拿随机答案乱交）。
    fn default() -> Self {
        Self {
            enabled: true,
            providers: "TikuGo".into(),
            submit: true,
            cover_rate: 0.9,
            delay: 1.0,
            tokens: String::new(),
            like_search: false,
            like_vision: true,
            like_model: "glm-4.5-air".into(),
            adapter_url: String::new(),
            ai_endpoint: String::new(),
            ai_key: String::new(),
            ai_model: String::new(),
            min_interval_seconds: 3.0,
            http_proxy: String::new(),
            siliconflow_key: String::new(),
            siliconflow_model: "deepseek-ai/DeepSeek-V3".into(),
            siliconflow_endpoint: "https://api.siliconflow.cn/v1/chat/completions".into(),
            go_authorization: String::new(),
            go_min_interval: 1.0,
            true_list: "正确,对,√,是".into(),
            false_list: "错误,错,×,否,不对,不正确".into(),
            redo_enabled: false,
            max_retries: 3,
        }
    }
}

impl TikuConfig {
    /// provider 名列表（按配置顺序）。
    pub fn provider_list(&self) -> Vec<String> {
        self.providers
            .split(',')
            .map(|s| s.trim().to_string())
            .filter(|s| !s.is_empty())
            .collect()
    }

    /// token 列表（按配置顺序）。
    fn token_list(&self) -> Vec<String> {
        self.tokens
            .split(',')
            .map(|s| s.trim().to_string())
            .filter(|s| !s.is_empty())
            .collect()
    }

    fn true_words(&self) -> Vec<String> {
        self.true_list
            .split(',')
            .map(|s| s.trim().to_lowercase())
            .filter(|s| !s.is_empty())
            .collect()
    }

    fn false_words(&self) -> Vec<String> {
        self.false_list
            .split(',')
            .map(|s| s.trim().to_lowercase())
            .filter(|s| !s.is_empty())
            .collect()
    }
}

/// 搜题结果（供 UI 展示覆盖率与来源）。
#[derive(Debug, Clone, Serialize)]
pub struct QueryStats {
    pub total: usize,
    pub found: usize,
    /// 每题来源：provider 名 / "cache" / "random"
    pub sources: Vec<String>,
}

// ---------------- 答案缓存（对应 CacheDAO） ----------------

/// 题目 → 答案 的本地缓存（避免重复搜题、节省题库额度）。
pub struct AnswerCache {
    path: PathBuf,
    data: Mutex<HashMap<String, String>>,
}

impl AnswerCache {
    pub fn load(dir: &Path) -> Self {
        let path = dir.join("cache.json");
        let data = std::fs::read_to_string(&path)
            .ok()
            .and_then(|s| serde_json::from_str::<HashMap<String, String>>(&s).ok())
            .unwrap_or_default();
        Self {
            path,
            data: Mutex::new(data),
        }
    }

    pub fn get(&self, question: &str) -> Option<String> {
        self.data.lock().unwrap().get(question).cloned()
    }

    pub fn add(&self, question: &str, answer: &str) {
        let mut data = self.data.lock().unwrap();
        data.insert(question.to_string(), answer.to_string());
        // 原子写：先写临时文件再替换，避免并发/中断损坏
        let tmp = self.path.with_extension("json.tmp");
        if let Ok(json) = serde_json::to_string_pretty(&*data) {
            if std::fs::write(&tmp, json).is_ok() {
                let _ = std::fs::rename(&tmp, &self.path);
            }
        }
    }
}

// ---------------- 题库（provider 链） ----------------

/// 题库：按配置顺序串行查询的 provider 链。
pub struct Tiku {
    cfg: TikuConfig,
    cache: AnswerCache,
    /// 题库专用 HTTP 客户端（不携带学习通 cookie；支持配置代理）
    client: reqwest::Client,
    providers: Vec<Provider>,
    /// 上一轮章节测验的错误反馈（重做时注入 AI 提示词）
    feedback: Mutex<Option<Vec<String>>>,
    /// 上次大模型请求时间（限流用）
    last_llm: Mutex<Option<std::time::Instant>>,
    /// 言溪 token 轮换下标
    yanxi_token_idx: Mutex<usize>,
    /// GO 题上次请求时间
    last_go: Mutex<Option<std::time::Instant>>,
    /// 本轮探测状态（"测试题库"按钮用）
    probe: Mutex<ProbeState>,
}

/// 题库连通性探测状态（只给"测试题库"用，不参与正式答题）。
#[derive(Debug, Default, Clone)]
struct ProbeState {
    /// 是否有题库给出了正常响应（哪怕没搜到答案）
    responded: bool,
    /// 被流控/额度限制的 provider 与原因
    throttled: Option<(&'static str, String)>,
    /// 失败细节（网络/鉴权/配置）
    detail: Vec<String>,
}

/// "测试题库"按钮的探测结论。
#[derive(Debug)]
pub enum DirectOutcome {
    /// 搜到答案
    Hit {
        answer: String,
        provider: &'static str,
    },
    /// 题库正常响应，但没收录这道示例题（说明配置/网络可用）
    Responded { provider: &'static str },
    /// 被流控/免费额度用尽
    Throttled {
        provider: &'static str,
        message: String,
    },
    /// 没有任何可用响应（网络/鉴权/配置错误）
    Unavailable { detail: String },
}

/// 进程级流控标记：免费题库（GO 题）的 IP 额度是"每 IP 每天"，
/// 一次用完后再逐题重试就是白等。这里记 10 分钟，过期自动重试一次。
fn throttled_registry(
) -> &'static Mutex<std::collections::HashMap<&'static str, (String, std::time::Instant)>> {
    static REG: std::sync::OnceLock<
        Mutex<std::collections::HashMap<&'static str, (String, std::time::Instant)>>,
    > = std::sync::OnceLock::new();
    REG.get_or_init(|| Mutex::new(std::collections::HashMap::new()))
}

const THROTTLE_TTL: Duration = Duration::from_secs(600);

fn throttled_reason(name: &'static str) -> Option<String> {
    let mut reg = throttled_registry().lock().unwrap();
    match reg.get(name) {
        Some((msg, at)) if at.elapsed() < THROTTLE_TTL => Some(msg.clone()),
        Some(_) => {
            reg.remove(name);
            None
        }
        None => None,
    }
}

fn mark_throttled(name: &'static str, msg: &str) {
    let mut reg = throttled_registry().lock().unwrap();
    let is_new = !reg.contains_key(name);
    reg.insert(name, (msg.to_string(), std::time::Instant::now()));
    if is_new {
        log::warn!("题库 {name} 触发流控/额度限制：{msg}（10 分钟内不再重试）");
    }
}

enum Provider {
    Yanxi { tokens: Vec<String> },
    Go,
    Like { tokens: Vec<String> },
    Adapter { url: String },
    Ai,
    SiliconFlow,
}

impl Provider {
    fn name(&self) -> &'static str {
        match self {
            Provider::Yanxi { .. } => "言溪题库",
            Provider::Go => "GO题",
            Provider::Like { .. } => "LIKE知识库",
            Provider::Adapter { .. } => "TikuAdapter",
            Provider::Ai => "AI大模型",
            Provider::SiliconFlow => "硅基流动",
        }
    }
}

impl Tiku {
    /// 按配置构建题库。provider 全部不可用时返回 `None`（对应 DummyTiku / DISABLE）。
    pub fn new(cfg: TikuConfig, data_dir: &Path) -> Option<Self> {
        if !cfg.enabled {
            return None;
        }
        let mut providers = Vec::new();
        for name in cfg.provider_list() {
            match name.as_str() {
                "TikuYanxi" => {
                    let tokens = cfg.token_list();
                    if tokens.is_empty() {
                        log::warn!("言溪题库未配置 token，已跳过");
                        continue;
                    }
                    providers.push(Provider::Yanxi { tokens });
                }
                "TikuGo" => providers.push(Provider::Go),
                "TikuLike" => {
                    let tokens = cfg.token_list();
                    if tokens.is_empty() {
                        log::warn!("LIKE 知识库未配置 token，已跳过");
                        continue;
                    }
                    providers.push(Provider::Like { tokens });
                }
                "TikuAdapter" => {
                    if cfg.adapter_url.trim().is_empty() {
                        log::warn!("TikuAdapter 未配置 url，已跳过");
                        continue;
                    }
                    providers.push(Provider::Adapter {
                        url: cfg.adapter_url.trim().to_string(),
                    });
                }
                "AI" => {
                    if cfg.ai_endpoint.trim().is_empty()
                        || cfg.ai_key.trim().is_empty()
                        || cfg.ai_model.trim().is_empty()
                    {
                        log::warn!("AI 大模型配置不完整（endpoint/key/model），已跳过");
                        continue;
                    }
                    providers.push(Provider::Ai);
                }
                "SiliconFlow" => {
                    if cfg.siliconflow_key.trim().is_empty() {
                        log::warn!("硅基流动未配置 key，已跳过");
                        continue;
                    }
                    providers.push(Provider::SiliconFlow);
                }
                other => log::warn!("未知题库 provider: {other}"),
            }
        }
        if providers.is_empty() {
            log::warn!(
                "自动答题已开启，但题库配置不完整（provider={}）：章节测验将被跳过",
                cfg.providers
            );
            return None;
        }
        let mut builder = reqwest::Client::builder()
            .timeout(Duration::from_secs(60))
            .danger_accept_invalid_certs(true); // 对应原实现 verify=False
        if !cfg.http_proxy.trim().is_empty() {
            match reqwest::Proxy::all(cfg.http_proxy.trim()) {
                Ok(proxy) => {
                    builder = builder.proxy(proxy);
                }
                Err(e) => log::warn!("题库代理配置无效，已忽略: {e}"),
            }
        }
        let client = builder.build().unwrap_or_default();
        Some(Self {
            cache: AnswerCache::load(data_dir),
            client,
            providers,
            feedback: Mutex::new(None),
            last_llm: Mutex::new(None),
            yanxi_token_idx: Mutex::new(0),
            last_go: Mutex::new(None),
            probe: Mutex::new(ProbeState::default()),
            cfg,
        })
    }

    /// 记录"题库有正常响应"（哪怕没搜到）。
    fn probe_responded(&self) {
        self.probe.lock().unwrap().responded = true;
    }

    /// 记录被流控/额度限制。
    fn probe_throttled(&self, provider: &'static str, message: String) {
        let mut p = self.probe.lock().unwrap();
        p.responded = true; // 服务有响应，只是暂时不给答案
        p.throttled = Some((provider, message));
    }

    /// 记录失败细节（网络/鉴权/配置）。
    fn probe_detail(&self, message: String) {
        let mut p = self.probe.lock().unwrap();
        if p.detail.len() < 5 {
            p.detail.push(message);
        }
    }

    /// provider 名称列表（供 UI 展示）。
    pub fn provider_names(&self) -> Vec<&'static str> {
        self.providers.iter().map(|p| p.name()).collect()
    }

    pub fn config(&self) -> &TikuConfig {
        &self.cfg
    }

    /// 设置上一轮错题反馈（重做时 AI 参考）。
    pub fn set_feedback(&self, feedback: Vec<String>) {
        *self.feedback.lock().unwrap() = if feedback.is_empty() {
            None
        } else {
            Some(feedback)
        };
    }

    /// 批量搜题。返回与题目等长的答案列表（`None` = 未搜到）。
    pub async fn query_all(&self, questions: &[Question]) -> Vec<Option<String>> {
        let mut results: Vec<Option<String>> = vec![None; questions.len()];
        let mut pending: Vec<usize> = Vec::new();

        // 1. 先过缓存
        for (idx, q) in questions.iter().enumerate() {
            let title = normalize_title(&q.title);
            if let Some(ans) = self.cache.get(&title) {
                results[idx] = Some(ans);
            } else {
                pending.push(idx);
            }
        }

        // 2. 逐 provider 查询未命中的题
        for provider in &self.providers {
            if pending.is_empty() {
                break;
            }
            // 已确认流控/额度耗尽的题库本次直接跳过（否则每题都要白等 3 次退避）
            if let Some(reason) = throttled_reason(provider.name()) {
                log::warn!(
                    "{} 当前不可用（{}），本次章节测验跳过该题库",
                    provider.name(),
                    reason
                );
                continue;
            }
            let mut next_pending = Vec::new();
            for &idx in &pending {
                if self.cfg.delay > 0.0 {
                    tokio::time::sleep(Duration::from_secs_f64(self.cfg.delay)).await;
                }
                let q = &questions[idx];
                match self.query_one(provider, q).await {
                    Some(ans) if check_answer(&ans, &q.q_type, &self.cfg) => {
                        self.cache.add(&normalize_title(&q.title), &ans);
                        results[idx] = Some(ans);
                    }
                    Some(_) => {
                        // 类型不符 → 丢弃，回退到下一个题库
                        next_pending.push(idx);
                    }
                    None => next_pending.push(idx),
                }
            }
            pending = next_pending;
        }
        results
    }

    /// 单题直查（不走缓存，供"测试题库"按钮用）。
    pub async fn query_direct(&self, q: &Question) -> DirectOutcome {
        self.probe.lock().unwrap().clone_from(&ProbeState::default());
        let mut first_name: Option<&'static str> = None;
        // 某个题库被限流不等于整条链不可用：记下来继续试后面的备选题库
        let mut throttled: Option<(&'static str, String)> = None;

        for provider in &self.providers {
            first_name.get_or_insert(provider.name());

            // 已知被流控/额度耗尽：不再发请求，直接记下原因
            if let Some(reason) = throttled_reason(provider.name()) {
                throttled.get_or_insert((provider.name(), reason));
                continue;
            }

            // 每个题库单独判断本次是否触发流控
            self.probe.lock().unwrap().throttled = None;
            if let Some(ans) = self.query_one(provider, q).await {
                if check_answer(&ans, &q.q_type, &self.cfg) {
                    return DirectOutcome::Hit {
                        answer: ans,
                        provider: provider.name(),
                    };
                }
            }
            if let Some((name, msg)) = self.probe.lock().unwrap().throttled.clone() {
                throttled.get_or_insert((name, msg));
            }
        }

        // 全部题库都没命中：优先报"被限流"（比"不可达"更准确）
        if let Some((provider, message)) = throttled {
            return DirectOutcome::Throttled { provider, message };
        }
        let probe = self.probe.lock().unwrap().clone();
        if probe.responded {
            DirectOutcome::Responded {
                provider: first_name.unwrap_or("题库"),
            }
        } else {
            DirectOutcome::Unavailable {
                detail: probe.detail.join("；"),
            }
        }
    }

    /// 单题查询（走指定 provider）。
    async fn query_one(&self, provider: &Provider, q: &Question) -> Option<String> {
        match provider {
            Provider::Yanxi { tokens } => self.query_yanxi(tokens, q).await,
            Provider::Go => self.query_go(q).await,
            Provider::Like { tokens } => self.query_like(tokens, q).await,
            Provider::Adapter { url } => self.query_adapter(url, q).await,
            Provider::Ai => self.query_ai(q).await,
            Provider::SiliconFlow => self.query_siliconflow(q).await,
        }
    }

    /// 言溪题库（对应 TikuYanxi）。
    async fn query_yanxi(&self, tokens: &[String], q: &Question) -> Option<String> {
        let client = &self.client;
        // token 轮换：额度不足时换下一个
        for _ in 0..tokens.len() {
            let token = {
                let mut idx = self.yanxi_token_idx.lock().unwrap();
                let t = tokens[*idx % tokens.len()].clone();
                *idx += 1;
                t
            };
            let resp = client
                .get("https://tk.enncy.cn/query")
                .query(&[("question", q.title.as_str()), ("token", token.as_str())])
                .send()
                .await
                .ok()?;
            self.probe_responded();
            let v: Value = resp.json().await.ok()?;
            // code 为 0 表示失败（token 次数不足等）
            if v.get("code").and_then(|c| c.as_i64()) == Some(0) {
                let msg = v
                    .get("data")
                    .and_then(|d| d.get("answer"))
                    .and_then(|a| a.as_str())
                    .unwrap_or("");
                if msg.contains("次数不足") {
                    continue; // 换下一个 token
                }
                return None;
            }
            let answer = v
                .get("data")
                .and_then(|d| d.get("answer"))
                .and_then(|a| a.as_str())?
                .trim()
                .to_string();
            if answer.is_empty() {
                return None;
            }
            return Some(answer);
        }
        None
    }

    /// GO 题（对应 TikuGo）。
    ///
    /// 免费题库，无需任何 token；IP 每日限额打满会触发流控
    /// （`李恒雅忙不过来啦`），按原版语义做退避重试。
    async fn query_go(&self, q: &Question) -> Option<String> {
        const RETRY_TIMES: u32 = 3;
        const RETRY_BACKOFF: f64 = 1.2;

        for attempt in 1..=RETRY_TIMES {
            // 节流（锁内只算等待时长，sleep 在锁外 —— MutexGuard 不能跨 await）
            let min_interval = self.cfg.go_min_interval.max(0.0);
            let wait = {
                let mut last = self.last_go.lock().unwrap();
                let wait = match *last {
                    Some(t) => (min_interval - t.elapsed().as_secs_f64()).max(0.0),
                    None => 0.0,
                };
                *last = Some(std::time::Instant::now());
                wait
            };
            if wait > 0.0 {
                tokio::time::sleep(Duration::from_secs_f64(wait)).await;
            }

            let client = &self.client;
            let mut req = client
                .post("https://q.icodef.com/wyn-nb?v=4")
                .form(&[("question", q.title.as_str())]);
            if !self.cfg.go_authorization.is_empty() {
                req = req.header("Authorization", &self.cfg.go_authorization);
            }
            let resp = match req.send().await {
                Ok(r) => r,
                Err(e) => {
                    log::warn!("GO题查询异常 ({attempt}/{RETRY_TIMES}): {e}");
                    self.probe_detail(format!("GO题网络异常: {e}"));
                    if attempt < RETRY_TIMES {
                        let backoff = (RETRY_BACKOFF * attempt as f64).max(min_interval);
                        tokio::time::sleep(Duration::from_secs_f64(backoff)).await;
                        continue;
                    }
                    return None;
                }
            };
            self.probe_responded();
            let v: Value = match resp.json().await {
                Ok(v) => v,
                Err(e) => {
                    self.probe_detail(format!("GO题返回内容不是 JSON: {e}"));
                    return None;
                }
            };
            let code = v
                .get("code")
                .and_then(|c| c.as_i64().or_else(|| c.as_str().and_then(|s| s.parse().ok())));
            let answer = v
                .get("data")
                .and_then(|d| d.as_str())
                .unwrap_or("")
                .trim()
                .to_string();
            let msg = v.get("msg").and_then(|m| m.as_str()).unwrap_or("");

            if code == Some(1) && !answer.is_empty() && !answer.contains("李恒雅") {
                return Some(answer);
            }

            // 流控 / 未命中：流控按退避重试；未命中直接放弃
            let throttled = answer.contains("流控限制")
                || answer.contains("速度太快")
                || answer.contains("并发限制")
                || answer.contains("忙不过来")
                || msg.contains("流控限制")
                || msg.contains("忙不过来");
            if throttled {
                let text = if msg.is_empty() { answer.clone() } else { msg.to_string() };
                if attempt < RETRY_TIMES {
                    let backoff = (RETRY_BACKOFF * attempt as f64).max(min_interval);
                    log::warn!("GO题触发流控，{backoff:.1}s 后重试 ({attempt}/{RETRY_TIMES})：{text}");
                    tokio::time::sleep(Duration::from_secs_f64(backoff)).await;
                    continue;
                }
                // 重试用尽仍被限：进程内标记 10 分钟，后续题目不再白等
                mark_throttled("GO题", &text);
                self.probe_throttled("GO题", text);
                return None;
            }
            return None;
        }
        None
    }

    /// LIKE 知识库（对应 TikuLike）。
    async fn query_like(&self, tokens: &[String], q: &Question) -> Option<String> {
        let type_prefix = match q.q_type.as_str() {
            "single" => "【单选题】",
            "multiple" => "【多选题】",
            "completion" => "【填空题】",
            "judgement" => "【判断题】",
            _ => "【其他类型题目】",
        };
        let mut query = format!("{type_prefix}{}\n", q.title);
        if q.q_type == "single" || q.q_type == "multiple" {
            query.push_str(&format!("选项为: {}\n", q.options.join(", ")));
        }
        let client = &self.client;
        // 轮换 token（余额由服务端判定，失败即换）
        for token in tokens {
            let body = json!({
                "query": query,
                "model": self.cfg.like_model,
                "search": self.cfg.like_search,
                "vision": self.cfg.like_vision,
            });
            let resp = client
                .post("https://app.datam.site/api/v1/query")
                .header("Authorization", format!("Bearer {token}"))
                .json(&body)
                .timeout(Duration::from_secs(300))
                .send()
                .await
                .ok()?;
            if resp.status().as_u16() != 200 {
                self.probe_detail(format!(
                    "LIKE知识库返回 HTTP {}",
                    resp.status().as_u16()
                ));
                continue;
            }
            self.probe_responded();
            let v: Value = resp.json().await.ok()?;
            let output = v.get("results")?.get("output")?;
            let q_type = output.get("questionType")?.as_str()?;
            let answer = output.get("answer")?;
            let text = match q_type {
                "CHOICE" => {
                    let opts = answer.get("selectedOptions")?.as_array()?;
                    opts.iter()
                        .filter_map(|o| o.as_str())
                        .filter(|s| !s.trim().is_empty())
                        .collect::<Vec<_>>()
                        .join("\n")
                }
                "FILL_IN_BLANK" => {
                    let blanks = answer.get("blanks")?.as_array()?;
                    blanks
                        .iter()
                        .filter_map(|b| b.as_str())
                        .filter(|s| !s.trim().is_empty())
                        .collect::<Vec<_>>()
                        .join("\n")
                }
                "JUDGMENT" => {
                    if answer.get("isCorrect")?.as_bool()? {
                        "正确".to_string()
                    } else {
                        "错误".to_string()
                    }
                }
                _ => answer.get("otherText")?.as_str()?.to_string(),
            };
            if !text.trim().is_empty() {
                return Some(text.trim().to_string());
            }
        }
        None
    }

    /// TikuAdapter（对应 TikuAdapter）。
    async fn query_adapter(&self, url: &str, q: &Question) -> Option<String> {
        let type_code = match q.q_type.as_str() {
            "single" => 0,
            "multiple" => 1,
            "completion" => 2,
            "judgement" => 3,
            _ => 4,
        };
        let body = json!({
            "question": q.title,
            "options": q.option_texts(),
            "type": type_code,
        });
        let client = &self.client;
        let resp = client.post(url).json(&body).send().await.ok()?;
        self.probe_responded();
        let v: Value = resp.json().await.ok()?;
        let best = v.get("answer")?.get("bestAnswer")?.as_array()?;
        let joined = best
            .iter()
            .filter_map(|a| a.as_str())
            .collect::<Vec<_>>()
            .join("\n")
            .trim()
            .to_string();
        if joined.is_empty() {
            None
        } else {
            Some(joined)
        }
    }

    /// OpenAI 兼容大模型（对应 AI）。
    async fn query_ai(&self, q: &Question) -> Option<String> {
        let system = ai_system_prompt(&q.q_type);
        // 选项去掉字母前缀，防止模型直接吐字母
        let options = q.option_texts().join("\n");
        let user = if q.q_type == "single" || q.q_type == "multiple" {
            format!("题目：{}\n选项：{}", q.title, options)
        } else {
            format!("题目：{}", q.title)
        };

        let mut messages = vec![json!({"role": "system", "content": system})];
        if let Some(fb) = self.feedback.lock().unwrap().as_ref() {
            let mut lines = vec![
                "你上一次作答的章节检测中有以下题目回答错误，\
                 请根据题目与正确答案仔细思考错因，纠正你的判断，本次作答务必保证每道题都正确："
                    .to_string(),
            ];
            lines.extend(fb.iter().cloned());
            messages.push(json!({"role": "system", "content": lines.join("\n")}));
        }
        messages.push(json!({"role": "user", "content": user}));

        let mut body = json!({
            "model": self.cfg.ai_model,
            "messages": messages,
            "stream": false,
        });
        // DeepSeek V4 默认开启思考模式，可能返回空 content —— 显式关闭
        if self.cfg.ai_endpoint.to_lowercase().contains("api.deepseek.com")
            && self.cfg.ai_model.to_lowercase().starts_with("deepseek-v4")
        {
            body["thinking"] = json!({"type": "disabled"});
        }
        // 与 Python 的 OpenAI(base_url=...) 语义一致：用户填 .../v1 也能用
        let endpoint = normalize_chat_endpoint(&self.cfg.ai_endpoint);
        let content = self
            .chat_completion(
                &endpoint,
                &self.cfg.ai_key,
                &body,
                self.cfg.min_interval_seconds,
            )
            .await?;
        parse_ai_answer(&content)
    }

    /// 硅基流动（对应 SiliconFlow）。
    async fn query_siliconflow(&self, q: &Question) -> Option<String> {
        let system = match q.q_type.as_str() {
            "single" => "本题为单选题，请根据题目和选项选择唯一正确答案，输出的是选项的具体内容，而不是内容前的ABCD，并以JSON格式输出：示例回答：{\"Answer\": [\"正确选项内容\"]}。除此之外不要输出任何多余的内容，也不要使用MD语法。",
            "multiple" => "本题为多选题，请选择所有正确选项，输出的是选项的具体内容，而不是内容前的ABCD，以JSON格式输出：示例回答：{\"Answer\": [\"选项1\",\"选项2\"]}。除此之外不要输出任何多余的内容，也不要使用MD语法。",
            "completion" => "本题为填空题，请直接给出填空内容，以JSON格式输出：示例回答：{\"Answer\": [\"答案文本\"]}。除此之外不要输出任何多余的内容，也不要使用MD语法。",
            "judgement" => "本题为判断题，请回答'正确'或'错误'，以JSON格式输出：示例回答：{\"Answer\": [\"正确\"]}。除此之外不要输出任何多余的内容，也不要使用MD语法。",
            _ => "本题为简答题，请根据题目给出答案，以JSON格式输出：示例回答：{\"Answer\": [\"答案文本\"]}。除此之外不要输出任何多余的内容，也不要使用MD语法。",
        };
        let options = q.option_texts().join("\n");
        let body = json!({
            "model": self.cfg.siliconflow_model,
            "messages": [
                {"role": "system", "content": system},
                {"role": "user", "content": format!("题目：{}\n选项：{}", q.title, options)},
            ],
            "stream": false,
            "max_tokens": 4096,
            "temperature": 0.7,
            "top_p": 0.7,
            "response_format": {"type": "text"},
        });
        let endpoint = normalize_chat_endpoint(&self.cfg.siliconflow_endpoint);
        let content = self
            .chat_completion(
                &endpoint,
                &self.cfg.siliconflow_key,
                &body,
                self.cfg.min_interval_seconds,
            )
            .await?;
        parse_ai_answer(&content)
    }

    /// 调用 OpenAI 兼容的 chat/completions，返回 message.content。
    async fn chat_completion(
        &self,
        endpoint: &str,
        key: &str,
        body: &Value,
        min_interval: f64,
    ) -> Option<String> {
        // 限流（锁内只算等待时长，sleep 在锁外 —— MutexGuard 不能跨 await）
        if min_interval > 0.0 {
            let wait = {
                let mut last = self.last_llm.lock().unwrap();
                let wait = match *last {
                    Some(t) => (min_interval - t.elapsed().as_secs_f64()).max(0.0),
                    None => 0.0,
                };
                *last = Some(std::time::Instant::now());
                wait
            };
            if wait > 0.0 {
                tokio::time::sleep(Duration::from_secs_f64(wait)).await;
            }
        }
        let client = &self.client;
        let resp = client
            .post(endpoint)
            .header("Authorization", format!("Bearer {key}"))
            .header("Content-Type", "application/json")
            .json(body)
            .timeout(Duration::from_secs(120))
            .send()
            .await
            .ok()?;
        if resp.status().as_u16() != 200 {
            let status = resp.status();
            let text = resp.text().await.unwrap_or_default();
            let brief: String = text.chars().take(160).collect();
            log::warn!("大模型请求失败 {status}: {brief}");
            self.probe_detail(format!("大模型请求失败 HTTP {status}: {brief}"));
            return None;
        }
        self.probe_responded();
        let v: Value = resp.json().await.ok()?;
        v.get("choices")?
            .get(0)?
            .get("message")?
            .get("content")?
            .as_str()
            .map(|s| s.to_string())
    }

}


/// 端点归一：允许用户只填 base_url（如 https://api.deepseek.com/v1），
/// 自动补全 /chat/completions；已带完整路径则原样使用。
fn normalize_chat_endpoint(endpoint: &str) -> String {
    let e = endpoint.trim().trim_end_matches('/');
    if e.ends_with("/chat/completions") {
        e.to_string()
    } else {
        format!("{e}/chat/completions")
    }
}

fn ai_system_prompt(q_type: &str) -> &'static str {
    match q_type {
        "single" => "本题为单选题，你只能选择一个选项，请根据题目和选项回答问题，以json格式输出正确的选项内容，示例回答：{\"Answer\": [\"答案\"]}。除此之外不要输出任何多余的内容，也不要使用MD语法。如果你使用了互联网搜索，也请不要返回搜索的结果和参考资料",
        "multiple" => "本题为多选题，你必须选择两个或以上选项，请根据题目和选项回答问题，以json格式输出正确的选项内容，示例回答：{\"Answer\": [\"答案1\",\n\"答案2\",\n\"答案3\"]}。除此之外不要输出任何多余的内容，也不要使用MD语法。如果你使用了互联网搜索，也请不要返回搜索的结果和参考资料",
        "completion" => "本题为填空题，你必须根据语境和相关知识填入合适的内容，请根据题目回答问题，以json格式输出正确的答案，示例回答：{\"Answer\": [\"答案\"]}。除此之外不要输出任何多余的内容，也不要使用MD语法。",
        "judgement" => "本题为判断题，你只能回答正确或者错误，请根据题目回答问题，以json格式输出正确的答案，示例回答：{\"Answer\": [\"正确\"]}。除此之外不要输出任何多余的内容，也不要使用MD语法。",
        _ => "本题为简答题，你必须根据语境和相关知识填入合适的内容，请根据题目回答问题，以json格式输出正确的答案，示例回答：{\"Answer\": [\"这是我的答案\"]}。除此之外不要输出任何多余的内容，也不要使用MD语法。",
    }
}

/// 解析大模型输出（容忍 ```json 包裹）。
fn parse_ai_answer(content: &str) -> Option<String> {
    let stripped = strip_md_json_wrapper(content);
    let v: Value = serde_json::from_str(&stripped).ok()?;
    let arr = v.get("Answer")?.as_array()?;
    let joined = arr
        .iter()
        .filter_map(|a| a.as_str())
        .collect::<Vec<_>>()
        .join("\n")
        .trim()
        .to_string();
    if joined.is_empty() {
        None
    } else {
        Some(joined)
    }
}

fn strip_md_json_wrapper(s: &str) -> String {
    let t = s.trim();
    if let Some(rest) = t.strip_prefix("```") {
        // ```json ... ```
        let rest = rest.strip_prefix("json").unwrap_or(rest);
        if let Some(end) = rest.rfind("```") {
            return rest[..end].trim().to_string();
        }
    }
    t.to_string()
}

// ---------------- 答案校验（对应 api/answer_check.py） ----------------

/// 校验答案类型是否与题型匹配（不匹配则丢弃，回退下一个题库）。
pub fn check_answer(answer: &str, q_type: &str, cfg: &TikuConfig) -> bool {
    match q_type {
        "single" => check_single(answer) && judgement_value(answer, cfg) == -1,
        "multiple" => cut(answer).is_some_and(|v| !v.is_empty())
            && judgement_value(answer, cfg) == -1,
        "completion" => !answer.is_empty(),
        "judgement" => judgement_value(answer, cfg) != -1,
        _ => true, // 未知类型不匹配
    }
}

/// 单选答案不应含"多段答案"分隔符（句内逗号是标点，不算）。
fn check_single(answer: &str) -> bool {
    let text = answer.trim();
    if text.is_empty() {
        return false;
    }
    for sep in ["\n", "|", "#", "\t", "\r", "、"] {
        if text.split(sep).filter(|p| !p.trim().is_empty()).count() > 1 {
            return false;
        }
    }
    true
}

/// 判断题答案归一：1 = 正确，0 = 错误，-1 = 无法判断。
pub fn judgement_value(answer: &str, cfg: &TikuConfig) -> i8 {
    let val = answer.trim().to_lowercase();
    if ["true", "t", "1", "对", "正确", "√", "是", "yes", "y"].contains(&val.as_str())
        || cfg.true_words().contains(&val)
    {
        return 1;
    }
    if [
        "false", "f", "0", "错", "错误", "×", "否", "no", "n", "不对", "不正确",
    ]
    .contains(&val.as_str())
        || cfg.false_words().contains(&val)
    {
        return 0;
    }
    -1
}

/// 切分多段答案（对应 answer_check.cut）。
pub fn cut(answer: &str) -> Option<Vec<String>> {
    const CUT_CHARS: &[char] = &[
        '\n', ',', '，', '|', '\r', '\t', '#', '*', '-', '_', '+', '@', '~', '/', '\\', '.', '&',
        ' ', '、',
    ];
    for &c in CUT_CHARS {
        if !answer.contains(c) {
            continue;
        }
        let parts: Vec<String> = answer
            .split(c)
            .map(|s| s.trim().to_string())
            .filter(|s| !s.is_empty())
            .collect();
        if !parts.is_empty() {
            return Some(parts);
        }
    }
    let stripped = answer.trim();
    if stripped.is_empty() {
        None
    } else {
        Some(vec![stripped.to_string()])
    }
}

// ---------------- 选项匹配（对应 base.py 的 clean_res / is_subsequence / best_option_by_similarity） ----------------

/// 去掉开头的字母编号与句内标点（对应 clean_res）。
pub fn clean_answer_text(s: &str) -> String {
    let mut out = s.trim().to_string();
    if out.chars().count() > 1 {
        // 去掉开头 `[A-Za-z]` + 可选分隔符
        let re = regex::Regex::new(r"^[A-Za-z]\s*[.、:：)?）]?\s*").unwrap();
        out = re.replace(&out, "").to_string();
    }
    // 去掉句内标点
    let re2 = regex::Regex::new(r"[.,!?;:，。！？；：]").unwrap();
    out = re2.replace_all(&out, "").to_string();
    out.trim().to_string()
}

/// a 是否为 o 的子序列（忽略大小写，对应 is_subsequence）。
pub fn is_subsequence(a: &str, o: &str) -> bool {
    let o_lower = o.to_lowercase();
    let mut it = o_lower.chars();
    a.to_lowercase().chars().all(|c| it.any(|x| x == c))
}

/// 去掉选项开头的字母编号（对应 get_option_text）。
pub fn strip_option_prefix(option: &str) -> String {
    let re = regex::Regex::new(r"^[A-Za-z]\s*[.、:：)?）]?\s*").unwrap();
    re.replace(option, "").trim().to_string()
}

/// 文本归一化（对应 normalize_text）。
pub fn normalize_text(text: &str) -> String {
    let mut s = text.to_string();
    for (from, to) in [('⻛', '风'), ('⻔', '门'), ('⻋', '车'), ('⻢', '马')] {
        s = s.replace(from, &to.to_string());
    }
    let re1 = regex::Regex::new(r"^[A-Za-z]\s*[.、:：)?）]?\s*").unwrap();
    s = re1.replace(&s, "").to_string();
    let re2 = regex::Regex::new(r"\s+").unwrap();
    s = re2.replace_all(&s, "").to_string();
    let re3 = regex::Regex::new(r#"[，。！？；：,.!?;:()（）\[\]【】"“”‘’\-_/\\|]"#).unwrap();
    s = re3.replace_all(&s, "").to_string();
    s.to_lowercase()
}

/// 按相似度找最匹配选项，返回选项字母（对应 best_option_by_similarity）。
pub fn best_option_by_similarity(target: &str, options: &[String], threshold: f64) -> String {
    if target.is_empty() || options.is_empty() {
        return String::new();
    }
    let target_norm = normalize_text(target);
    if target_norm.is_empty() {
        return String::new();
    }
    let mut best_letter = String::new();
    let mut best_score = 0.0;
    for option in options {
        let option_norm = normalize_text(&strip_option_prefix(option));
        if option_norm.is_empty() {
            continue;
        }
        let score = similarity(&target_norm, &option_norm);
        if score > best_score {
            best_score = score;
            best_letter = option.chars().next().map(|c| c.to_string()).unwrap_or_default();
        }
    }
    if best_score >= threshold {
        best_letter
    } else {
        String::new()
    }
}

/// 序列相似度（对应 difflib.SequenceMatcher.ratio）。
pub fn similarity(a: &str, b: &str) -> f64 {
    if a.is_empty() && b.is_empty() {
        return 1.0;
    }
    if a.is_empty() || b.is_empty() {
        return 0.0;
    }
    let a: Vec<char> = a.chars().collect();
    let b: Vec<char> = b.chars().collect();
    // 最长公共子序列长度（SequenceMatcher.ratio = 2*M/T，M 为匹配块总长）
    let (n, m) = (a.len(), b.len());
    let mut prev = vec![0usize; m + 1];
    let mut cur = vec![0usize; m + 1];
    for i in 1..=n {
        for j in 1..=m {
            cur[j] = if a[i - 1] == b[j - 1] {
                prev[j - 1] + 1
            } else {
                cur[j - 1].max(prev[j])
            };
        }
        std::mem::swap(&mut prev, &mut cur);
        cur.fill(0);
    }
    let lcs = prev[m];
    2.0 * lcs as f64 / (n + m) as f64
}

/// 题干预处理（对应 query 的 `sub(r'^\d+','')` + 去分值后缀）。
pub fn normalize_title(title: &str) -> String {
    let re1 = regex::Regex::new(r"^\d+").unwrap();
    let s = re1.replace(title, "").to_string();
    let re2 = regex::Regex::new(r"（\d+\.\d+分）$").unwrap();
    re2.replace(&s, "").to_string()
}

/// 随机答案（对应 random_answer）——题库未命中时的兜底。
pub fn random_answer(options: &[String], q_type: &str) -> String {
    use rand::prelude::*;
    match q_type {
        "multiple" => {
            if options.is_empty() {
                return String::new();
            }
            let available = options.len();
            let select_count = if available <= 1 {
                available
            } else {
                let max_possible = available.min(4);
                let min_possible = available.min(2);
                rand::rng().random_range(min_possible..=max_possible)
            };
            let mut pool: Vec<&String> = options.iter().collect();
            pool.shuffle(&mut rand::rng());
            let mut letters: Vec<String> = pool
                .iter()
                .take(select_count)
                .map(|o| o.chars().next().map(|c| c.to_string()).unwrap_or_default())
                .filter(|s| !s.is_empty())
                .collect();
            letters.sort();
            letters.dedup();
            letters.join("")
        }
        "single" => options
            .choose(&mut rand::rng())
            .and_then(|o| o.chars().next())
            .map(|c| c.to_string())
            .unwrap_or_default(),
        "judgement" => {
            if rand::random::<bool>() {
                "true".into()
            } else {
                "false".into()
            }
        }
        _ => String::new(),
    }
}

/// 把题库答案转成学习通表单里的答案值（对应 study_work 的填答逻辑）。
///
/// 返回 `(答案值, 是否命中题库)`；未命中时用随机答案并标记 `false`。
pub fn fill_answer(q: &Question, tiku_answer: Option<&str>, cfg: &TikuConfig) -> (String, bool) {
    let Some(res) = tiku_answer else {
        return (random_answer(&q.options, &q.q_type), false);
    };

    let answer = match q.q_type.as_str() {
        "multiple" => {
            // 多选：把答案切段，逐段匹配选项字母
            let mut letters = String::new();
            if let Some(parts) = cut(res) {
                for part in clean_all(&parts) {
                    let mut matched = false;
                    for o in &q.options {
                        if is_subsequence(&part, o) {
                            letters.push_str(&o.chars().next().map(|c| c.to_string()).unwrap_or_default());
                            matched = true;
                            break;
                        }
                    }
                    if !matched {
                        let best = best_option_by_similarity(&part, &q.options, 0.8);
                        if !best.is_empty() {
                            letters.push_str(&best);
                        }
                    }
                }
            }
            // 排序去重，否则提交失败
            let mut chars: Vec<char> = letters.chars().collect();
            chars.sort();
            chars.dedup();
            chars.into_iter().collect::<String>()
        }
        "single" => {
            let cleaned = clean_answer_text(res);
            let mut found = String::new();
            for o in &q.options {
                if is_subsequence(&cleaned, o) {
                    found = o.chars().next().map(|c| c.to_string()).unwrap_or_default();
                    break;
                }
            }
            if found.is_empty() {
                found = best_option_by_similarity(&cleaned, &q.options, 0.8);
            }
            found
        }
        "judgement" => {
            if judgement_value(res, cfg) == 1 {
                "true".into()
            } else if judgement_value(res, cfg) == 0 {
                "false".into()
            } else if rand::random::<bool>() {
                "true".into()
            } else {
                "false".into()
            }
        }
        _ => res.to_string(), // 填空/简答直接用答案
    };

    if answer.is_empty() {
        // 找到答案但匹配不上选项 → 随机（对应原实现）
        (random_answer(&q.options, &q.q_type), false)
    } else {
        (answer, true)
    }
}

/// 批量 clean（对应 clean_res）。
fn clean_all(parts: &[String]) -> Vec<String> {
    parts.iter().map(|p| clean_answer_text(p)).collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn cfg() -> TikuConfig {
        TikuConfig::default()
    }

    #[test]
    fn test_normalize_title() {
        assert_eq!(normalize_title("1. 中国的首都是哪里"), ". 中国的首都是哪里");
        assert_eq!(normalize_title("中国的首都是哪里（2.0分）"), "中国的首都是哪里");
    }

    #[test]
    fn test_judgement_value() {
        assert_eq!(judgement_value("正确", &cfg()), 1);
        assert_eq!(judgement_value("true", &cfg()), 1);
        assert_eq!(judgement_value("错误", &cfg()), 0);
        assert_eq!(judgement_value("false", &cfg()), 0);
        assert_eq!(judgement_value("B", &cfg()), -1);
    }

    #[test]
    fn test_check_answer_single() {
        // 句内逗号是标点，不应判为多选
        assert!(check_answer("北京, 中国", "single", &cfg()));
        // 明显多段 → 非单选
        assert!(!check_answer("北京\n上海", "single", &cfg()));
        assert!(!check_answer("A、B", "single", &cfg()));
    }

    #[test]
    fn test_check_answer_judgement() {
        assert!(check_answer("正确", "judgement", &cfg()));
        assert!(!check_answer("北京", "judgement", &cfg()));
    }

    #[test]
    fn test_is_subsequence() {
        assert!(is_subsequence("北京", "A. 北京市"));
        assert!(!is_subsequence("南京", "A. 北京市"));
    }

    #[test]
    fn test_strip_option_prefix() {
        assert_eq!(strip_option_prefix("A. 北京"), "北京");
        assert_eq!(strip_option_prefix("B、上海"), "上海");
        assert_eq!(strip_option_prefix("北京"), "北京");
    }

    #[test]
    fn test_similarity() {
        assert!((similarity("北京", "北京") - 1.0).abs() < 1e-9);
        assert!(similarity("北京", "北京市") >= 0.79);
        assert!(similarity("北京", "上海") < 0.5);
    }

    #[test]
    fn test_fill_answer_single() {
        let q = Question {
            id: "1".into(),
            title: "中国的首都是？".into(),
            options: vec!["A. 北京".into(), "B. 上海".into(), "C. 广州".into()],
            q_type: "single".into(),
            type_code: "0".into(),
        };
        let (ans, hit) = fill_answer(&q, Some("北京"), &cfg());
        assert_eq!(ans, "A");
        assert!(hit);
        // 相似度兜底
        let (ans2, hit2) = fill_answer(&q, Some("北京市"), &cfg());
        assert_eq!(ans2, "A");
        assert!(hit2);
    }

    #[test]
    fn test_fill_answer_multiple() {
        let q = Question {
            id: "2".into(),
            title: "以下哪些是直辖市？".into(),
            options: vec!["A. 北京".into(), "B. 上海".into(), "C. 广州".into()],
            q_type: "multiple".into(),
            type_code: "1".into(),
        };
        let (ans, hit) = fill_answer(&q, Some("北京\n上海"), &cfg());
        assert_eq!(ans, "AB");
        assert!(hit);
        // 顺序无关 + 去重
        let (ans2, _) = fill_answer(&q, Some("上海,北京,北京"), &cfg());
        assert_eq!(ans2, "AB");
    }

    #[test]
    fn test_fill_answer_judgement() {
        let q = Question {
            id: "3".into(),
            title: "地球是圆的".into(),
            options: vec![],
            q_type: "judgement".into(),
            type_code: "3".into(),
        };
        assert_eq!(fill_answer(&q, Some("正确"), &cfg()).0, "true");
        assert_eq!(fill_answer(&q, Some("错误"), &cfg()).0, "false");
    }

    #[test]
    fn test_fill_answer_completion() {
        let q = Question {
            id: "4".into(),
            title: "中国的首都是____".into(),
            options: vec![],
            q_type: "completion".into(),
            type_code: "2".into(),
        };
        let (ans, hit) = fill_answer(&q, Some("北京"), &cfg());
        assert_eq!(ans, "北京");
        assert!(hit);
    }

    #[test]
    fn test_fill_answer_miss_random() {
        let q = Question {
            id: "5".into(),
            title: "中国的首都是？".into(),
            options: vec!["A. 北京".into(), "B. 上海".into()],
            q_type: "single".into(),
            type_code: "0".into(),
        };
        // 题库没搜到 → 随机，且标记未命中
        let (ans, hit) = fill_answer(&q, None, &cfg());
        assert!(["A", "B"].contains(&ans.as_str()));
        assert!(!hit);
        // 搜到的答案匹配不上任何选项 → 也退回随机
        let (ans2, hit2) = fill_answer(&q, Some("纽约"), &cfg());
        assert!(["A", "B"].contains(&ans2.as_str()));
        assert!(!hit2);
    }

    #[test]
    fn test_parse_ai_answer() {
        assert_eq!(
            parse_ai_answer(r#"{"Answer": ["北京", "上海"]}"#).unwrap(),
            "北京\n上海"
        );
        assert_eq!(
            parse_ai_answer("```json\n{\"Answer\": [\"北京\"]}\n```").unwrap(),
            "北京"
        );
        assert!(parse_ai_answer("我不知道").is_none());
    }

    #[test]
    fn test_cut() {
        assert_eq!(cut("北京\n上海").unwrap(), vec!["北京", "上海"]);
        assert_eq!(cut("北京").unwrap(), vec!["北京"]);
        assert!(cut("   ").is_none());
    }

    #[test]
    fn test_random_answer_single() {
        let options = vec!["A. 北京".to_string(), "B. 上海".to_string()];
        let ans = random_answer(&options, "single");
        assert!(["A", "B"].contains(&ans.as_str()));
    }

    #[test]
    fn test_random_answer_multiple_sorted() {
        let options = vec![
            "A. 北京".to_string(),
            "B. 上海".to_string(),
            "C. 广州".to_string(),
            "D. 深圳".to_string(),
        ];
        let ans = random_answer(&options, "multiple");
        assert!(ans.len() >= 2 && ans.len() <= 4);
        // 必须有序且无重复（否则提交失败）
        let chars: Vec<char> = ans.chars().collect();
        let mut sorted = chars.clone();
        sorted.sort();
        sorted.dedup();
        assert_eq!(chars, sorted);
    }

    #[test]
    fn test_default_is_zero_config_go() {
        // 零配置默认：默认启用 + GO 题（免 token）+ 自动提交
        let cfg = TikuConfig::default();
        assert!(cfg.enabled);
        assert_eq!(cfg.provider_list(), vec!["TikuGo".to_string()]);
        assert!(cfg.submit);
        // GO 题不需要任何密钥就能构建出可用题库
        assert!(Tiku::new(cfg, Path::new(".")).is_some());
    }

    #[test]
    fn test_tiku_provider_chain() {
        let mut cfg = TikuConfig::default();
        cfg.enabled = true;
        cfg.providers = "TikuYanxi,AI".into();
        cfg.tokens = "tk1,tk2".into();
        cfg.ai_endpoint = "https://api.example.com/v1/chat/completions".into();
        cfg.ai_key = "sk-x".into();
        cfg.ai_model = "gpt-4o-mini".into();
        let tiku = Tiku::new(cfg, Path::new(".")).unwrap();
        assert_eq!(tiku.provider_names(), vec!["言溪题库", "AI大模型"]);
    }

    #[test]
    fn test_tiku_skips_unconfigured_provider() {
        let mut cfg = TikuConfig::default();
        cfg.enabled = true;
        cfg.providers = "TikuYanxi".into(); // 无 token
        assert!(Tiku::new(cfg, Path::new(".")).is_none());
    }
}

#[cfg(test)]
mod endpoint_tests {
    use super::*;

    #[test]
    fn test_normalize_chat_endpoint() {
        // 只填 base_url（Python 的 OpenAI(base_url=...) 语义）
        assert_eq!(
            normalize_chat_endpoint("https://api.deepseek.com/v1"),
            "https://api.deepseek.com/v1/chat/completions"
        );
        assert_eq!(
            normalize_chat_endpoint("https://api.deepseek.com/v1/"),
            "https://api.deepseek.com/v1/chat/completions"
        );
        // 已带完整路径：原样保留
        assert_eq!(
            normalize_chat_endpoint("https://api.siliconflow.cn/v1/chat/completions"),
            "https://api.siliconflow.cn/v1/chat/completions"
        );
    }
}
