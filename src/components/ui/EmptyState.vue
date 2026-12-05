<script setup lang="ts">
import type { Component } from "vue";

defineProps<{
  icon?: Component;
  title: string;
  description?: string;
}>();
</script>

<template>
  <div class="flex flex-col items-center justify-center gap-2 py-16 text-center">
    <div
      v-if="icon"
      class="flex h-10 w-10 items-center justify-center rounded-full border border-border bg-muted/40 text-muted-foreground"
    >
      <component :is="icon" class="h-5 w-5" />
    </div>
    <p class="text-sm font-medium">{{ title }}</p>
    <p v-if="description" class="max-w-sm text-xs leading-relaxed text-muted-foreground">
      {{ description }}
    </p>
    <div class="mt-1"><slot /></div>
  </div>
</template>
