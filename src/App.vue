<script setup lang="ts">
import { onBeforeUnmount, onMounted, ref } from "vue";
import { api, onSessionExpired } from "./api";
import { t } from "./i18n";
import Login from "./components/Login.vue";
import Home from "./components/Home.vue";
import AppDialog from "./components/AppDialog.vue";
import { LoaderCircle } from "@lucide/vue";

const page = ref<"loading" | "login" | "home">("loading");
/** 登录页横幅：expired = 登录态已失效（服务器判定未登录） */
const loginNotice = ref<"" | "expired">("");

function enterHome() {
  loginNotice.value = "";
  page.value = "home";
}

function showExpiredLogin() {
  loginNotice.value = "expired";
  page.value = "login";
}

let unlistenExpired: (() => void) | null = null;

onMounted(async () => {
  // 恢复黑暗模式偏好
  if (localStorage.getItem("fxt-dark") === "1") {
    document.documentElement.classList.add("dark");
  }
  // 任何时刻后端确认登录失效（拉课程 / 刷课中途 401），都回登录页提示
  try {
    unlistenExpired = await onSessionExpired(showExpiredLogin);
  } catch {
    /* 事件注册失败不影响主流程 */
  }
  try {
    // 尝试用本地 cookies 恢复登录态（短时间免登录）
    const ok = await api.restoreLogin();
    if (ok) {
      page.value = "home";
      return;
    }
    const state = await api.getLoginState();
    if (state.logged_in) {
      page.value = "home";
      return;
    }
  } catch {
    /* ignore */
  }
  page.value = "login";
});

onBeforeUnmount(() => {
  unlistenExpired?.();
  unlistenExpired = null;
});

function onLogout() {
  loginNotice.value = "";
  page.value = "login";
}
</script>

<template>
  <Login v-if="page === 'login'" :notice="loginNotice" @done="enterHome" />
  <Home v-else-if="page === 'home'" @logout="onLogout" />
  <div
    v-else
    class="flex h-full flex-col items-center justify-center gap-3 bg-background text-muted-foreground"
  >
    <LoaderCircle class="size-5 animate-spin" />
    <span class="text-xs">{{ t("boot") }}</span>
  </div>
  <!-- 应用内弹窗（confirm/alert），全局唯一实例 -->
  <AppDialog />
</template>
