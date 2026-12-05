//! 单课程刷课执行器 —— 对应 chaoxing `main.py::process_course/process_chapter/process_job`
//! 与 `api/base.py::study_video/study_document/study_read/study_work`。
//!
//! 流程：
//! 1. 章节树遍历（studentcourse），跳过已完成/未解锁章节
//! 2. 每个知识点拉任务卡片（knowledge/cards num=0..6，mArg）
//! 3. 分派：video/audio 模拟播放 + 心跳上报；document/read 单请求完成；
//!    workid（章节测验）自动答题（题库未启用时跳过）；live 跳过
//!
//! 暂停语义与 FZHS 引擎一致：暂停时视频循环冻结进度、不上报、不计时限。

use std::sync::Arc;

use rand::Rng;
use serde_json::Value;

use super::crypto;
use super::decode::{self, CxJob, JobInfo, JobType};
use super::error::{Result, CxError};
use super::events::{sleep_or_stop, CourseEvent, Emitter, PauseToken, StopToken};
use super::session::{now_ms, AUDIO_REFERER, CxSession, VIDEO_REFERER};
use super::tiku::Tiku;
use super::work::{self, WorkResult};

const STATUS_URL: &str = "https://mooc1.chaoxing.com/ananas/status";
const LOG_URL: &str = "https://mooc1.chaoxing.com/mooc-ans/multimedia/log/a";
const DOC_URL: &str = "https://mooc1.chaoxing.com/ananas/job/document";
const READ_URL: &str = "https://mooc1.chaoxing.com/ananas/job/readv2";
const CARDS_URL: &str = "https://mooc1.chaoxing.com/mooc-ans/knowledge/cards";
const POINT_URL: &str = "https://mooc2-ans.chaoxing.com/mooc2-ans/mycourse/studentcourse";
const EMPTY_PAGE_URL: &str = "https://mooc1.chaoxing.com/mooc-ans/mycourse/studentstudyAjax";

/// 课程引用（从复合 ID 解析）。
#[derive(Debug, Clone)]
pub struct CourseRef {
    pub course_id: String,
    pub clazz_id: String,
    pub cpi: String,
}

impl CourseRef {
    /// 复合 ID = "courseId|clazzId|cpi"（见 courses.rs）。
    pub fn parse(composite: &str) -> Result<Self> {
        let parts: Vec<&str> = composite.split('|').collect();
        if parts.len() != 3 {
            return Err(CxError::msg(format!("课程 ID 格式异常: {composite}")));
        }
        Ok(Self {
            course_id: parts[0].to_string(),
            clazz_id: parts[1].to_string(),
            cpi: parts[2].to_string(),
        })
    }
}

/// 学习通刷课执行器。
pub struct CxRunner {
    pub session: Arc<CxSession>,
    /// 播放倍速（<= 0 时取平台最高 2.0）
    speed: f64,
    /// 完成阈值（played/duration 达到即视为看完）
    end_thre: f64,
    /// 单课时限（秒，0 = 不限）
    limit_seconds: u64,
    stop: StopToken,
    pause: PauseToken,
    /// 本轮累计学习秒数（时限用）
    fucked_time: u64,
    /// 章节测验题库（未启用时为 None，测验任务跳过）
    tiku: Option<Tiku>,
    /// 章节测验已回滚次数（对应 Chaoxing.rollback_times：回滚后不再受覆盖率限制）
    rollback_times: u32,
}

impl CxRunner {
    #[allow(clippy::too_many_arguments)]
    pub fn new(
        session: Arc<CxSession>,
        speed: f64,
        end_thre: f64,
        limit_minutes: u64,
        stop: StopToken,
        pause: PauseToken,
        tiku: Option<Tiku>,
    ) -> Self {
        Self {
            session,
            speed: if speed > 0.0 { speed } else { 2.0 },
            end_thre,
            limit_seconds: limit_minutes * 60,
            stop,
            pause,
            fucked_time: 0,
            tiku,
            rollback_times: 0,
        }
    }

    fn check_limit(&self) -> Result<()> {
        if self.limit_seconds > 0 && self.fucked_time >= self.limit_seconds {
            return Err(CxError::TimeLimit);
        }
        Ok(())
    }

    /// 刷整门课程。
    pub async fn run_course(
        &mut self,
        composite_id: &str,
        name: &str,
        emit: &Emitter,
    ) -> Result<()> {
        let course = CourseRef::parse(composite_id)?;
        emit.emit(CourseEvent::logc(
            "loading_course",
            format!("正在加载课程 {name} …"),
            name,
        ));

        let html = self
            .session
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
            return Err(CxError::msg(
                "未读取到课程章节，可能登录已失效或课程不可访问",
            ));
        }

        emit.emit(CourseEvent::logc("start_course", format!("开始刷课：{name}"), name));

        // 待重试章节（对应 main.py JobProcessor 的重试队列：max_tries=5、retry_interval=1s）
        let mut retry_points: Vec<decode::CoursePoint> = Vec::new();

        for point in tree.points.clone() {
            self.pause.wait_resume().await;
            // 时限语义与视频循环一致：达限时以 LimitReached 收尾（不算错误）
            if let Err(CxError::TimeLimit) = self.check_limit() {
                emit.emit(CourseEvent::LimitReached);
                return Ok(());
            }

            emit.emit(CourseEvent::Chapter {
                name: point.title.clone(),
            });

            // 已完成章节无条件跳过（对应 process_chapter 的 has_finished 分支）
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
                // 未解锁章节进重试队列（前序章节任务完成/时间解锁后可过）
                retry_points.push(point.clone());
                continue;
            }

            // 章节间节奏（对应 main.py process_chapter 的 0.5s + 抖动限速）
            let chapter_gap = 0.5 + rand::rng().random_range(0.0..0.2);
            if sleep_or_stop(chapter_gap, &self.stop).await {
                return Err(CxError::Stopped);
            }

            let (jobs, info, not_open) = match self.get_job_list(&course, &point).await {
                Ok(v) => v,
                Err(flow) => match flow {
                    JobFlow::Stopped => return Err(CxError::Stopped),
                    JobFlow::Captcha => {
                        emit.emit(CourseEvent::CaptchaRequired);
                        return Err(CxError::Captcha);
                    }
                    JobFlow::NeedsBrowser => return Err(CxError::NeedsBrowser),
                    JobFlow::TimeLimit => {
                        emit.emit(CourseEvent::LimitReached);
                        return Ok(());
                    }
                    JobFlow::Failed(e) => {
                        emit.emit(CourseEvent::Failed { msg: e });
                        retry_points.push(point.clone());
                        continue;
                    }
                },
            };
            if not_open {
                emit.emit(CourseEvent::Skipped {
                    name: point.title.clone(),
                    reason: "locked".into(),
                });
                retry_points.push(point.clone());
                continue;
            }
            if jobs.is_empty() {
                // 无任务点：打卡一次（对应 study_emptypage），保持学习行为完整
                let _ = self.study_emptypage(&course, &point.id).await;
                emit.emit(CourseEvent::log("章节无任务点，已打卡"));
                continue;
            }

            emit.emit(CourseEvent::Lesson {
                name: point.title.clone(),
            });

            // 同一任务可能出现在多张卡片里（num=0..6），去重
            let mut seen = std::collections::HashSet::new();
            let mut chapter_failed = false;
            for job in jobs {
                let key = (job.job_type.clone(), job.jobid.clone());
                if !seen.insert(key) {
                    continue;
                }
                match self.process_job(&course, &job, &info, emit).await {
                    Ok(()) => {}
                    Err(JobFlow::Stopped) => return Err(CxError::Stopped),
                    Err(JobFlow::Captcha) => {
                        emit.emit(CourseEvent::CaptchaRequired);
                        return Err(CxError::Captcha);
                    }
                    Err(JobFlow::NeedsBrowser) => return Err(CxError::NeedsBrowser),
                    Err(JobFlow::TimeLimit) => {
                        emit.emit(CourseEvent::LimitReached);
                        return Ok(());
                    }
                    Err(JobFlow::Failed(e)) => {
                        emit.emit(CourseEvent::Failed {
                            msg: format!("{} 失败: {e}", job_display(&job)),
                        });
                        chapter_failed = true;
                    }
                }
            }
            // 章节内有任务失败（对应 ChapterResult.ERROR）→ 进重试队列
            if chapter_failed {
                retry_points.push(point.clone());
            }
        }

        // —— 重试轮次（对齐 JobProcessor：max_tries=5、retry_interval=1s）——
        // 每轮重新拉任务卡片：服务器已判过的任务点会被 isPassed 过滤掉，
        // 已完成视频只需一个 isdrag=4 探测包即可秒过，重试成本极低。
        let mut round = 0u32;
        while !retry_points.is_empty() && round < 5 {
            round += 1;
            emit.emit(CourseEvent::log(format!(
                "第 {round}/5 轮重试 {} 个未完成章节",
                retry_points.len()
            )));
            if sleep_or_stop(1.0, &self.stop).await {
                return Err(CxError::Stopped);
            }
            let mut still_pending = Vec::new();
            for point in retry_points.drain(..) {
                self.pause.wait_resume().await;
                if let Err(CxError::TimeLimit) = self.check_limit() {
                    emit.emit(CourseEvent::LimitReached);
                    return Ok(());
                }

                emit.emit(CourseEvent::Chapter {
                    name: point.title.clone(),
                });

                let (jobs, info, not_open) = match self.get_job_list(&course, &point).await {
                    Ok(v) => v,
                    Err(flow) => match flow {
                        JobFlow::Stopped => return Err(CxError::Stopped),
                        JobFlow::Captcha => {
                            emit.emit(CourseEvent::CaptchaRequired);
                            return Err(CxError::Captcha);
                        }
                        JobFlow::NeedsBrowser => return Err(CxError::NeedsBrowser),
                        JobFlow::TimeLimit => {
                            emit.emit(CourseEvent::LimitReached);
                            return Ok(());
                        }
                        JobFlow::Failed(e) => {
                            emit.emit(CourseEvent::Failed {
                                msg: format!("{} 重试拉取失败: {e}", point.title),
                            });
                            still_pending.push(point);
                            continue;
                        }
                    },
                };
                if not_open || jobs.is_empty() {
                    // 服务器已判过（isPassed 过滤后无任务）/ 已解锁为空：不再重试
                    continue;
                }

                emit.emit(CourseEvent::Lesson {
                    name: point.title.clone(),
                });

                let mut seen = std::collections::HashSet::new();
                let mut chapter_failed = false;
                for job in jobs {
                    let key = (job.job_type.clone(), job.jobid.clone());
                    if !seen.insert(key) {
                        continue;
                    }
                    match self.process_job(&course, &job, &info, emit).await {
                        Ok(()) => {}
                        Err(JobFlow::Stopped) => return Err(CxError::Stopped),
                        Err(JobFlow::Captcha) => {
                            emit.emit(CourseEvent::CaptchaRequired);
                            return Err(CxError::Captcha);
                        }
                        Err(JobFlow::NeedsBrowser) => return Err(CxError::NeedsBrowser),
                        Err(JobFlow::TimeLimit) => {
                            emit.emit(CourseEvent::LimitReached);
                            return Ok(());
                        }
                        Err(JobFlow::Failed(e)) => {
                            emit.emit(CourseEvent::Failed {
                                msg: format!("{} 失败: {e}", job_display(&job)),
                            });
                            chapter_failed = true;
                        }
                    }
                }
                if chapter_failed {
                    still_pending.push(point);
                }
            }
            retry_points = still_pending;
        }
        if !retry_points.is_empty() {
            let names: Vec<String> = retry_points
                .iter()
                .take(5)
                .map(|p| p.title.clone())
                .collect();
            emit.emit(CourseEvent::Failed {
                msg: format!(
                    "重试 5 轮后仍有 {} 个章节未完全完成（如：{}），下次运行会自动重刷这些任务点",
                    retry_points.len(),
                    names.join("、")
                ),
            });
            // 如实返回错误：课程不计入"已完成"（前端标"已出错"），
            // 下次运行未判过的任务点会自动重刷
            return Err(CxError::msg(format!(
                "{} 个章节未完全完成，详见上方日志",
                retry_points.len()
            )));
        }

        emit.emit(CourseEvent::done(
            "course_finished",
            format!("课程 {name} 已完成"),
        ));
        Ok(())
    }

    /// 只处理非视频任务（hybrid 浏览器模式补做文档/阅读/章节测验）。
    ///
    /// hybrid 模式只用真实播放器播视频，文档/阅读/测验这些纯接口任务
    /// 若不补做，会导致章节任务点不齐、后续章节解锁不了。
    pub async fn run_side_jobs(
        &mut self,
        course: &CourseRef,
        point: &decode::CoursePoint,
        emit: &Emitter,
    ) -> Result<()> {
        let (jobs, info, not_open) = match self.get_job_list(course, point).await {
            Ok(v) => v,
            Err(JobFlow::Stopped) => return Err(CxError::Stopped),
            Err(JobFlow::Captcha) => return Err(CxError::Captcha),
            Err(JobFlow::TimeLimit) => return Err(CxError::TimeLimit),
            Err(JobFlow::NeedsBrowser) | Err(JobFlow::Failed(_)) => return Ok(()),
        };
        if not_open || jobs.is_empty() {
            return Ok(());
        }
        let mut seen = std::collections::HashSet::new();
        for job in jobs {
            if matches!(job.job_type, JobType::Video | JobType::Live) {
                continue;
            }
            if !seen.insert((job.job_type.clone(), job.jobid.clone())) {
                continue;
            }
            match self.process_job(course, &job, &info, emit).await {
                Ok(()) => {}
                Err(JobFlow::Stopped) => return Err(CxError::Stopped),
                Err(JobFlow::Captcha) => return Err(CxError::Captcha),
                Err(JobFlow::TimeLimit) => return Err(CxError::TimeLimit),
                Err(JobFlow::NeedsBrowser) => {}
                Err(JobFlow::Failed(e)) => {
                    emit.emit(CourseEvent::Failed {
                        msg: format!("{} 失败: {e}", job_display(&job)),
                    });
                }
            }
        }
        Ok(())
    }

    /// 只读诊断：拉取某知识点前 N 张卡片（给"真站点自测"用，不产生任何写操作）。
    pub async fn preview_job_cards(
        session: &CxSession,
        course: &CourseRef,
        point: &decode::CoursePoint,
        max_num: u8,
    ) -> Result<(Vec<CxJob>, JobInfo, bool)> {
        let mut all_jobs: Vec<CxJob> = Vec::new();
        let mut info = JobInfo::default();
        for num in 0..=max_num {
            let query = vec![
                ("clazzid".to_string(), course.clazz_id.clone()),
                ("courseid".to_string(), course.course_id.clone()),
                ("knowledgeid".to_string(), point.id.clone()),
                ("ut".to_string(), "s".to_string()),
                ("cpi".to_string(), course.cpi.clone()),
                ("v".to_string(), "2025-0424-1038-3".to_string()),
                ("mooc2".to_string(), "1".to_string()),
                ("num".to_string(), num.to_string()),
            ];
            let html = session.get_html(CARDS_URL, &query, &[]).await?;
            let (jobs, card_info, not_open) = decode::decode_course_card(&html)?;
            if not_open {
                return Ok((Vec::new(), JobInfo::default(), true));
            }
            all_jobs.extend(jobs);
            if !card_info.knowledgeid.is_empty() {
                info = card_info;
            }
        }
        Ok((all_jobs, info, false))
    }

    /// 拉取一个知识点的任务卡片（对应 get_job_list：num 0..6 逐个请求）。
    async fn get_job_list(
        &self,
        course: &CourseRef,
        point: &decode::CoursePoint,
    ) -> std::result::Result<(Vec<CxJob>, JobInfo, bool), JobFlow> {
        let mut all_jobs: Vec<CxJob> = Vec::new();
        let mut info = JobInfo::default();
        for num in 0..=6u8 {
            let query = vec![
                ("clazzid".to_string(), course.clazz_id.clone()),
                ("courseid".to_string(), course.course_id.clone()),
                ("knowledgeid".to_string(), point.id.clone()),
                ("ut".to_string(), "s".to_string()),
                ("cpi".to_string(), course.cpi.clone()),
                ("v".to_string(), "2025-0424-1038-3".to_string()),
                ("mooc2".to_string(), "1".to_string()),
                ("num".to_string(), num.to_string()),
            ];
            let html = self
                .session
                .get_html(CARDS_URL, &query, &[])
                .await
                .map_err(JobFlow::from_err)?;
            let (jobs, card_info, not_open) =
                decode::decode_course_card(&html).map_err(JobFlow::from_err)?;
            if not_open {
                return Ok((Vec::new(), JobInfo::default(), true));
            }
            all_jobs.extend(jobs);
            if !card_info.knowledgeid.is_empty() {
                info = card_info;
            }
        }
        Ok((all_jobs, info, false))
    }

    /// 分派单个任务点。
    async fn process_job(
        &mut self,
        course: &CourseRef,
        job: &CxJob,
        info: &JobInfo,
        emit: &Emitter,
    ) -> std::result::Result<(), JobFlow> {
        self.pause.wait_resume().await;
        self.check_limit().map_err(|_| JobFlow::TimeLimit)?;

        match job.job_type {
            JobType::Video => {
                // 先试视频轨，失败回退音频轨（对应 main.py 的 Video -> Audio fallback）；
                // NeedsBrowser（需浏览器真实播放）直接上抛，不浪费一次音频轨尝试
                match self.run_video(course, job, info, "Video", emit).await {
                    Ok(()) => Ok(()),
                    Err(JobFlow::NeedsBrowser) => Err(JobFlow::NeedsBrowser),
                    Err(e) => {
                        emit.emit(CourseEvent::log(format!(
                            "视频轨失败（{}），尝试音频轨…",
                            flow_msg(&e)
                        )));
                        self.run_video(course, job, info, "Audio", emit).await
                    }
                }
            }
            JobType::Document => match self.study_document(course, job, info).await {
                Ok(()) => {
                    let name = job_display(job);
                    emit.emit(CourseEvent::logc(
                        "doc_done",
                        format!("文档已阅：{name}"),
                        name,
                    ));
                    Ok(())
                }
                Err(e) => Err(JobFlow::from_err(e)),
            },
            JobType::Read => match self.study_read(course, job, info).await {
                Ok(()) => {
                    let name = job_display(job);
                    emit.emit(CourseEvent::logc(
                        "read_done",
                        format!("阅读任务完成：{name}"),
                        name,
                    ));
                    Ok(())
                }
                Err(e) => Err(JobFlow::from_err(e)),
            },
            // 章节测验：题库启用时自动答题，否则跳过（与原项目"未配置题库即跳过"一致）
            JobType::WorkId => {
                let tiku = self.tiku.take();
                let result = match tiku.as_ref() {
                    None => {
                        emit.emit(CourseEvent::Skipped {
                            name: "章节测验".into(),
                            reason: "quiz".into(),
                        });
                        Ok(())
                    }
                    Some(t) => {
                        let r = work::study_work(
                            &self.session,
                            t,
                            t.config(),
                            &course.course_id,
                            &course.clazz_id,
                            &course.cpi,
                            job,
                            info,
                            &mut self.rollback_times,
                            &self.stop,
                            &self.pause,
                            emit,
                        )
                        .await;
                        match r {
                            Ok(WorkResult::Done {
                                total,
                                found,
                                submitted,
                                score,
                            }) => {
                                emit.emit(CourseEvent::WorkResult {
                                    total,
                                    found,
                                    submitted,
                                    score,
                                });
                                Ok(())
                            }
                            Ok(WorkResult::Skipped(reason)) => {
                                emit.emit(CourseEvent::Skipped {
                                    name: "章节测验".into(),
                                    reason: reason.clone(),
                                });
                                Ok(())
                            }
                            Err(e) => Err(JobFlow::from_err(e)),
                        }
                    }
                };
                self.tiku = tiku;
                result
            }
            JobType::Live => {
                emit.emit(CourseEvent::Skipped {
                    name: if job.name.is_empty() {
                        "直播".into()
                    } else {
                        job.name.clone()
                    },
                    reason: "live".into(),
                });
                Ok(())
            }
        }
    }

    /// 模拟播放一个视频/音频并上报心跳。
    ///
    /// 节奏对齐实测可用的挂机脚本（关键差异，缺一不可）：
    /// 1. 开局立即上报一次（playingTime=续播位置），注册播放会话
    /// 2. 之后按服务器 mArg.defaults.reportTimeInterval（默认 60s）的节奏上报
    /// 3. 心跳形状 = Python 原版：otherInfo 截断首段 + att 三件套 + _t
    ///    （真实播放器的全量形状经 reqwest 发会被 WAF 403）
    /// 4. 不发 isdrag=4 的"谎报到片尾"探测包（会让服务器把任务标记为异常拖拽，
    ///    导致后续正常上报全部不记账 → 永远 isPassed=false）
    /// 5. 学校禁倍速课程（模拟心跳不记账）直接 NeedsBrowser 切浏览器；
    ///    心跳被连续拦截也切浏览器（上限 15 次，防无限静默循环）
    async fn run_video(
        &mut self,
        course: &CourseRef,
        job: &CxJob,
        info: &JobInfo,
        dtype: &str,
        emit: &Emitter,
    ) -> std::result::Result<(), JobFlow> {
        let referer = if dtype == "Video" {
            VIDEO_REFERER
        } else {
            AUDIO_REFERER
        };
        let headers = [("Referer", referer)];

        // 视频元数据（dtoken/duration），对应 ananas/status
        let status = self
            .video_status(job.objectid.as_str(), &headers)
            .await
            .map_err(JobFlow::from_err)?;
        let mut dtoken = status.dtoken;
        let mut duration = status.duration;
        let mut play_time = if job.play_time_ms > 0 {
            (job.play_time_ms / 1000) as f64
        } else {
            status.play_time as f64
        };
        // 时长异常守卫（时长为 0 时会因 play_time == duration 每秒重发而死循环）
        if duration <= 0 {
            return Err(JobFlow::Failed("视频时长异常（0），已跳过该任务点".to_string()));
        }
        let mut duration_f = duration as f64;
        if play_time > duration_f {
            play_time = duration_f;
        }

        // rt 决策（对应 video_progress_log）：job 自带 -> otherinfo 推断；
        // 都没有时先发 0.9，被 403 拦截后换 1（对应 Python 的 [0.9, 1] 试探顺序）
        let rt_known = infer_rt(job);
        let mut rt_alt = false;

        // 学校禁倍速的特殊课程（defaults.schooldoublespeed=0）：服务器对模拟心跳
        // "接受但不记账"（2026-11-21/22 实测），模拟整段也是白烧，
        // 直接改用浏览器真实播放，不浪费整段模拟时间
        if !info.school_double_speed {
            emit.emit(CourseEvent::log(format!(
                "本课程为学校特殊课程（禁倍速、模拟播放不记账），直接改用浏览器真实播放：{}",
                job.name
            )));
            return Err(JobFlow::NeedsBrowser);
        }

        // —— 倍速收敛（关键修复）——
        // 学校/视频禁用倍速（schooldoublespeed=0 / property.doublespeed=0）时，
        // 服务器按墙钟 1:1 记账观看时长：2x 模拟结束时账面只有一半，
        // 片尾判定永远不过（这正是"显示刷完但实际没刷上"的根因）。
        // 禁倍速的课程强制 1.0x 模拟，让墙钟在片尾恰好攒满。
        let effective_speed = if job.video_double_speed && info.school_double_speed {
            self.speed
        } else {
            1.0
        };
        if (effective_speed - self.speed).abs() > f64::EPSILON {
            emit.emit(CourseEvent::log(format!(
                "本课程未开放倍速，按 1.0x 模拟（耗时较长属正常）：{}",
                job.name
            )));
        }

        // 完成阈值：模拟播放到 duration×阈值 即收尾（默认 1.0 = 刷满）
        let mut end_target = (duration_f * self.end_thre).max(1.0).min(duration_f);
        let mut passed = false;

        loop {
            emit.emit(CourseEvent::VideoStart {
                video_id: job.jobid.clone(),
                name: job.name.clone(),
                played: play_time,
                total: duration_f,
            });
            // last_log 置为负：保证开局（now==0 / 续播位置）立即上报一次
            let mut last_log = -(report_interval_of(info) + 1.0);
            // 心跳 isdrag：本段模拟的首次上报为 3（对齐真实播放器开局包），后续为 0
            let mut first_report = true;
            // 连续被拦截次数（403 上限防无限静默循环）
            let mut blocked = 0u32;

            while !passed && play_time < end_target {
                if sleep_or_stop(1.0, &self.stop).await {
                    return Err(JobFlow::Stopped);
                }
                // 全局暂停（用户操作）：冻结进度，不上报、不计入时限
                if self.pause.is_paused() {
                    emit.emit(CourseEvent::VideoProgress {
                        video_id: job.jobid.clone(),
                        played: play_time,
                        total: duration_f,
                        paused: true,
                        quiz: false,
                    });
                    continue;
                }
                self.fucked_time += 1;
                self.check_limit().map_err(|_| JobFlow::TimeLimit)?;

                // 开局上报 + 到达服务器指定间隔（默认 60 视频秒）+ 播放完毕
                if play_time - last_log >= report_interval_of(info) || play_time >= end_target {
                    let isdrag = if first_report { "3" } else { "0" };
                    let (st, passed_now) = self
                        .heartbeat(
                            course,
                            job,
                            &dtoken,
                            play_time as i64,
                            duration,
                            dtype,
                            isdrag,
                            &rt_value(&rt_known, rt_alt),
                            &headers,
                        )
                        .await
                        .map_err(JobFlow::from_err)?;
                    first_report = false;
                    if passed_now {
                        passed = true;
                    } else if st == 403 {
                        blocked += 1;
                        if blocked == 1 || blocked % 5 == 0 {
                            emit.emit(CourseEvent::log(format!(
                                "心跳被服务器拦截（403），正在重试（{blocked}）…"
                            )));
                        }
                        if blocked >= 15 {
                            // 持续被拦（WAF/风控）：模拟通道走不通，
                            // 交给浏览器真实播放（页面环境发的心跳不被拦）
                            emit.emit(CourseEvent::log(
                                "心跳持续被拦截，自动改用浏览器真实播放…",
                            ));
                            return Err(JobFlow::NeedsBrowser);
                        }
                        // rt 未知时换备用值再试（对应 Python 的 [0.9, 1] 试探）
                        if rt_known.is_none() {
                            rt_alt = !rt_alt;
                        }
                        // 刷新会话状态后重试（对应 _recover_after_forbidden）
                        let backoff = rand::rng().random_range(2.0..4.0);
                        if sleep_or_stop(backoff, &self.stop).await {
                            return Err(JobFlow::Stopped);
                        }
                        if let Ok(refreshed) =
                            self.video_status(job.objectid.as_str(), &headers).await
                        {
                            dtoken = refreshed.dtoken;
                            if refreshed.duration > 0 {
                                duration = refreshed.duration;
                                duration_f = duration as f64;
                                end_target =
                                    (duration_f * self.end_thre).max(1.0).min(duration_f);
                                if refreshed.play_time > 0 {
                                    play_time = refreshed.play_time as f64;
                                }
                            }
                        }
                        continue;
                    } else if st != 200 {
                        return Err(JobFlow::Failed(format!("心跳上报返回 {st}")));
                    }
                    blocked = 0;
                    last_log = play_time;
                }

                // 每秒推进 effective_speed 秒（1 秒 tick 与 UI 进度条节奏一致）
                play_time = (play_time + effective_speed).min(end_target);
                emit.emit(CourseEvent::VideoProgress {
                    video_id: job.jobid.clone(),
                    played: play_time,
                    total: duration_f,
                    paused: false,
                    quiz: false,
                });
            }

            if passed {
                break;
            }

            // —— 片尾判定缓冲 ——
            // 1x 模拟结束时墙钟恰好 ≈ 视频时长，服务器的记账存在边界延迟，
            // 参考可用实现的"最后一次请求可能要发多次"，以 5 秒间隔补报最多 6 次
            let mut hold = 0u32;
            while hold < 6 {
                if sleep_or_stop(5.0, &self.stop).await {
                    return Err(JobFlow::Stopped);
                }
                hold += 1;
                let (st, p) = self
                    .heartbeat(
                        course,
                        job,
                        &dtoken,
                        duration,
                        duration,
                        dtype,
                        "0",
                        &rt_value(&rt_known, rt_alt),
                        &headers,
                    )
                    .await
                    .map_err(JobFlow::from_err)?;
                if p {
                    passed = true;
                    break;
                }
                if st == 403 && rt_known.is_none() {
                    rt_alt = !rt_alt;
                }
                emit.emit(CourseEvent::log(format!(
                    "片尾判定未通过，正在补报（{hold}/6）：{}",
                    job.name
                )));
            }
            if passed {
                break;
            }

            // —— 服务器不记账 → 自动切换浏览器真实播放 ——
            // 正常课程走到这里服务器早已判过；仍判不过 = 该课程对模拟心跳
            // "接受但不记账"（多为学校禁倍速的特殊课程）。重放只是浪费时间
            // （重放烧掉整段视频时长也不会过），立即交给引擎切换真实播放器。
            emit.emit(CourseEvent::log(format!(
                "服务器未记录「{}」的观看进度，自动改用浏览器真实播放…",
                job.name
            )));
            return Err(JobFlow::NeedsBrowser);
        }

        self.finish_video(job, emit).await
    }

    /// 收尾：随机延时（模拟人类行为）后发 VideoDone。
    async fn finish_video(&self, job: &CxJob, emit: &Emitter) -> std::result::Result<(), JobFlow> {
        let tail = rand::rng().random_range(1.0..2.0);
        if sleep_or_stop(tail, &self.stop).await {
            return Err(JobFlow::Stopped);
        }
        emit.emit(CourseEvent::VideoDone {
            video_id: job.jobid.clone(),
            name: job.name.clone(),
        });
        Ok(())
    }

    /// 拉取视频元数据（对应 ananas/status/{objectid}）。
    async fn video_status(
        &self,
        objectid: &str,
        headers: &[(&str, &str)],
    ) -> Result<VideoMeta> {
        let fid = self.session.fid();
        let query = vec![
            ("k".to_string(), fid),
            ("flag".to_string(), "normal".to_string()),
        ];
        let url = format!("{STATUS_URL}/{objectid}");
        let v = self.session.get_json(&url, &query, headers).await?;
        if v.get("status").and_then(|s| s.as_str()) != Some("success") {
            return Err(CxError::msg(format!(
                "视频状态异常：{}",
                v.get("status")
                    .map(jstr_value)
                    .unwrap_or_else(|| "未知".into())
            )));
        }
        Ok(VideoMeta {
            dtoken: v.get("dtoken").map(jstr_value).unwrap_or_default(),
            duration: v.get("duration").and_then(|d| d.as_i64()).unwrap_or(0),
            play_time: v.get("playTime").and_then(|p| p.as_i64()).unwrap_or(0) / 1000,
        })
    }

    /// 心跳上报（参数形状 = Python 原版，HTTP 通道实测唯一不被 WAF 拦的形状）：
    /// otherInfo 截断到首个 & + att 三件套（有值才带）+ _t；首个心跳 isdrag=3、
    /// 后续 isdrag=0。真实播放器的"全量 otherInfo 无 att"形状只在 WebView2
    /// 内有效，reqwest 发会被 WAF 直接 403（2026-11-22 实测）。
    /// 返回 (HTTP 状态码, isPassed)。rt 由调用方决定。
    async fn heartbeat(
        &self,
        course: &CourseRef,
        job: &CxJob,
        dtoken: &str,
        playing_time: i64,
        duration: i64,
        dtype: &str,
        isdrag: &str,
        rt: &str,
        headers: &[(&str, &str)],
    ) -> Result<(u16, bool)> {
        let uid = self.session.uid().unwrap_or_default();
        let enc = crypto::video_enc(
            &course.clazz_id,
            &uid,
            &job.jobid,
            &job.objectid,
            playing_time,
            duration,
        );

        let mut query = vec![
            ("clazzId".to_string(), course.clazz_id.clone()),
            ("playingTime".to_string(), playing_time.to_string()),
            ("duration".to_string(), duration.to_string()),
            ("clipTime".to_string(), format!("0_{duration}")),
            ("objectId".to_string(), job.objectid.clone()),
            // otherInfo 截断到首个 &（全量会被 WAF 403，Python 形状实测 200）
            (
                "otherInfo".to_string(),
                job.otherinfo.split('&').next().unwrap_or_default().to_string(),
            ),
            ("courseId".to_string(), course.course_id.clone()),
            ("jobid".to_string(), job.jobid.clone()),
            ("userid".to_string(), uid),
            ("isdrag".to_string(), isdrag.to_string()),
            ("view".to_string(), "pc".to_string()),
            ("enc".to_string(), enc),
            ("dtype".to_string(), dtype.to_string()),
            ("rt".to_string(), rt.to_string()),
            ("_t".to_string(), now_ms().to_string()),
        ];
        // att 三件套：空值与 "0" 视为未提供（Python `if value:` 语义）
        push_optional(&mut query, "attDuration", &job.att_duration);
        push_optional(&mut query, "attDurationEnc", &job.att_duration_enc);
        push_optional(&mut query, "videoFaceCaptureEnc", &job.face_capture_enc);

        let url = format!("{LOG_URL}/{}/{dtoken}", course.cpi);
        let (status, text) = self.session.get_raw(&url, &query, headers).await?;
        // 服务器用 HTML/验证码页拦截（对应 Python 的 验证码/validate 检查）
        if text.contains("验证码") || text.contains("validate") {
            return Ok((403, false));
        }
        if status == 200 {
            let passed = serde_json::from_str::<Value>(&text)
                .ok()
                .and_then(|v| v.get("isPassed").map(parse_is_passed))
                .unwrap_or(false);
            return Ok((200, passed));
        }
        Ok((status, false))
    }

    /// 文档任务（对应 study_document）：nodeId 从 otherinfo 提取，HTTP 200 即完成。
    async fn study_document(&self, course: &CourseRef, job: &CxJob, info: &JobInfo) -> Result<()> {
        // knowledgeid 优先从 otherinfo 的 nodeId_ 提取（Python 用正则取），
        // 缺失时回退到任务卡片 defaults 里的 knowledgeid，避免空参数请求
        let knowledgeid = regex_first(&job.otherinfo, r"nodeId_(\d+)-")
            .filter(|s| !s.is_empty())
            .unwrap_or_else(|| info.knowledgeid.clone());
        let query = vec![
            ("jobid".to_string(), job.jobid.clone()),
            ("knowledgeid".to_string(), knowledgeid),
            ("courseid".to_string(), course.course_id.clone()),
            ("clazzid".to_string(), course.clazz_id.clone()),
            ("jtoken".to_string(), job.jtoken.clone()),
            ("_dc".to_string(), now_ms().to_string()),
        ];
        let (status, _) = self.session.get_raw(DOC_URL, &query, &[]).await?;
        if status != 200 {
            return Err(CxError::msg(format!("文档任务返回 {status}")));
        }
        Ok(())
    }

    /// 阅读任务（对应 study_read）。
    async fn study_read(&self, course: &CourseRef, job: &CxJob, info: &JobInfo) -> Result<()> {
        let query = vec![
            ("jobid".to_string(), job.jobid.clone()),
            ("knowledgeid".to_string(), info.knowledgeid.clone()),
            ("jtoken".to_string(), job.jtoken.clone()),
            ("courseid".to_string(), course.course_id.clone()),
            ("clazzid".to_string(), course.clazz_id.clone()),
        ];
        let (status, text) = self.session.get_raw(READ_URL, &query, &[]).await?;
        if status != 200 {
            return Err(CxError::msg(format!("阅读任务返回 {status}: {text}")));
        }
        Ok(())
    }

    /// 无任务点章节打卡（对应 study_emptypage）。
    async fn study_emptypage(&self, course: &CourseRef, knowledge_id: &str) -> Result<()> {
        let query = vec![
            ("courseId".to_string(), course.course_id.clone()),
            ("clazzid".to_string(), course.clazz_id.clone()),
            ("chapterId".to_string(), knowledge_id.to_string()),
            ("cpi".to_string(), course.cpi.clone()),
            ("verificationcode".to_string(), String::new()),
            ("mooc2".to_string(), "1".to_string()),
            ("microTopicId".to_string(), "0".to_string()),
            ("editorPreview".to_string(), "0".to_string()),
        ];
        let _ = self.session.get_raw(EMPTY_PAGE_URL, &query, &[]).await?;
        Ok(())
    }
}

/// ananas/status 响应中的关键字段。
struct VideoMeta {
    dtoken: String,
    duration: i64,
    /// 服务器记录的已播位置（秒）
    play_time: i64,
}

/// 任务点流程的内部控制信号（对应 runner 的错误映射）。
enum JobFlow {
    Stopped,
    Captcha,
    TimeLimit,
    /// 服务器不记录模拟播放进度：交给引擎切换浏览器真实播放
    NeedsBrowser,
    Failed(String),
}

impl JobFlow {
    fn from_err(e: CxError) -> Self {
        match e {
            CxError::Stopped => Self::Stopped,
            CxError::Captcha => Self::Captcha,
            CxError::TimeLimit => Self::TimeLimit,
            other => Self::Failed(other.to_string()),
        }
    }
}

fn flow_msg(f: &JobFlow) -> String {
    match f {
        JobFlow::Stopped => "已停止".into(),
        JobFlow::Captcha => "账号受限".into(),
        JobFlow::TimeLimit => "达到时限".into(),
        JobFlow::NeedsBrowser => "需浏览器真实播放".into(),
        JobFlow::Failed(e) => e.clone(),
    }
}

/// rt 推断（对应 video_progress_log 的 rt 逻辑）：job 自带 -> otherinfo 正则。
/// 都没有时返回 None（运行期按 Python 的 [0.9, 1] 顺序试探，见 [`rt_value`]）。
fn infer_rt(job: &CxJob) -> Option<String> {
    if !job.rt.is_empty() {
        return Some(job.rt.clone());
    }
    if let Some(c) = regex_first(&job.otherinfo, r"-rt_([1d])") {
        return Some(if c == "d" { "0.9".into() } else { "1".into() });
    }
    None
}

/// 未知 rt 时的取值：默认 0.9，被 403 拦截后切换 1（对应 Python 的 [0.9, 1]）。
fn rt_value(known: &Option<String>, alt: bool) -> String {
    match known {
        Some(r) => r.clone(),
        None => {
            if alt {
                "1".to_string()
            } else {
                "0.9".to_string()
            }
        }
    }
}

/// isPassed 解析容错：服务器可能返回 bool、0/1 数字或 "true"/"1" 字符串。
/// （Python 的 `if resp.json()["isPassed"]` 对这几种都判真，这里必须对齐。）
fn parse_is_passed(v: &Value) -> bool {
    match v {
        Value::Bool(b) => *b,
        Value::Number(n) => n.as_f64().unwrap_or(0.0) != 0.0,
        Value::String(s) => matches!(s.as_str(), "true" | "True" | "1"),
        _ => false,
    }
}

fn job_display(job: &CxJob) -> String {
    if job.name.is_empty() {
        format!(
            "任务点 {}",
            if job.jobid.is_empty() { &job.mid } else { &job.jobid }
        )
    } else {
        job.name.clone()
    }
}

fn jstr_value(v: &Value) -> String {
    match v {
        Value::String(s) => s.clone(),
        Value::Number(n) => n.to_string(),
        _ => String::new(),
    }
}

fn regex_first(text: &str, pattern: &str) -> Option<String> {
    regex::Regex::new(pattern)
        .ok()?
        .captures(text)
        .and_then(|c| c.get(1))
        .map(|m| m.as_str().to_string())
}

/// 心跳可选参数：空串与 "0" 视为未提供（Python `if value:` 的 truthy 语义）。
fn push_optional(query: &mut Vec<(String, String)>, key: &str, value: &str) {
    if !value.is_empty() && value != "0" {
        query.push((key.to_string(), value.to_string()));
    }
}

/// 心跳上报间隔（视频秒）：服务器 mArg.defaults.reportTimeInterval，缺省 60。
fn report_interval_of(info: &JobInfo) -> f64 {
    if info.report_time_interval > 0 {
        info.report_time_interval as f64
    } else {
        60.0
    }
}
