<script setup lang="ts">
const props = withDefaults(defineProps<{
  activeTab: "batch" | "history";
  theme?: "auto" | "light" | "dark";
  recentRoots?: string[];
}>(), { theme: "auto", recentRoots: () => [] });
const emit = defineEmits<{
  (e: "select-tab", tab: "batch" | "history"): void;
  (e: "open-settings"): void;
  (e: "set-theme", theme: "auto" | "light" | "dark"): void;
}>();

function onTheme(event: Event) {
  emit("set-theme", (event.target as HTMLSelectElement).value as "auto" | "light" | "dark");
}

function shortRoot(path: string): string {
  const trimmed = path.replace(/[\\/]+$/, "");
  const parts = trimmed.split(/[\\/]/);
  return parts.length > 28 ? `…${trimmed.slice(-28)}` : trimmed;
}
</script>

<template>
  <aside class="sidebar" aria-label="应用侧栏">
    <div class="side-brand" data-tauri-drag-region>
      <img class="brand-icon" src="/framedock-icon.svg" alt="" draggable="false" />
      <div class="brand-copy">
        <strong data-tauri-drag-region>帧匣</strong>
        <span data-tauri-drag-region>FrameDock</span>
      </div>
    </div>

    <nav class="side-nav" role="tablist" aria-label="主导航">
      <button
        id="tab-batch"
        class="side-nav-button"
        :class="{ active: props.activeTab === 'batch' }"
        role="tab"
        :aria-selected="props.activeTab === 'batch'"
        aria-controls="panel-batch"
        @click="emit('select-tab', 'batch')"
      >
        <svg viewBox="0 0 24 24" width="21" height="21" fill="none" stroke="currentColor" stroke-width="1.8" stroke-linecap="round" stroke-linejoin="round" aria-hidden="true">
          <path d="M12 4v11m0 0-4-4m4 4 4-4M5 19h14" />
        </svg>
        <span>批量下载</span>
      </button>
      <button
        id="tab-history"
        class="side-nav-button"
        :class="{ active: props.activeTab === 'history' }"
        role="tab"
        :aria-selected="props.activeTab === 'history'"
        aria-controls="panel-history"
        @click="emit('select-tab', 'history')"
      >
        <svg viewBox="0 0 24 24" width="21" height="21" fill="none" stroke="currentColor" stroke-width="1.8" stroke-linecap="round" stroke-linejoin="round" aria-hidden="true">
          <path d="M4 12a8 8 0 1 0 2.4-5.7L4 8.6M4 4v4.6h4.6M12 8v4.5l3 1.7" />
        </svg>
        <span>任务记录</span>
      </button>
    </nav>

    <div class="side-section">
      <span class="side-caption">保存位置</span>
      <div v-if="props.recentRoots.length" class="recent-roots">
        <div v-for="path in props.recentRoots" :key="path" class="recent-root" :title="path">
          <svg viewBox="0 0 24 24" width="17" height="17" fill="none" stroke="currentColor" stroke-width="1.7" stroke-linejoin="round" aria-hidden="true">
            <path d="M3.5 7.5c0-.8.7-1.5 1.5-1.5h4.4l2 2h7.6c.8 0 1.5.7 1.5 1.5v8c0 .8-.7 1.5-1.5 1.5H5c-.8 0-1.5-.7-1.5-1.5v-10Z" />
          </svg>
          <span>{{ shortRoot(path) }}</span>
        </div>
      </div>
      <p v-else class="empty-roots">创建任务后显示最近目录</p>
    </div>

    <div class="side-spacer" data-tauri-drag-region></div>

    <label class="theme-row">
      <span>外观</span>
      <select :value="props.theme" aria-label="外观主题" @change="onTheme">
        <option value="auto">跟随系统</option>
        <option value="light">浅色</option>
        <option value="dark">深色</option>
      </select>
    </label>

    <button class="side-settings" type="button" @click="emit('open-settings')">
      <svg viewBox="0 0 24 24" width="20" height="20" fill="none" stroke="currentColor" stroke-width="1.8" stroke-linecap="round" stroke-linejoin="round" aria-hidden="true">
        <path d="M4 7h10m4 0h2M4 17h2m4 0h10M14 4v6M7 14v6" />
      </svg>
      <span>设置</span>
    </button>
  </aside>
</template>

<style scoped>
.sidebar {
  height: 100vh;
  min-height: 0;
  display: flex;
  flex-direction: column;
  gap: 12px;
  padding: 20px 14px 18px;
  background: var(--sidebar-bg, #e4eef9);
  border-right: 1px solid var(--line, #d3e0ef);
  color: var(--text, #18263b);
  user-select: none;
  overflow: hidden;
}
.side-brand { display: flex; align-items: center; gap: 10px; padding: 0 8px 14px; cursor: default; }
.brand-icon { width: 38px; height: 38px; flex: 0 0 auto; filter: drop-shadow(0 3px 6px rgba(10, 88, 170, .20)); }
.brand-copy { display: flex; flex-direction: column; line-height: 1.12; }
.brand-copy strong { font-size: 20px; letter-spacing: 1px; color: var(--text-strong, #13243a); font-weight: 750; }
.brand-copy span { margin-top: 3px; font-size: 12px; letter-spacing: .6px; color: var(--muted, #53647a); font-weight: 600; }
.side-nav { display: flex; flex-direction: column; gap: 5px; }
.side-nav-button {
  display: flex; align-items: center; gap: 10px; width: 100%; min-height: 44px; padding: 0 12px;
  border: 1px solid transparent; border-radius: 10px; background: transparent; color: var(--muted, #53647a);
  font: inherit; font-size: 14px; font-weight: 600; text-align: left; cursor: pointer;
  transition: background .15s ease, color .15s ease, border-color .15s ease;
}
.side-nav-button:hover { color: var(--accent, #0965c1); background: var(--accent-soft, #e3f0ff); }
.side-nav-button.active { background: var(--surface, #fff); color: var(--accent, #0965c1); border-color: var(--line, #d3e0ef); box-shadow: var(--shadow-xs, 0 2px 8px rgba(21, 66, 120, .06)); }
.side-section { margin-top: 10px; padding: 16px 7px 0; border-top: 1px solid var(--line, #d3e0ef); min-height: 0; overflow: hidden; }
.side-caption { display: block; margin-bottom: 8px; color: var(--muted, #53647a); font-size: 12px; font-weight: 600; letter-spacing: .2px; }
.recent-root { display: flex; align-items: center; gap: 7px; padding: 5px 0; color: var(--muted, #53647a); font-size: 12px; min-width: 0; }
.recent-root svg { flex: 0 0 auto; color: var(--accent, #0965c1); opacity: .85; }
.recent-root span { overflow: hidden; text-overflow: ellipsis; white-space: nowrap; }
.empty-roots { margin: 6px 0 0; color: var(--muted-soft, #7a8ca2); font-size: 12px; line-height: 1.65; }
.side-spacer { flex: 1 1 auto; min-height: 10px; }
.theme-row { display: flex; align-items: center; justify-content: space-between; gap: 8px; padding: 0 8px; color: var(--muted, #53647a); font-size: 12px; }
.theme-row select { min-width: 86px; height: 28px; border: 1px solid var(--line, #d3e0ef); border-radius: 7px; background: var(--surface, #fff); color: var(--text, #18263b); font: inherit; font-size: 12px; padding: 0 5px; }
.side-settings { display: flex; align-items: center; gap: 9px; width: 100%; height: 38px; padding: 0 10px; border: 0; border-radius: 9px; background: transparent; color: var(--muted, #53647a); font: inherit; font-size: 13px; font-weight: 600; cursor: pointer; text-align: left; }
.side-settings:hover { background: var(--accent-soft, #e3f0ff); color: var(--accent, #0965c1); }
@media (max-width: 1100px) {
  .sidebar { padding-left: 10px; padding-right: 10px; }
  .brand-copy strong { font-size: 18px; }
  .recent-roots { display: none; }
}
</style>
