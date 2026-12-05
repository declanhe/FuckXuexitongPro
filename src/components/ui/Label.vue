<script setup lang="ts">
import { computed, type HTMLAttributes } from "vue";
import { Label, type LabelProps } from "reka-ui";
import { cn } from "@/lib/utils";

const props = defineProps<LabelProps & { class?: HTMLAttributes["class"] }>();
const classes = computed(() =>
  cn("text-sm font-medium leading-none", props.class)
);
</script>

<template>
  <Label data-slot="label" :class="classes"><slot /></Label>
</template>
