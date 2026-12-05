// UI 预览专用构建：root 指回项目根（Tailwind 才能扫到 src 里的类名），
// 并把 Home 的 "../api" 指向 mock，最后静态打一份 dist。
import { fileURLToPath, URL } from "node:url";
import { defineConfig } from "vite";
import vue from "@vitejs/plugin-vue";
import tailwindcss from "@tailwindcss/vite";

const here = fileURLToPath(new URL(".", import.meta.url));
const proj = fileURLToPath(new URL("../../", import.meta.url));

export default defineConfig({
  root: proj,
  plugins: [vue(), tailwindcss()],
  resolve: {
    alias: [{ find: "../api", replacement: `${here}/api-mock.ts` }],
  },
  build: {
    outDir: `${here}/dist`,
    emptyOutDir: true,
    rollupOptions: {
      input: `${here}/index.html`,
    },
  },
});
