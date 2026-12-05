<script setup lang="ts">
import { computed, type HTMLAttributes } from "vue";
import { CheckboxIndicator, CheckboxRoot, type CheckboxRootProps } from "reka-ui";
import { Check } from "@lucide/vue";
import { cn } from "@/lib/utils";

const props = defineProps<
  CheckboxRootProps & { class?: HTMLAttributes["class"] }
>();
const classes = computed(() =>
  cn(
    "peer h-4 w-4 shrink-0 cursor-pointer rounded-[4px] border border-input transition-colors focus-visible:outline-none focus-visible:ring-2 focus-visible:ring-ring/40 disabled:cursor-not-allowed disabled:opacity-50 data-[state=checked]:border-primary data-[state=checked]:bg-primary data-[state=checked]:text-primary-foreground",
    props.class
  )
);
</script>

<template>
  <CheckboxRoot
    data-slot="checkbox"
    :model-value="modelValue"
    :disabled="disabled"
    :class="classes"
    @update:model-value="$emit('update:modelValue', $event)"
  >
    <CheckboxIndicator class="flex items-center justify-center text-current">
      <Check class="h-3 w-3 stroke-[3]" />
    </CheckboxIndicator>
  </CheckboxRoot>
</template>
