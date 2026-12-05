// 后端命令封装 —— 与 src-tauri/src/commands.rs 一一对应
import { invoke } from "@tauri-apps/api/core";
import { listen } from "@tauri-apps/api/event";

export interface TikuConfig {
  /** 是否启用自动答题（关闭时章节测验跳过） */
  enabled: boolean;
  /** provider 列表（逗号分隔，按顺序回退） */
  providers: string;
  /** false = 只保存不提交 */
  submit: boolean;
  /** 最低题库覆盖率（0~1） */
  cover_rate: number;
  /** 搜题间隔（秒） */
  delay: number;
  /** 言溪 / LIKE 知识库 token（逗号分隔） */
  tokens: string;
  like_search: boolean;
  like_vision: boolean;
  like_model: string;
  /** TikuAdapter 地址 */
  adapter_url: string;
  ai_endpoint: string;
  ai_key: string;
  ai_model: string;
  min_interval_seconds: number;
  http_proxy: string;
  siliconflow_key: string;
  siliconflow_model: string;
  siliconflow_endpoint: string;
  go_authorization: string;
  go_min_interval: number;
  true_list: string;
  false_list: string;
  /** 答错自动重做 */
  redo_enabled: boolean;
  max_retries: number;
}

export interface AppConfig {
  speed: number;
  end_threshold: number;
  limit_minutes: number;
  minimize_to_tray: boolean;
  tiku: TikuConfig;
}

export interface CourseItem {
  name: string;
  id: string;
}

export interface CourseEvent {
  kind: string;
  level?: string;
  msg?: string;
  /** 结构化事件代码（log/done 事件带），前端据此做多语言 */
  code?: string;
  /** 代码参数（通常是课程名） */
  arg?: string;
  name?: string;
  reason?: string;
  video_id?: string;
  played?: number;
  total?: number;
  paused?: boolean;
  quiz?: boolean;
  question?: string;
  /** work_result：题库命中数 / 是否提交 / 成绩 */
  found?: number;
  submitted?: boolean;
  score?: number | null;
}

export interface CourseEventPayload {
  courseId: string;
  courseName: string;
  event: CourseEvent;
}

export interface QueuedCourse {
  id: string;
  name: string;
}

export interface QueueState {
  current: QueuedCourse | null;
  pending: QueuedCourse[];
  paused: boolean;
  /** 一次性通知码（captcha_cleared），通常为 null */
  notice: string | null;
}

export const api = {
  getLoginState: () =>
    invoke<{ logged_in: boolean; uid: string | null }>("get_login_state"),
  loginWithPassword: (username: string, password: string) =>
    invoke<void>("login_with_password", { username, password }),
  qrLoginStart: () =>
    invoke<{ qrToken: string; img: string }>("qr_login_start"),
  qrLoginPoll: (qrToken: string) =>
    invoke<{ status: string; msg?: string }>("qr_login_poll", { qrToken }),
  logout: () => invoke<void>("logout"),
  restoreLogin: () => invoke<boolean>("restore_login"),
  openBrowserLogin: () => invoke<void>("open_browser_login"),
  getCourses: () => invoke<{ courses: CourseItem[] }>("get_courses"),
  startCourses: (courses: CourseItem[]) =>
    invoke<string[]>("start_courses", { courses }),
  stopCourse: (courseId: string) => invoke<boolean>("stop_course", { courseId }),
  stopAll: () => invoke<void>("stop_all_courses"),
  getRunning: () => invoke<string[]>("get_running"),
  getQueueState: () => invoke<QueueState>("get_queue_state"),
  setQueuePaused: (paused: boolean) =>
    invoke<void>("set_queue_paused", { paused }),
  clearQueue: () => invoke<void>("clear_queue"),
  getConfig: () => invoke<AppConfig>("get_config"),
  saveConfig: (config: AppConfig) => invoke<void>("save_config", { config }),
  testTiku: () =>
    invoke<{
      ok: boolean;
      providers: string[];
      provider?: string;
      answer?: string;
      /** 题库可用但示例题未收录 */
      note?: "no_answer";
      /** 失败原因：额度流控 / 不可达 */
      reason?: "throttled" | "unreachable";
      message?: string;
    }>("test_tiku"),
  getDataDir: () => invoke<string>("get_data_dir"),
  selfTest: () => invoke<boolean>("self_test"),
};

/** 监听刷课进度事件，返回取消监听函数。 */
export function onCourseEvent(
  handler: (payload: CourseEventPayload) => void
): Promise<() => void> {
  return listen<CourseEventPayload>("course-event", (e) => handler(e.payload));
}

/** 监听刷课队列状态（当前课程/排队/暂停），返回取消监听函数。 */
export function onQueueState(
  handler: (state: QueueState) => void
): Promise<() => void> {
  return listen<QueueState>("queue-state", (e) => handler(e.payload));
}

/** 把错误 JSON 字符串还原为对象。 */
export function parseErr(err: unknown): { kind?: string; message: string } {
  if (typeof err === "string") {
    try {
      return JSON.parse(err);
    } catch {
      return { message: err };
    }
  }
  return { message: String(err) };
}

/** 监听"登录已失效"事件（后端确认服务器会话失效时广播）。 */
export function onSessionExpired(handler: () => void): Promise<() => void> {
  return listen("session-expired", () => handler());
}
