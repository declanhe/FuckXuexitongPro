// mock 后端：只覆盖 Home 用到的命令，其余类型从真实 api 复用
export type {
  AppConfig,
  CourseItem,
  CourseEvent,
  CourseEventPayload,
  QueuedCourse,
  QueueState,
  TikuConfig,
} from "../../src/api";

const tiku = {
  enabled: false,
  providers: "AI",
  submit: false,
  cover_rate: 0.9,
  delay: 1,
  tokens: "",
  like_search: false,
  like_vision: true,
  like_model: "glm-4.5-air",
  adapter_url: "",
  ai_endpoint: "",
  ai_key: "",
  ai_model: "",
  min_interval_seconds: 3,
  http_proxy: "",
  siliconflow_key: "",
  siliconflow_model: "deepseek-ai/DeepSeek-V3",
  siliconflow_endpoint: "https://api.siliconflow.cn/v1/chat/completions",
  go_authorization: "",
  go_min_interval: 1,
  true_list: "正确,对,√,是",
  false_list: "错误,错,×,否,不对,不正确",
  redo_enabled: false,
  max_retries: 3,
};

export const api = {
  getLoginState: async () => ({ logged_in: true, uid: "1000000" }),
  loginWithPassword: async () => {},
  qrLoginStart: async () => ({ qrToken: "x", img: "" }),
  qrLoginPoll: async () => ({ status: "waiting" }),
  logout: async () => {},
  restoreLogin: async () => true,
  openBrowserLogin: async () => {},
  getCourses: async () => ({
    courses: [
      { id: "c1|1|1", name: "土木工程的过去、现在和未来" },
      { id: "c2|2|2", name: "大学英语（二）" },
      { id: "c3|3|3", name: "高等数学 A" },
      { id: "c4|4|4", name: "毛泽东思想和中国特色社会主义理论体系概论" },
    ],
  }),
  startCourses: async () => [],
  stopCourse: async () => true,
  stopAll: async () => {},
  getRunning: async () => [],
  getQueueState: async () => ({
    current: null,
    pending: [],
    paused: false,
    notice: null,
  }),
  setQueuePaused: async () => {},
  clearQueue: async () => {},
  getConfig: async () => ({
    speed: 0,
    end_threshold: 1,
    limit_minutes: 0,
    minimize_to_tray: true,
    tiku,
  }),
  saveConfig: async () => {},
  testTiku: async () => ({
    ok: true,
    providers: ["AI 大模型"],
    provider: "AI 大模型",
    answer: "B",
  }),
  getDataDir: async () => "D:/demo/FuckXuexitongPro-Data",
  selfTest: async () => true,
};

export const onCourseEvent = async () => () => {};
export const onQueueState = async () => () => {};
export const onSessionExpired = async () => () => {};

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
