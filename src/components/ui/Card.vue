<script setup lang="ts">
import { computed, type HTMLAttributes } from "vue";
import { cn } from "@/lib/utils";

const props = defineProps<{ class?: HTMLAttributes["class"] }>();
const classes = computed(() =>
  cn(
    "flex flex-col gap-1.5 rounded-lg border border-border bg-card text-card-foreground",
    props.class
  )
);
</script>

<template>
  <div data-slot="card" :class="classes">
    <slot />
  </div>
</template>
