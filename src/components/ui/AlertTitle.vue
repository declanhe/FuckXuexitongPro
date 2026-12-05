<script setup lang="ts">
import { computed, type HTMLAttributes } from "vue";
import { cn } from "@/lib/utils";

const props = defineProps<{ class?: HTMLAttributes["class"] }>();
const classes = computed(() =>
  cn("text-sm font-semibold leading-snug", props.class)
);
</script>

<template>
  <div data-slot="alert-title" :class="classes"><slot /></div>
</template>
