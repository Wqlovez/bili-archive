<script setup lang="ts">
import type { ToastMessage } from "../types";

defineProps<{ toasts: ToastMessage[] }>();
const emit = defineEmits<{ (e: "dismiss", id: number): void }>();
</script>

<template>
  <Teleport to="body">
    <div class="toast-stack" aria-live="polite" aria-atomic="false">
      <TransitionGroup name="toast">
        <div v-for="toast in toasts" :key="toast.id" class="toast" :class="`tone-${toast.kind}`" role="status">
          <span class="toast-icon" aria-hidden="true">
            <svg v-if="toast.kind === 'success'" viewBox="0 0 22 22" width="18" height="18"><circle cx="11" cy="11" r="9.5" fill="none" stroke="currentColor" stroke-width="1.8" /><path d="m6.8 11.2 2.8 2.8 5.6-5.9" fill="none" stroke="currentColor" stroke-width="1.8" stroke-linecap="round" stroke-linejoin="round" /></svg>
            <svg v-else-if="toast.kind === 'error'" viewBox="0 0 22 22" width="18" height="18"><circle cx="11" cy="11" r="9.5" fill="none" stroke="currentColor" stroke-width="1.8" /><path d="M11 6.3v5.8m0 2.7v.2" fill="none" stroke="currentColor" stroke-width="1.9" stroke-linecap="round" /></svg>
            <svg v-else-if="toast.kind === 'warning'" viewBox="0 0 22 22" width="18" height="18"><path d="M11 3.5 20 19H2L11 3.5Z" fill="none" stroke="currentColor" stroke-width="1.8" stroke-linejoin="round" /><path d="M11 9v4.7m0 2.4v.2" fill="none" stroke="currentColor" stroke-width="1.8" stroke-linecap="round" /></svg>
            <svg v-else viewBox="0 0 22 22" width="18" height="18"><circle cx="11" cy="11" r="9.5" fill="none" stroke="currentColor" stroke-width="1.8" /><path d="M11 10v5.2m0-8.3v.2" fill="none" stroke="currentColor" stroke-width="1.9" stroke-linecap="round" /></svg>
          </span>
          <span class="toast-text">{{ toast.text }}</span>
          <button class="toast-close" type="button" aria-label="关闭提示" title="关闭" @click="emit('dismiss', toast.id)">
            <svg viewBox="0 0 16 16" width="12" height="12" aria-hidden="true"><path d="m4 4 8 8m0-8-8 8" fill="none" stroke="currentColor" stroke-width="1.4" stroke-linecap="round" /></svg>
          </button>
        </div>
      </TransitionGroup>
    </div>
  </Teleport>
</template>

<style scoped>
.toast-stack { position: fixed; top: 72px; right: 22px; z-index: 200; display: flex; flex-direction: column; align-items: flex-end; gap: 9px; pointer-events: none; max-width: min(500px, calc(100vw - 44px)); }
.toast { pointer-events: auto; display: flex; align-items: flex-start; gap: 9px; background: #fff; border: 1px solid #dce6f3; border-left: 4px solid #5581dd; box-shadow: 0 12px 32px rgba(22, 49, 93, 0.16), 0 2px 6px rgba(22, 49, 93, 0.06); border-radius: 10px; padding: 11px 10px 11px 12px; max-width: 100%; font-size: 13px; line-height: 1.65; color: #344760; }
.toast.tone-success { border-left-color: #16a36f; }
.toast.tone-success .toast-icon { color: #129a69; }
.toast.tone-error { border-left-color: #d85a47; }
.toast.tone-error .toast-icon { color: #cc5443; }
.toast.tone-warning { border-left-color: #db912e; }
.toast.tone-warning .toast-icon { color: #c98122; }
.toast.tone-info .toast-icon { color: #3f72db; }
.toast-icon { display: inline-flex; flex: 0 0 auto; padding-top: 1px; }
.toast-text { min-width: 0; overflow-wrap: anywhere; }
.toast-close { flex: 0 0 auto; border: 0; background: transparent; color: #8b99ad; cursor: pointer; padding: 3px; margin-top: 1px; border-radius: 5px; display: inline-flex; }
.toast-close:hover { background: #eef2f8; color: #3b4f6c; }
.toast-enter-active, .toast-leave-active { transition: opacity 0.2s ease, transform 0.2s ease; }
.toast-enter-from, .toast-leave-to { opacity: 0; transform: translateY(-6px); }
@media (prefers-reduced-motion: reduce) { .toast-enter-active, .toast-leave-active { transition: none; } }
</style>
