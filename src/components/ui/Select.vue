<script setup lang="ts">
import { computed, type HTMLAttributes } from "vue";
import {
  SelectContent,
  SelectGroup,
  SelectItem,
  SelectItemIndicator,
  SelectItemText,
  SelectPortal,
  SelectRoot,
  SelectTrigger,
  SelectValue,
  SelectViewport,
  type SelectRootProps,
} from "reka-ui";
import { Check, ChevronDown } from "@lucide/vue";
import { cn } from "@/lib/utils";

export interface SelectOption {
  value: string | number;
  label: string;
}

const props = defineProps<
  SelectRootProps & {
    options: SelectOption[];
    placeholder?: string;
    class?: HTMLAttributes["class"];
  }
>();

const triggerClass = computed(() =>
  cn(
    "flex h-9 w-full items-center justify-between gap-2 rounded-md border border-input bg-transparent px-3 py-2 text-sm whitespace-nowrap transition-colors cursor-pointer focus:outline-none focus:ring-2 focus:ring-ring/40 disabled:cursor-not-allowed disabled:opacity-50 [&>span]:truncate",
    props.class
  )
);
</script>

<template>
  <SelectRoot
    :model-value="modelValue"
    :disabled="disabled"
    @update:model-value="$emit('update:modelValue', $event)"
  >
    <SelectTrigger data-slot="select-trigger" :class="triggerClass">
      <SelectValue :placeholder="placeholder" />
      <ChevronDown class="h-4 w-4 shrink-0 opacity-50" />
    </SelectTrigger>
    <SelectPortal>
      <SelectContent
        position="popper"
        :side-offset="4"
        class="z-50 max-h-80 min-w-[8rem] overflow-hidden rounded-md border border-border bg-popover text-popover-foreground shadow-md"
      >
        <SelectViewport class="p-1">
          <SelectGroup>
            <SelectItem
              v-for="opt in options"
              :key="String(opt.value)"
              :value="opt.value"
              class="relative flex w-full cursor-pointer items-center rounded-sm py-1.5 pr-8 pl-2 text-sm outline-none select-none data-[highlighted]:bg-accent data-[highlighted]:text-accent-foreground data-[disabled]:pointer-events-none data-[disabled]:opacity-50"
            >
              <SelectItemText>{{ opt.label }}</SelectItemText>
              <SelectItemIndicator class="absolute right-2 flex h-3.5 w-3.5 items-center justify-center">
                <Check class="h-4 w-4" />
              </SelectItemIndicator>
            </SelectItem>
          </SelectGroup>
        </SelectViewport>
      </SelectContent>
    </SelectPortal>
  </SelectRoot>
</template>
