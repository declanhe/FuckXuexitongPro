<script setup lang="ts">
import { computed, type HTMLAttributes } from "vue";
import { TabsList, type TabsListProps } from "reka-ui";
import { cn } from "@/lib/utils";

const props = defineProps<
  TabsListProps & { class?: HTMLAttributes["class"] }
>();
const classes = computed(() =>
  cn(
    "inline-flex h-9 items-center justify-center rounded-lg bg-muted p-1 text-muted-foreground",
    props.class
  )
);
</script>

<template>
  <TabsList data-slot="tabs-list" :loop="loop" :class="classes">
    <slot />
  </TabsList>
</template>
