<script setup lang="ts">
import { computed, type HTMLAttributes } from "vue";
import { Separator, type SeparatorProps } from "reka-ui";
import { cn } from "@/lib/utils";

const props = defineProps<
  SeparatorProps & { class?: HTMLAttributes["class"] }
>();
const classes = computed(() =>
  cn(
    "shrink-0 bg-border",
    props.orientation === "vertical" ? "h-full w-px" : "h-px w-full",
    props.class
  )
);
</script>

<template>
  <Separator
    data-slot="separator"
    :orientation="orientation"
    :decorative="decorative"
    :class="classes"
  />
</template>
