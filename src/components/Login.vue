<template>
  <div class="flex h-full flex-col items-center justify-center gap-6 bg-background px-6">
    <div class="w-full max-w-[400px]">
      <!-- 品牌 -->
      <div class="mb-6 flex flex-col items-center gap-3 text-center">
        <div class="logo-mark">学</div>
        <div class="space-y-1">
          <h1 class="text-lg font-semibold tracking-tight">FXXT Pro</h1>
          <p class="text-xs text-muted-foreground">{{ t("login.slogan") }}</p>
        </div>
      </div>

      <Card>
        <CardContent class="pt-5">
          <!-- 登录态失效：回到登录页时说明原因 -->
          <Alert v-if="notice === 'expired'" variant="warning" class="mb-4">
            <TriangleExclamationPoint class="mt-0.5 size-4 shrink-0 text-warning" />
            <AlertDescription class="text-foreground">
              {{ t("login.sessionExpired") }}
            </AlertDescription>
          </Alert>

          <Tabs v-model="mode" class="gap-4">
            <TabsList class="w-full">
              <TabsTrigger value="qr" class="flex-1">
                <ScanLine />
                {{ t("login.tabQr") }}
              </TabsTrigger>
              <TabsTrigger value="pwd" class="flex-1">
                <KeyRound />
                {{ t("login.tabPwd") }}
              </TabsTrigger>
              <TabsTrigger v-if="!isMac" value="browser" class="flex-1">
                <PanelLeft />
                {{ t("login.tabBrowser") }}
              </TabsTrigger>
            </TabsList>

            <!-- 扫码登录 -->
            <div v-if="mode === 'qr'" class="flex flex-col items-center gap-4">
              <div
                class="relative flex size-[196px] items-center justify-center overflow-hidden rounded-lg border border-border bg-muted/30"
              >
                <img
                  v-if="qrImg"
                  :src="qrImg"
                  :alt="t('login.qrAlt')"
                  class="size-full object-contain transition-all"
                  :class="{ 'scale-95 opacity-40 blur-[2px]': qrScanned }"
                />
                <div
                  v-else
                  class="flex flex-col items-center gap-2 px-3 text-center text-xs text-muted-foreground"
                >
                  <LoaderCircle v-if="qrLoading" class="size-5 animate-spin" />
                  <span class="break-words leading-relaxed">{{
                    qrError || t("login.qrFetching")
                  }}</span>
                </div>
                <div
                  v-if="qrScanned"
                  class="absolute inset-0 flex flex-col items-center justify-center gap-2 bg-background/80 text-center"
                >
                  <CircleCheck class="size-7 text-primary" />
                  <span class="text-sm font-medium">{{ t("login.qrScannedText") }}</span>
                </div>
              </div>

              <p class="text-center text-xs leading-relaxed text-muted-foreground">
                {{ t("login.qrHintPlain") }}
              </p>

              <Alert v-if="qrError && qrImg" variant="warning" class="py-2">
                <AlertDescription class="text-foreground">{{ qrError }}</AlertDescription>
              </Alert>

              <Button
                variant="outline"
                size="sm"
                class="w-full"
                :disabled="!qrImg && qrLoading"
                @click="startQr"
              >
                <RefreshCw :class="{ 'animate-spin': qrLoading }" />
                {{ t("login.qrRefresh") }}
              </Button>
            </div>

            <!-- 账号密码登录：fanyalogin 加密协议 -->
            <div v-else-if="mode === 'pwd'" class="flex flex-col gap-3">
              <Input
                v-model="username"
                :placeholder="t('login.username')"
                autocomplete="username"
                @keyup.enter="submitPwd"
              />
              <Input
                v-model="password"
                type="password"
                :placeholder="t('login.password')"
                autocomplete="current-password"
                @keyup.enter="submitPwd"
              />
              <Button :disabled="pwdBusy" @click="submitPwd">
                <LoaderCircle v-if="pwdBusy" class="animate-spin" />
                {{ pwdBusy ? t("login.pwdBusy") : t("login.pwdSubmit") }}
              </Button>
              <Alert v-if="pwdError" variant="destructive" class="py-2">
                <AlertDescription class="text-foreground">{{ pwdError }}</AlertDescription>
              </Alert>
              <p class="text-center text-xs leading-relaxed text-muted-foreground">
                {{ t("login.pwdTip") }}
              </p>
            </div>

            <!-- 浏览器登录：主窗口切到学习通登录页，账密/滑块/短信都在网页里完成 -->
            <div v-else class="flex flex-col gap-4">
              <p class="text-xs leading-relaxed text-muted-foreground">
                {{ t("login.browserHintPlain") }}
              </p>
              <Button :disabled="browserOpening" @click="openBrowser">
                <LoaderCircle v-if="browserOpening" class="animate-spin" />
                <PanelLeft v-else />
                {{ browserOpening ? t("login.opening") : t("login.openBrowser") }}
              </Button>
              <Alert v-if="browserError" variant="destructive" class="py-2">
                <AlertDescription class="text-foreground">{{ browserError }}</AlertDescription>
              </Alert>
              <Separator />
              <p class="text-center text-xs text-muted-foreground">
                {{ t("login.browserTip") }}
              </p>
            </div>
          </Tabs>
        </CardContent>
      </Card>

      <p class="mt-5 text-center text-[11px] leading-relaxed text-muted-foreground">
        {{ t("login.footer") }}
      </p>
    </div>
  </div>
</template>

<script setup lang="ts">
import { onBeforeUnmount, onMounted, ref, watch } from "vue";
import { listen } from "@tauri-apps/api/event";
import {
  CircleCheck,
  KeyRound,
  LoaderCircle,
  PanelLeft,
  RefreshCw,
  ScanLine,
  TriangleExclamationPoint,
} from "@lucide/vue";
import { api, parseErr } from "../api";
import { t } from "../i18n";
import {
  Alert,
  AlertDescription,
  Button,
  Card,
  CardContent,
  Input,
  Separator,
  Tabs,
  TabsList,
  TabsTrigger,
} from "./ui";

const emit = defineEmits<{ done: [] }>();

// 父组件传入的提示（登录态失效时说明原因）
defineProps<{ notice?: "" | "expired" }>();

// 浏览器登录依赖 WebView2 CookieManager，仅 Windows 提供（macOS 有扫码 + 账密）
const isMac = /Macintosh|Mac OS X/i.test(navigator.userAgent);

const mode = ref<"qr" | "pwd" | "browser">("qr");
const qrImg = ref("");
const qrScanned = ref(false);
const qrError = ref("");
const qrLoading = ref(false);
const username = ref("");
const password = ref("");
const pwdBusy = ref(false);
const pwdError = ref("");
const browserOpening = ref(false);
const browserError = ref("");

let pollTimer: number | null = null;
let currentToken = "";
let polling = false;

async function startQr() {
  qrImg.value = "";
  qrScanned.value = false;
  qrError.value = "";
  qrLoading.value = true;
  try {
    const r = await api.qrLoginStart();
    currentToken = r.qrToken;
    // createqr 实际返回 PNG 字节（content-type 标成 jpeg），按魔数判 MIME
    const mime = r.img.startsWith("iVBORw") ? "image/png" : "image/jpeg";
    qrImg.value = `data:${mime};base64,${r.img}`;
    pollQr();
  } catch (e) {
    qrError.value = parseErr(e).message + t("login.retry");
  } finally {
    qrLoading.value = false;
  }
}

async function pollQr() {
  if (polling || !currentToken) return;
  polling = true;
  try {
    const r = await api.qrLoginPoll(currentToken);
    if (r.status === "scanned") {
      qrScanned.value = true;
    } else if (r.status === "success") {
      stopPoll();
      emit("done");
      return;
    }
    polling = false;
    pollTimer = window.setTimeout(pollQr, 800);
  } catch (e) {
    const err = parseErr(e);
    polling = false;
    if (err.kind === "qr_cancelled") {
      stopPoll();
      qrError.value = t("login.cancelled");
      return;
    }
    if (err.kind === "qr_expired") {
      // 过期自动刷新，并给出可见提示（避免看起来"没反应"）
      qrError.value = t("login.expired");
      await startQr();
      return;
    }
    // 网络/其他错误：提示原因，停留在当前页等待用户手动重试
    qrError.value = err.message + t("login.netRetry");
  }
}

function stopPoll() {
  if (pollTimer) {
    clearTimeout(pollTimer);
    pollTimer = null;
  }
  currentToken = "";
}

/** 账号密码登录（fanyalogin AES 协议） */
async function submitPwd() {
  if (!username.value.trim() || !password.value) return;
  pwdBusy.value = true;
  pwdError.value = "";
  try {
    await api.loginWithPassword(username.value.trim(), password.value);
    emit("done");
  } catch (e) {
    pwdError.value = parseErr(e).message;
  } finally {
    pwdBusy.value = false;
  }
}

/** 打开内嵌浏览器登录窗口；成功后后端会发 browser-login-success 事件 */
async function openBrowser() {
  browserOpening.value = true;
  browserError.value = "";
  try {
    await api.openBrowserLogin();
  } catch (e) {
    browserError.value = parseErr(e).message;
  } finally {
    browserOpening.value = false;
  }
}

// 【监听器泄漏修复】同步注册清理钩子（await 之后注册无效），
// 并用 unmounted 标志处理异步注册期间组件已卸载的竞态。
let unlistenBrowser: (() => void) | null = null;
let unmounted = false;

onMounted(async () => {
  const un = await listen("browser-login-success", () => {
    emit("done");
  });
  if (unmounted) {
    un();
  } else {
    unlistenBrowser = un;
  }
});

onBeforeUnmount(() => {
  unmounted = true;
  stopPoll();
  unlistenBrowser?.();
  unlistenBrowser = null;
});
// 切回扫码页时刷新二维码；离开扫码页停止轮询
watch(mode, (m) => {
  if (m === "qr") startQr();
  else stopPoll();
});
startQr();
</script>

<style scoped>
.logo-mark {
  position: relative;
  overflow: hidden;
  width: 48px;
  height: 48px;
  background: linear-gradient(135deg, var(--primary), #f97316);
  border-radius: 12px;
  color: #fff;
  font-size: 22px;
  font-weight: 700;
  display: flex;
  align-items: center;
  justify-content: center;
}

/* 与应用图标同款禁制斜杠 */
.logo-mark::after {
  content: "";
  position: absolute;
  left: -25%;
  top: 50%;
  width: 150%;
  height: 5px;
  border-radius: 3px;
  background: #e0483c;
  box-shadow: 0 0 0 1.5px #fff;
  transform: translateY(-50%) rotate(45deg);
  pointer-events: none;
}
</style>
