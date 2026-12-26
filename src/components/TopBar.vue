<script setup lang="ts">
import { isTauri } from "../api";

defineProps<{ activeTab: "batch" | "history" }>();
const emit = defineEmits<{
  (e: "select-tab", tab: "batch" | "history"): void;
  (e: "open-settings"): void;
}>();

async function windowAction(action: "minimize" | "toggleMaximize" | "close") {
  if (!isTauri()) return;
  try {
    const { getCurrentWindow } = await import("@tauri-apps/api/window");
    const win = getCurrentWindow();
    await win[action]();
  } catch {
    // The browser preview has no native window.
  }
}
</script>

<template>
  <header class="topbar">
    <div class="brand" data-tauri-drag-region>
      <span class="brand-mark" aria-hidden="true">
        <svg viewBox="0 0 24 24" width="19" height="19" fill="currentColor">
          <path d="M7.2 4.9v14.2c0 .7.8 1.1 1.4.7l10.7-7.1a.8.8 0 0 0 0-1.4L8.6 4.2c-.6-.4-1.4 0-1.4.7Z" />
        </svg>
      </span>
      <span class="brand-name" data-tauri-drag-region>视频归档</span>
    </div>
    <span class="brand-divider" aria-hidden="true"></span>
    <nav class="primary-nav" role="tablist" aria-label="主导航" @dblclick.stop>
      <button
        id="tab-batch"
        class="nav-tab"
        :class="{ active: activeTab === 'batch' }"
        role="tab"
        :aria-selected="activeTab === 'batch'"
        aria-controls="panel-batch"
        @click="emit('select-tab', 'batch')"
      >批量下载</button>
      <button
        id="tab-history"
        class="nav-tab"
        :class="{ active: activeTab === 'history' }"
        role="tab"
        :aria-selected="activeTab === 'history'"
        aria-controls="panel-history"
        @click="emit('select-tab', 'history')"
      >任务记录</button>
    </nav>
    <div class="drag-spacer" data-tauri-drag-region @dblclick="windowAction('toggleMaximize')"></div>
    <button class="settings-link" type="button" title="设置与诊断" @click="emit('open-settings')">设置</button>
    <div class="window-controls" @dblclick.stop>
      <button class="window-btn" type="button" aria-label="最小化窗口" title="最小化" @click="windowAction('minimize')">
        <svg viewBox="0 0 16 16" width="13" height="13" aria-hidden="true"><path d="M3 8h10" fill="none" stroke="currentColor" stroke-width="1.3" stroke-linecap="round" /></svg>
      </button>
      <button class="window-btn" type="button" aria-label="最大化或还原窗口" title="最大化 / 还原" @click="windowAction('toggleMaximize')">
        <svg viewBox="0 0 16 16" width="13" height="13" aria-hidden="true"><rect x="3.5" y="3.5" width="9" height="9" rx="1" fill="none" stroke="currentColor" stroke-width="1.25" /></svg>
      </button>
      <button class="window-btn close" type="button" aria-label="关闭窗口" title="关闭" @click="windowAction('close')">
        <svg viewBox="0 0 16 16" width="14" height="14" aria-hidden="true"><path d="m4 4 8 8m0-8-8 8" fill="none" stroke="currentColor" stroke-width="1.35" stroke-linecap="round" /></svg>
      </button>
    </div>
  </header>
</template>

<style scoped>
.topbar {
  height: 61px;
  flex: 0 0 61px;
  display: flex;
  align-items: center;
  background: #ffffff;
  border-bottom: 1px solid var(--line);
  padding: 0 0 0 25px;
  user-select: none;
  position: relative;
  z-index: 20;
}
.brand {
  display: inline-flex;
  align-items: center;
  gap: 11px;
  flex: 0 0 auto;
  cursor: default;
}
.brand-mark {
  width: 36px;
  height: 36px;
  display: inline-flex;
  align-items: center;
  justify-content: center;
  color: #fff;
  background: linear-gradient(145deg, #3477f6 0%, #1b5ee4 100%);
  border-radius: 10px;
  box-shadow: 0 3px 9px rgba(35, 95, 228, 0.22);
  padding-left: 2px;
}
.brand-name {
  color: #1d2a43;
  font-size: 20px;
  font-weight: 750;
  letter-spacing: 0.5px;
  white-space: nowrap;
}
.brand-divider {
  width: 1px;
  height: 24px;
  background: #e2e8f2;
  margin: 2px 24px 0 22px;
  flex: 0 0 auto;
}
.primary-nav {
  display: flex;
  align-items: stretch;
  height: 100%;
  gap: 9px;
}
.nav-tab {
  position: relative;
  height: 100%;
  padding: 2px 17px 0;
  font-size: 17px;
  font-weight: 500;
  color: #586780;
  background: transparent;
  border: 0;
  cursor: pointer;
  transition: color 0.16s ease;
  white-space: nowrap;
}
.nav-tab:hover { color: #1e56d6; }
.nav-tab.active {
  color: #1d5edc;
  font-weight: 700;
}
.nav-tab.active::after {
  content: "";
  position: absolute;
  left: 17px;
  right: 17px;
  bottom: 0;
  height: 3px;
  border-radius: 3px 3px 0 0;
  background: #2364e8;
}
.drag-spacer {
  flex: 1 1 auto;
  height: 100%;
  min-width: 20px;
}
.settings-link {
  border: 0;
  background: transparent;
  color: #56657f;
  font-size: 16px;
  padding: 8px 22px 9px 14px;
  border-radius: 8px;
  cursor: pointer;
  white-space: nowrap;
}
.settings-link:hover { color: #1f5ddc; background: #f2f6fd; }
.window-controls { display: flex; height: 100%; align-items: stretch; flex: 0 0 auto; }
.window-btn {
  width: 45px;
  border: 0;
  background: transparent;
  color: #303c53;
  display: inline-flex;
  align-items: center;
  justify-content: center;
  cursor: pointer;
}
.window-btn:hover { background: #eef2f8; }
.window-btn.close:hover { background: #e5484d; color: #fff; }
@media (max-width: 1120px) {
  .brand-divider { margin-left: 16px; margin-right: 12px; }
  .nav-tab { padding-left: 12px; padding-right: 12px; font-size: 16px; }
  .nav-tab.active::after { left: 12px; right: 12px; }
}
</style>
