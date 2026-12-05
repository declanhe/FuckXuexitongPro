// 离线 UI 预览：用 mock 后端数据直接挂载 Home，方便检查视觉（不连学习通）
import { createApp } from "vue";
import "../../src/assets/tailwind.css";
import Home from "../../src/components/Home.vue";

createApp(Home).mount("#app");
