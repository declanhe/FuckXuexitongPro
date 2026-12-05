// shadcn-vue 的 class 合并工具：后写的类覆盖先写的（cn("px-2", "px-4") -> "px-4"）。
import { clsx, type ClassValue } from "clsx";
import { twMerge } from "tailwind-merge";

export function cn(...inputs: ClassValue[]): string {
  return twMerge(clsx(inputs));
}
