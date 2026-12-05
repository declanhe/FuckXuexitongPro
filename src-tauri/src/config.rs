//! 应用配置（倍速 / 完成阈值 / 时限 / 自动答题），持久化到用户数据目录。

use std::path::Path;

use serde::{Deserialize, Serialize};

use crate::core::tiku::TikuConfig;

/// 应用配置。
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct AppConfig {
    /// 播放倍速：0 = 平台最高（学习通为 2.0x，与 chaoxing 脚本的速度上限一致）。
    pub speed: f64,
    /// 完成阈值：播放进度超过该比例视为完成（默认 1.0，刷满整个视频）。
    pub end_threshold: f64,
    /// 单门课程学习时限（分钟，0 = 不限）
    pub limit_minutes: u64,
    /// 关闭窗口时最小化到托盘继续刷课（默认开启）
    pub minimize_to_tray: bool,
    /// 章节测验自动答题（题库）配置
    #[serde(default)]
    pub tiku: TikuConfig,
}

impl Default for AppConfig {
    fn default() -> Self {
        Self {
            speed: 0.0,
            end_threshold: 1.0,
            limit_minutes: 0,
            minimize_to_tray: true,
            tiku: TikuConfig::default(),
        }
    }
}

impl AppConfig {
    pub fn load(data_dir: &Path) -> Self {
        let path = data_dir.join("config.json");
        match std::fs::read_to_string(&path) {
            // 旧配置没有 tiku 字段：靠字段级 serde(default) 补齐，不当成解析失败
            Ok(s) => {
                let mut cfg: AppConfig = serde_json::from_str(&s).unwrap_or_default();
                cfg.migrate_tiku();
                cfg
            }
            Err(_) => Self::default(),
        }
    }

    /// v1.1.0 → v1.0.2 迁移：v1.1.0 的默认值是"不启用 + 无题库 + 不提交"，
    /// 用户从没动过的话等于白白跳过测验。凡是仍等于这组旧默认的
    /// （说明用户没改过设置），升级为新的零配置默认（GO 题 + 自动提交）；
    /// 用户明确改过的（哪怕改的是"关掉"）一律保留，不越权。
    fn migrate_tiku(&mut self) {
        let t = &mut self.tiku;
        let untouched = !t.enabled
            && t.providers.trim().is_empty()
            && !t.submit
            && t.tokens.trim().is_empty()
            && t.ai_endpoint.trim().is_empty()
            && t.ai_key.trim().is_empty()
            && t.siliconflow_key.trim().is_empty()
            && t.adapter_url.trim().is_empty();
        if untouched {
            *t = TikuConfig::default();
        }
    }

    /// 从字符串加载（测试用，与 load 的解析路径一致含迁移）。
    fn load_with(raw: &str) -> Self {
        let mut cfg: AppConfig = serde_json::from_str(raw).unwrap_or_default();
        cfg.migrate_tiku();
        cfg
    }

    pub fn save(&self, data_dir: &Path) -> std::io::Result<()> {
        let path = data_dir.join("config.json");
        let json = serde_json::to_string_pretty(self).unwrap_or_default();
        std::fs::write(path, json)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// 旧版本配置没有 tiku 字段：serde(default) 落成当前默认（零配置 GO 题），
    /// 必须能正常加载，不能整份丢弃
    #[test]
    fn test_old_config_without_tiku() {
        let raw = r#"{"speed":2.0,"end_threshold":1.0,"limit_minutes":0,"minimize_to_tray":true}"#;
        let mut cfg: AppConfig = serde_json::from_str(raw).unwrap();
        assert_eq!(cfg.speed, 2.0);
        // tiku 缺失 → 默认 = 零配置可用（GO 题 + 自动提交）
        assert!(cfg.tiku.enabled);
        assert_eq!(cfg.tiku.provider_list(), vec!["TikuGo".to_string()]);
        assert!(cfg.tiku.submit);
        // 迁移是幂等的：不改变已是新默认的配置
        cfg.migrate_tiku();
        assert!(cfg.tiku.enabled);
        assert_eq!(cfg.tiku.provider_list(), vec!["TikuGo".to_string()]);
    }

    /// 题库配置只写部分字段时，其余字段用默认值
    #[test]
    fn test_tiku_partial_json() {
        let cfg: TikuConfig = serde_json::from_str(r#"{"enabled":true,"providers":"AI"}"#).unwrap();
        assert!(cfg.enabled);
        assert_eq!(cfg.providers, "AI");
        assert_eq!(cfg.max_retries, 3);
        assert_eq!(cfg.siliconflow_endpoint, "https://api.siliconflow.cn/v1/chat/completions");
    }

    /// 新配置往返（含题库字段）
    #[test]
    fn test_roundtrip_with_tiku() {
        let mut cfg = AppConfig::default();
        cfg.tiku.enabled = true;
        cfg.tiku.providers = "TikuGo,AI".into();
        cfg.tiku.ai_model = "deepseek-chat".into();
        let json = serde_json::to_string(&cfg).unwrap();
        let back: AppConfig = serde_json::from_str(&json).unwrap();
        assert!(back.tiku.enabled);
        assert_eq!(back.tiku.providers, "TikuGo,AI");
        assert_eq!(back.tiku.ai_model, "deepseek-chat");
    }
}

#[cfg(test)]
mod migrate_tests {
    use super::*;

    /// v1.1.0"从没动过"的旧默认 → 升级为新零配置默认
    #[test]
    fn test_migrate_untouched_old_default() {
        let raw = r#"{"speed":0,"end_threshold":1.0,"limit_minutes":0,"minimize_to_tray":true,
            "tiku":{"enabled":false,"providers":"","submit":false,"cover_rate":0.9,"delay":1.0,
            "tokens":"","like_search":false,"like_vision":true,"like_model":"glm-4.5-air",
            "adapter_url":"","ai_endpoint":"","ai_key":"","ai_model":"","min_interval_seconds":3.0,
            "http_proxy":"","siliconflow_key":"","siliconflow_model":"deepseek-ai/DeepSeek-V3",
            "siliconflow_endpoint":"https://api.siliconflow.cn/v1/chat/completions",
            "go_authorization":"","go_min_interval":1.0,"true_list":"正确,对,√,是",
            "false_list":"错误,错,×,否,不对,不正确","redo_enabled":false,"max_retries":3}}"#;
        let cfg = AppConfig::load_with(raw);
        assert!(cfg.tiku.enabled, "未动过的旧默认应迁移为启用");
        assert_eq!(cfg.tiku.provider_list(), vec!["TikuGo".to_string()]);
        assert!(cfg.tiku.submit);
    }

    /// 用户明确关掉过（enabled=false 但 providers 有值）→ 保留，不越权开启
    #[test]
    fn test_migrate_respects_user_choice() {
        let raw = r#"{"speed":0,"end_threshold":1.0,"limit_minutes":0,"minimize_to_tray":true,
            "tiku":{"enabled":false,"providers":"TikuGo","submit":false,"cover_rate":0.9,
            "delay":1.0,"tokens":"","like_search":false,"like_vision":true,
            "like_model":"glm-4.5-air","adapter_url":"","ai_endpoint":"","ai_key":"",
            "ai_model":"","min_interval_seconds":3.0,"http_proxy":"","siliconflow_key":"",
            "siliconflow_model":"deepseek-ai/DeepSeek-V3",
            "siliconflow_endpoint":"https://api.siliconflow.cn/v1/chat/completions",
            "go_authorization":"","go_min_interval":1.0,"true_list":"正确,对,√,是",
            "false_list":"错误,错,×,否,不对,不正确","redo_enabled":false,"max_retries":3}}"#;
        let cfg = AppConfig::load_with(raw);
        assert!(!cfg.tiku.enabled, "用户明确关过 → 保持关闭");
        assert_eq!(cfg.tiku.provider_list(), vec!["TikuGo".to_string()]);
    }

    /// 用户配过 AI（endpoint 有值）→ 一律保留
    #[test]
    fn test_migrate_respects_configured_ai() {
        let raw = r#"{"speed":0,"end_threshold":1.0,"limit_minutes":0,"minimize_to_tray":true,
            "tiku":{"enabled":false,"providers":"AI","submit":false,"cover_rate":0.9,
            "delay":1.0,"tokens":"","like_search":false,"like_vision":true,
            "like_model":"glm-4.5-air","adapter_url":"","ai_endpoint":"https://api.deepseek.com/v1",
            "ai_key":"sk-x","ai_model":"deepseek-chat","min_interval_seconds":3.0,
            "http_proxy":"","siliconflow_key":"","siliconflow_model":"deepseek-ai/DeepSeek-V3",
            "siliconflow_endpoint":"https://api.siliconflow.cn/v1/chat/completions",
            "go_authorization":"","go_min_interval":1.0,"true_list":"正确,对,√,是",
            "false_list":"错误,错,×,否,不对,不正确","redo_enabled":false,"max_retries":3}}"#;
        let cfg = AppConfig::load_with(raw);
        assert!(!cfg.tiku.enabled);
        assert_eq!(cfg.tiku.ai_model, "deepseek-chat");
        assert_eq!(cfg.tiku.provider_list(), vec!["AI".to_string()]);
    }
}
