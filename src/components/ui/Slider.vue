<script setup lang="ts">
import { computed, type HTMLAttributes } from "vue";
import { SliderRange, SliderRoot, SliderThumb, SliderTrack, type SliderRootProps } from "reka-ui";
import { cn } from "@/lib/utils";

const props = defineProps<
  SliderRootProps & { class?: HTMLAttributes["class"] }
>();
const classes = computed(() =>
  cn(
    "relative flex w-full touch-none items-center select-none data-[disabled]:opacity-50",
    props.class
  )
);
</script>

<template>
  <SliderRoot
    data-slot="slider"
    :model-value="modelValue"
    :min="min"
    :max="max"
    :step="step"
    :disabled="disabled"
    :class="classes"
    @update:model-value="$emit('update:modelValue', $event)"
  >
    <SliderTrack class="relative h-1.5 w-full grow overflow-hidden rounded-full bg-secondary">
      <SliderRange class="absolute h-full bg-primary" />
    </SliderTrack>
    <SliderThumb
      v-for="(_, i) in modelValue ?? [0]"
      :key="i"
      class="block h-4 w-4 rounded-full border border-primary/50 bg-background shadow-sm transition-colors focus-visible:outline-none focus-visible:ring-2 focus-visible:ring-ring/40 disabled:pointer-events-none"
    />
  </SliderRoot>
</template>
