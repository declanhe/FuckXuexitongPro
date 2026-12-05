<script setup lang="ts">
import { computed, type HTMLAttributes } from "vue";
import { ProgressIndicator, ProgressRoot, type ProgressRootProps } from "reka-ui";
import { cn } from "@/lib/utils";

const props = defineProps<
  ProgressRootProps & { class?: HTMLAttributes["class"] }
>();
const classes = computed(() =>
  cn(
    "relative h-1.5 w-full overflow-hidden rounded-full bg-secondary",
    props.class
  )
);
</script>

<template>
  <ProgressRoot
    data-slot="progress"
    :model-value="modelValue"
    :max="max"
    :class="classes"
  >
    <ProgressIndicator
      class="h-full w-full flex-1 bg-primary transition-transform duration-500 ease-out"
      :style="{ transform: `translateX(-${100 - (modelValue ?? 0)}%)` }"
    />
  </ProgressRoot>
</template>
