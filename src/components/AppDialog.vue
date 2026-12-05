<template>
  <AlertDialogRoot :open="dialogState.open" @update:open="onOpenChange">
    <AlertDialogPortal>
      <AlertDialogOverlay class="fixed inset-0 z-50 bg-black/45" />
      <AlertDialogContent
        class="fixed top-1/2 left-1/2 z-50 w-[calc(100%-3rem)] max-w-[400px] -translate-x-1/2 -translate-y-1/2 rounded-xl border border-border bg-popover p-5 text-popover-foreground shadow-lg outline-none"
      >
        <div class="flex items-start gap-3">
          <div
            class="flex size-9 shrink-0 items-center justify-center rounded-full"
            :class="
              dialogState.danger
                ? 'bg-destructive/12 text-destructive'
                : 'bg-primary/12 text-primary'
            "
          >
            <TriangleExclamationPoint class="size-4" />
          </div>
          <div class="min-w-0 flex-1 space-y-1.5">
            <AlertDialogTitle class="text-sm font-semibold">
              {{ dialogState.danger ? t("dlg.warnTitle") : t("dlg.title") }}
            </AlertDialogTitle>
            <AlertDialogDescription
              class="text-xs leading-relaxed text-muted-foreground whitespace-pre-wrap break-words"
            >
              {{ dialogState.message }}
            </AlertDialogDescription>
          </div>
        </div>

        <div class="mt-5 flex justify-end gap-2">
          <AlertDialogCancel as-child>
            <Button
              v-if="dialogState.mode === 'confirm'"
              variant="outline"
              size="sm"
              @click="cancel"
            >
              {{ t("dlg.cancel") }}
            </Button>
          </AlertDialogCancel>
          <AlertDialogAction as-child>
            <Button
              ref="okBtn"
              :variant="dialogState.danger ? 'destructive' : 'default'"
              size="sm"
              @click="ok"
            >
              {{ t("dlg.ok") }}
            </Button>
          </AlertDialogAction>
        </div>
      </AlertDialogContent>
    </AlertDialogPortal>
  </AlertDialogRoot>
</template>

<script setup lang="ts">
import { nextTick, ref, watch } from "vue";
import {
  AlertDialogAction,
  AlertDialogCancel,
  AlertDialogContent,
  AlertDialogDescription,
  AlertDialogOverlay,
  AlertDialogPortal,
  AlertDialogRoot,
  AlertDialogTitle,
} from "reka-ui";
import { TriangleExclamationPoint } from "@lucide/vue";
import { dialogState, settleDialog } from "../dialog";
import { t } from "../i18n";
import { Button } from "./ui";

const okBtn = ref<{ $el?: HTMLElement } | null>(null);

function ok() {
  settleDialog(true);
}

function cancel() {
  settleDialog(false);
}

/** 点遮罩 / 按 Esc 关闭时按"取消"结算（统一收口到 settleDialog） */
function onOpenChange(open: boolean) {
  if (!open && dialogState.open) cancel();
}

// 打开时把焦点放在"确定"上（Enter 直接确认），与旧实现行为一致
watch(
  () => dialogState.open,
  (v) => {
    if (v) nextTick(() => okBtn.value?.$el?.focus());
  }
);
</script>
