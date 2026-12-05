<script setup lang="ts">
import { computed, type HTMLAttributes } from "vue";
import { TabsRoot, type TabsRootProps } from "reka-ui";
import { cn } from "@/lib/utils";

const props = defineProps<
  TabsRootProps & { class?: HTMLAttributes["class"] }
>();
const classes = computed(() => cn("flex flex-col gap-4", props.class));
</script>

<template>
  <TabsRoot
    data-slot="tabs"
    :model-value="modelValue"
    :default-value="defaultValue"
    :orientation="orientation"
    :activation-mode="activationMode"
    :class="classes"
    @update:model-value="$emit('update:modelValue', $event)"
  >
    <slot />
  </TabsRoot>
</template>
