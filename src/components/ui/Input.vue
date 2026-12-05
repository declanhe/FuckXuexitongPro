<script setup lang="ts">
import { computed, type HTMLAttributes } from "vue";
import { cn } from "@/lib/utils";

// 支持 v-model（含 .number / .trim 修饰符）：
// 只声明 class 的话 modelValue 会落进 $attrs 当普通属性，输入根本不生效。
const props = defineProps<{
  class?: HTMLAttributes["class"];
  modelValue?: string | number;
  modelModifiers?: { number?: boolean; trim?: boolean };
}>();

const emit = defineEmits<{ "update:modelValue": [value: any] }>();

const classes = computed(() =>
  cn(
    "h-9 w-full rounded-md border border-input bg-transparent px-3 py-1 text-sm shadow-none transition-colors placeholder:text-muted-foreground focus-visible:outline-none focus-visible:ring-2 focus-visible:ring-ring/40 disabled:cursor-not-allowed disabled:opacity-50",
    props.class
  )
);

function onInput(e: Event) {
  let raw = (e.target as HTMLInputElement).value;
  if (props.modelModifiers?.trim) raw = raw.trim();
  if (props.modelModifiers?.number) {
    if (raw === "") {
      emit("update:modelValue", "");
      return;
    }
    const n = Number(raw);
    emit("update:modelValue", Number.isNaN(n) ? raw : n);
    return;
  }
  emit("update:modelValue", raw);
}
</script>

<template>
  <input
    data-slot="input"
    :class="classes"
    :value="modelValue ?? ''"
    @input="onInput"
  />
</template>
