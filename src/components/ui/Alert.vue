<script setup lang="ts">
import { computed, type HTMLAttributes } from "vue";
import { cva, type VariantProps } from "class-variance-authority";
import { cn } from "@/lib/utils";

const alertVariants = cva(
  "relative flex w-full items-start gap-2.5 rounded-lg border px-3.5 py-2.5 text-sm",
  {
    variants: {
      variant: {
        default: "border-border bg-muted/50 text-foreground",
        warning: "border-warning/35 bg-warning/10 text-foreground",
        destructive: "border-destructive/35 bg-destructive/10 text-foreground",
        success: "border-success/35 bg-success/10 text-foreground",
      },
    },
    defaultVariants: { variant: "default" },
  }
);

export type AlertVariants = VariantProps<typeof alertVariants>;

const props = defineProps<{
  variant?: AlertVariants["variant"];
  class?: HTMLAttributes["class"];
}>();

const classes = computed(() =>
  cn(alertVariants({ variant: props.variant }), props.class)
);
</script>

<template>
  <div data-slot="alert" role="alert" :class="classes">
    <slot />
  </div>
</template>
