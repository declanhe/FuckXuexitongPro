//! 课程列表 —— 对应 chaoxing `api/base.py::get_course_list`。
//!
//! 主列表 POST courselistdata → GET interaction 解析文件夹 → 逐文件夹再查一遍。

use serde_json::json;

use super::decode::{self, CourseMeta};
use super::error::Result;
use super::session::{value_to_pairs, CxSession};

const COURSE_LIST_URL: &str = "https://mooc2-ans.chaoxing.com/mooc2-ans/visit/courselistdata";
const INTERACTION_URL: &str = "https://mooc2-ans.chaoxing.com/mooc2-ans/visit/interaction";

/// 课程列表接口需要的 Referer（脚本注释：不带会被"接口抽风"）
const INTERACTION_HEADERS: &[(&str, &str)] = &[(
    "Referer",
    "https://mooc2-ans.chaoxing.com/mooc2-ans/visit/interaction?moocDomain=https://mooc1-1.chaoxing.com/mooc-ans",
)];

/// 获取全部课程，返回 (课程名, 复合ID)。复合 ID = "courseId|clazzId|cpi"。
pub async fn get_course_list(session: &CxSession) -> Result<Vec<(String, String)>> {
    let mut all = Vec::new();
    let mut seen = std::collections::HashSet::new();

    // 主列表（无文件夹）
    let main = query_course_list(session, "0").await?;
    for c in main {
        push_unique(&mut all, &mut seen, c);
    }

    // 文件夹里的课程
    let html = session.get_html(INTERACTION_URL, &[], &[]).await?;
    for folder in decode::decode_course_folder(&html) {
        let list = query_course_list(session, &folder.id).await?;
        for c in list {
            push_unique(&mut all, &mut seen, c);
        }
    }
    Ok(all)
}

async fn query_course_list(session: &CxSession, folder_id: &str) -> Result<Vec<CourseMeta>> {
    let form = value_to_pairs(&json!({
        "courseType": 1,
        "courseFolderId": folder_id,
        "query": "",
        "superstarClass": 0,
    }));
    let html = session
        .post_form_html(COURSE_LIST_URL, &form, INTERACTION_HEADERS)
        .await?;
    Ok(decode::decode_course_list(&html))
}

fn push_unique(all: &mut Vec<(String, String)>, seen: &mut std::collections::HashSet<String>, c: CourseMeta) {
    let id = format!("{}|{}|{}", c.course_id, c.clazz_id, c.cpi);
    if seen.insert(id.clone()) {
        all.push((c.name, id));
    }
}
