<script setup lang="ts">
import { computed, type HTMLAttributes } from "vue";
import { SwitchRoot, SwitchThumb, type SwitchRootProps } from "reka-ui";
import { cn } from "@/lib/utils";

const props = defineProps<
  SwitchRootProps & { class?: HTMLAttributes["class"] }
>();
const classes = computed(() =>
  cn(
    "peer inline-flex h-5 w-9 shrink-0 cursor-pointer items-center rounded-full border-2 border-transparent transition-colors focus-visible:outline-none focus-visible:ring-2 focus-visible:ring-ring/40 disabled:cursor-not-allowed disabled:opacity-50 data-[state=checked]:bg-primary data-[state=unchecked]:bg-input",
    props.class
  )
);
</script>

<template>
  <SwitchRoot
    data-slot="switch"
    :model-value="modelValue"
    :disabled="disabled"
    :class="classes"
    @update:model-value="$emit('update:modelValue', $event)"
  >
    <SwitchThumb
      class="pointer-events-none block h-4 w-4 rounded-full bg-background shadow-sm ring-0 transition-transform data-[state=checked]:translate-x-4 data-[state=unchecked]:translate-x-0"
    />
  </SwitchRoot>
</template>
