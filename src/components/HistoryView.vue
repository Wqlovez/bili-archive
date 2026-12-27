<script setup lang="ts">
import { computed, nextTick, onBeforeUnmount, onMounted, ref, watch } from "vue";
import Avatar from "./Avatar.vue";
import { api, errText } from "../api";
import { formatDateTime, jobStateLabel } from "../format";
import type { JobOverview } from "../types";

const props = withDefaults(defineProps<{
  jobs: JobOverview[];
  activeJobId: string | null;
  loading?: boolean;
}>(), { loading: false });
const emit = defineEmits<{
  (e: "view", jobId: string): void;
  (e: "refresh"): void;
  (e: "go-batch"): void;
  (e: "deleted", ids: string[]): void;
  (e: "notify", payload: { kind: "error" | "success" | "info" | "warning"; text: string }): void;
}>();

const query = ref("");
const filterYear = ref("all");
const filterMonth = ref("all");
const filterState = ref("all");
const manageMode = ref(false);
const selectedIds = ref<string[]>([]);
const lastSelectedIndex = ref<number | null>(null);
const openMenuId = ref<string | null>(null);
const confirmTargets = ref<JobOverview[] | null>(null);
const confirmRevisions = ref<Record<string, number>>({});
const submittingDelete = ref(false);
const confirmError = ref<string | null>(null);
const cancelButton = ref<HTMLButtonElement | null>(null);
const searchInput = ref<HTMLInputElement | null>(null);
const listRegion = ref<HTMLElement | null>(null);

const years = computed(() => Array.from(new Set(props.jobs.map((j) => j.job.year))).sort((a, b) => b - a));
const stateOptions = computed(() => Array.from(new Set(props.jobs.map((j) => j.job.state))).map((s) => ({ value: s, label: jobStateLabel(s as never) })));

function inFilter(item: JobOverview): boolean {
  const q = query.value.trim().toLowerCase();
  if (q && !item.job.creatorName.toLowerCase().includes(q) && !String(item.job.uid).includes(q)) return false;
  if (filterYear.value !== "all" && item.job.year !== Number(filterYear.value)) return false;
  if (filterMonth.value !== "all") {
    if (item.job.month === null || item.job.month !== Number(filterMonth.value)) return false;
  }
  if (filterState.value !== "all" && item.job.state !== filterState.value) return false;
  return true;
}

const filtered = computed(() => props.jobs.filter(inFilter).slice().sort((a, b) => b.job.createdAt - a.job.createdAt || a.job.jobId.localeCompare(b.job.jobId)));
const selectable = computed(() => filtered.value.filter((o) => o.job.canDelete));
const selectedSet = computed(() => new Set(selectedIds.value));
const selectedJobs = computed(() => props.jobs.filter((o) => selectedSet.value.has(o.job.jobId)));
const allSelected = computed(() => selectable.value.length > 0 && selectable.value.every((o) => selectedSet.value.has(o.job.jobId)));
const someSelected = computed(() => !allSelected.value && selectedIds.value.length > 0);
const protectedCount = computed(() => filtered.value.filter((o) => !o.job.canDelete).length);
const filteredEmpty = computed(() => props.jobs.length > 0 && filtered.value.length === 0);
const confirmConflict = computed(() => {
  if (!confirmTargets.value) return false;
  return confirmTargets.value.some((snapshot) => {
    const current = props.jobs.find((o) => o.job.jobId === snapshot.job.jobId);
    return !current || !current.job.canDelete || current.job.revision !== confirmRevisions.value[snapshot.job.jobId];
  });
});
const confirmHasFailures = computed(() => (confirmTargets.value ?? []).some((o) => o.summary.failedParts > 0 || ["failed", "partial", "restricted"].includes(o.job.state)));

watch([query, filterYear, filterMonth, filterState], () => {
  selectedIds.value = [];
  lastSelectedIndex.value = null;
  openMenuId.value = null;
});
watch(() => props.jobs, () => {
  const valid = new Set(props.jobs.filter((o) => o.job.canDelete && inFilter(o)).map((o) => o.job.jobId));
  selectedIds.value = selectedIds.value.filter((id) => valid.has(id));
});
watch(manageMode, (on) => {
  if (!on) { selectedIds.value = []; lastSelectedIndex.value = null; }
  openMenuId.value = null;
});

function clearSelection() { selectedIds.value = []; lastSelectedIndex.value = null; }
function toggleManage() { manageMode.value = !manageMode.value; }
function toggleSelect(item: JobOverview) {
  if (!item.job.canDelete) return;
  const id = item.job.jobId;
  if (selectedIds.value.includes(id)) selectedIds.value = selectedIds.value.filter((x) => x !== id);
  else selectedIds.value = [...selectedIds.value, id];
  lastSelectedIndex.value = filtered.value.findIndex((o) => o.job.jobId === id);
}
function selectRange(toIndex: number) {
  const from = lastSelectedIndex.value ?? toIndex;
  const lo = Math.min(from, toIndex), hi = Math.max(from, toIndex);
  const next = new Set(selectedIds.value);
  for (let i = lo; i <= hi; i += 1) {
    const item = filtered.value[i];
    if (item?.job.canDelete) next.add(item.job.jobId);
  }
  selectedIds.value = [...next];
  lastSelectedIndex.value = toIndex;
}
function onRowCheckbox(item: JobOverview, index: number, event: Event) {
  const native = event as MouseEvent;
  if (native.shiftKey) {
    event.preventDefault();
    selectRange(index);
    return;
  }
  toggleSelect(item);
}
function toggleAll() {
  if (allSelected.value) selectedIds.value = [];
  else selectedIds.value = selectable.value.map((o) => o.job.jobId);
}
function onListKeydown(event: KeyboardEvent) {
  if ((event.ctrlKey || event.metaKey) && event.key.toLowerCase() === "a" && manageMode.value) {
    const target = event.target as HTMLElement | null;
    if (target && ["TEXTAREA", "SELECT"].includes(target.tagName)) return;
    if (target && target.tagName === "INPUT" && (target as HTMLInputElement).type !== "checkbox") return;
    event.preventDefault();
    selectedIds.value = selectable.value.map((o) => o.job.jobId);
  }
}
function shortId(id: string): string { return id.slice(0, 8); }
function selectedSummary(): string {
  return selectedJobs.value.map((o) => `${o.job.creatorName} · UID ${o.job.uid} · ${o.job.year}${o.job.month ? `-${String(o.job.month).padStart(2, "0")}` : " 全年"} · ${jobStateLabel(o.job.state)} · #${shortId(o.job.jobId)}`).join("\n");
}
async function copySummary() {
  if (!selectedIds.value.length) return;
  try {
    await navigator.clipboard.writeText(selectedSummary());
    emit("notify", { kind: "success", text: `已复制 ${selectedIds.value.length} 条任务摘要。` });
  } catch {
    emit("notify", { kind: "error", text: "无法写入剪贴板，请检查系统剪贴板权限。" });
  }
}
function openConfirm(targets: JobOverview[]) {
  if (!targets.length) return;
  confirmTargets.value = targets;
  confirmRevisions.value = Object.fromEntries(targets.map((o) => [o.job.jobId, o.job.revision]));
  confirmError.value = null;
  openMenuId.value = null;
  nextTick(() => cancelButton.value?.focus());
}
function askDeleteSelected() {
  if (!selectedIds.value.length) return;
  openConfirm(selectedJobs.value);
}
function askDeleteSingle(item: JobOverview) {
  if (!item.job.canDelete) return;
  openConfirm([item]);
}
function closeConfirm() {
  if (submittingDelete.value) return;
  confirmTargets.value = null;
  confirmRevisions.value = {};
  confirmError.value = null;
}
async function submitDelete() {
  const targets = confirmTargets.value;
  if (!targets || !targets.length || submittingDelete.value || confirmConflict.value) return;
  submittingDelete.value = true;
  confirmError.value = null;
  try {
    const result = await api.deleteJobRecords(targets.map((o) => ({ jobId: o.job.jobId, revision: confirmRevisions.value[o.job.jobId] })));
    const ids = result.deletedIds;
    submittingDelete.value = false;
    confirmTargets.value = null;
    confirmRevisions.value = {};
    selectedIds.value = selectedIds.value.filter((id) => !ids.includes(id));
    if (!props.jobs.some((o) => !ids.includes(o.job.jobId))) manageMode.value = false;
    emit("notify", { kind: "success", text: `已删除 ${ids.length} 条任务记录；视频与 Excel 清单文件已保留。` });
    emit("deleted", ids);
  } catch (e) {
    submittingDelete.value = false;
    confirmError.value = errText(e);
    confirmTargets.value = null;
    confirmRevisions.value = {};
    emit("notify", { kind: "error", text: `${errText(e)}。列表已刷新，请重新确认要删除的记录。`, });
    emit("refresh");
  }
}
function onGlobalKeydown(event: KeyboardEvent) {
  if (event.key === "Escape") {
    if (confirmTargets.value) { if (!submittingDelete.value) closeConfirm(); event.preventDefault(); return; }
    if (openMenuId.value) { openMenuId.value = null; return; }
    if (manageMode.value) { manageMode.value = false; return; }
  }
  if ((event.ctrlKey || event.metaKey) && event.key.toLowerCase() === "f") {
    event.preventDefault();
    searchInput.value?.focus();
  }
}
function clearFilters() { query.value = ""; filterYear.value = "all"; filterMonth.value = "all"; filterState.value = "all"; }
onMounted(() => window.addEventListener("keydown", onGlobalKeydown));
onBeforeUnmount(() => window.removeEventListener("keydown", onGlobalKeydown));
</script>

<template>
  <section id="panel-history" class="history-view" role="tabpanel" aria-labelledby="tab-history">
    <div class="history-card">
      <header class="history-head">
        <div class="history-title">
          <h1>任务记录</h1>
          <span class="record-count">共 {{ props.jobs.length }} 条</span>
        </div>
        <div class="history-head-actions">
          <button class="ghost-button" type="button" :disabled="props.loading" aria-label="刷新任务记录" title="刷新任务记录" @click="emit('refresh')">
            <svg viewBox="0 0 20 20" width="16" height="16" fill="none" stroke="currentColor" stroke-width="1.7" stroke-linecap="round" stroke-linejoin="round" :class="{ spinning: props.loading }" aria-hidden="true"><path d="M16.2 8.4A6.5 6.5 0 1 0 16 12" /><path d="M16.4 3.8v4.8h-4.8" /></svg>
            刷新
          </button>
          <button v-if="props.jobs.length" class="manage-button" :class="{ active: manageMode }" type="button" @click="toggleManage">{{ manageMode ? "退出管理" : "批量管理" }}</button>
        </div>
      </header>

      <div v-if="props.jobs.length" class="filter-row">
        <div class="search-box">
          <svg viewBox="0 0 24 24" width="17" height="17" fill="none" stroke="currentColor" stroke-width="1.8" stroke-linecap="round" aria-hidden="true"><circle cx="10.8" cy="10.8" r="6.3" /><path d="m15.6 15.6 4.2 4.2" /></svg>
          <input ref="searchInput" v-model="query" type="search" placeholder="搜索 UP 主或 UID" aria-label="搜索任务记录的 UP 主或 UID" />
        </div>
        <select v-model="filterYear" aria-label="按归档年份筛选">
          <option value="all">全部年份</option><option v-for="y in years" :key="y" :value="String(y)">{{ y }} 年</option>
        </select>
        <select v-model="filterMonth" aria-label="按归档月份筛选">
          <option value="all">全部月份</option><option v-for="m in 12" :key="m" :value="String(m)">{{ m }} 月</option>
        </select>
        <select v-model="filterState" aria-label="按任务状态筛选">
          <option value="all">全部状态</option><option v-for="s in stateOptions" :key="s.value" :value="s.value">{{ s.label }}</option>
        </select>
        <span class="sort-note">创建时间倒序</span>
      </div>

      <div v-if="manageMode" class="manage-bar">
        <div class="manage-count"><strong>已选 {{ selectedIds.length }} 条</strong></div>
        <button class="inline-link" type="button" :disabled="!selectable.length" @click="toggleAll">{{ allSelected ? "取消全选" : `全选可操作的 ${selectable.length} 条` }}</button>
        <button class="inline-link" type="button" :disabled="!selectedIds.length" @click="clearSelection">清空选择</button>
        <span class="manage-tail">
          <button class="inline-link with-icon" type="button" :disabled="!selectedIds.length" @click="copySummary">
            <svg viewBox="0 0 20 20" width="15" height="15" fill="none" stroke="currentColor" stroke-width="1.7" aria-hidden="true"><rect x="6.5" y="6.5" width="9" height="10" rx="1.5" /><path d="M4.5 13V4.5c0-.8.7-1.5 1.5-1.5h7" /></svg>复制摘要
          </button>
          <button class="danger-button" type="button" :disabled="!selectedIds.length" @click="askDeleteSelected">
            <svg viewBox="0 0 20 20" width="15" height="15" fill="none" stroke="currentColor" stroke-width="1.7" stroke-linecap="round" stroke-linejoin="round" aria-hidden="true"><path d="M4 6h12M8 6V4h4v2M6 6l.7 10h6.6L14 6M8.5 9v4.5m3-4.5v4.5" /></svg>删除记录（{{ selectedIds.length }}）
          </button>
        </span>
      </div>

      <div v-if="props.jobs.length === 0 && !props.loading" class="history-empty">
        <div class="empty-emblem" aria-hidden="true">
          <svg viewBox="0 0 72 64" width="70" height="62" fill="none"><rect x="10" y="15" width="46" height="36" rx="9" fill="var(--accent-soft)" stroke="var(--line-strong)" stroke-width="1.5" /><path d="M23 27h20M23 34h14M23 41h17" stroke="var(--muted-soft)" stroke-width="2.2" stroke-linecap="round" /><circle cx="53" cy="46" r="11" fill="var(--surface)" stroke="var(--line-strong)" stroke-width="1.8" /><path d="M53 40.5v6l3.8 2.1" stroke="var(--accent)" stroke-width="1.8" stroke-linecap="round" stroke-linejoin="round" /></svg>
        </div>
        <h2>还没有任务记录</h2>
        <p>在「批量下载」里扫描一个 UP 主的年月投稿，<br />任务、清单和文件索引就会出现在这里。</p>
        <button class="go-button" type="button" @click="emit('go-batch')">去创建任务</button>
      </div>

      <div v-else-if="filteredEmpty" class="history-empty compact-empty">
        <h2>没有符合条件的任务记录</h2>
        <p>换一个 UP 主、年月或任务状态再试，筛选条件不会删除任何记录。</p>
        <button class="go-button" type="button" @click="clearFilters">清除筛选</button>
      </div>

      <div v-else ref="listRegion" class="history-table-wrap" tabindex="0" aria-label="任务记录列表，可聚焦后使用 Ctrl+A 全选当前筛选下可操作记录" @keydown="onListKeydown">
        <div class="history-table" role="table" aria-label="任务记录列表">
          <div class="history-row history-header" role="row">
            <div v-if="manageMode" class="check-cell">
              <input type="checkbox" class="row-check" :checked="allSelected" :indeterminate="someSelected" :disabled="!selectable.length" aria-label="全选当前筛选下可操作的任务记录" @change="toggleAll" />
            </div>
            <div role="columnheader">UP 主</div>
            <div role="columnheader">归档范围</div>
            <div role="columnheader">投稿 / 文件</div>
            <div role="columnheader">状态</div>
            <div role="columnheader">创建时间</div>
            <div role="columnheader" class="align-right">操作</div>
          </div>
          <div v-for="(item, index) in filtered" :key="item.job.jobId" class="history-row" :class="{ current: item.job.jobId === props.activeJobId, selected: selectedSet.has(item.job.jobId), locked: !item.job.canDelete }" role="row">
            <div v-if="manageMode" class="check-cell">
              <label v-if="item.job.canDelete" class="check-wrap">
                <input type="checkbox" class="row-check" :checked="selectedSet.has(item.job.jobId)" :aria-label="`选择任务 ${item.job.creatorName} ${item.job.year}`" @click="onRowCheckbox(item, index, $event)" @change="() => {}" />
              </label>
              <span v-else class="lock-wrap" :title="item.job.blockedReason || '任务受保护，暂时不能删除'" tabindex="0" :aria-label="`受保护：${item.job.blockedReason || '任务暂不能删除'}`">
                <svg viewBox="0 0 20 20" width="16" height="16" fill="none" stroke="currentColor" stroke-width="1.7" stroke-linejoin="round" aria-hidden="true"><rect x="4.5" y="9" width="11" height="8" rx="2" /><path d="M7 9V6.7a3 3 0 0 1 6 0V9" /></svg>
              </span>
            </div>
            <div class="cell creator-cell" role="cell">
              <Avatar :name="item.job.creatorName" :src="item.job.creatorFace" :size="34" />
              <div class="creator-text"><strong :title="item.job.creatorName">{{ item.job.creatorName }}</strong><span>UID {{ item.job.uid }}</span></div>
            </div>
            <div class="cell period-cell" role="cell"><strong>{{ item.job.year }}{{ item.job.month ? ` 年 ${item.job.month} 月` : " 全年" }}</strong><span :title="item.job.root">{{ item.job.root || "未选择目录" }}</span></div>
            <div class="cell count-cell" role="cell"><strong>{{ item.summary.totalVideos }} 条投稿 · {{ item.summary.totalParts }} 个文件</strong><span>完成 {{ item.summary.doneParts }} · 复用 {{ item.summary.reusedParts }} · 失败 {{ item.summary.failedParts }}</span></div>
            <div class="cell state-cell" role="cell">
              <span class="state-label" :class="`tone-${item.job.state || 'unknown'}`" :title="item.job.blockedReason || ''"><i aria-hidden="true"></i>{{ jobStateLabel(item.job.state) }}</span>
              <span v-if="!item.job.canDelete" class="state-note">{{ item.job.blockedReason }}</span>
            </div>
            <div class="cell time-cell" role="cell"><span>{{ formatDateTime(item.job.createdAt) }}</span><small>#{{ shortId(item.job.jobId) }}</small></div>
            <div class="cell action-cell align-right" role="cell">
              <button type="button" class="view-button" @click="emit('view', item.job.jobId)">查看任务</button>
              <div v-if="!manageMode" class="row-menu-wrap">
                <button type="button" class="row-menu-button" :aria-expanded="openMenuId === item.job.jobId" :aria-label="`任务 ${item.job.creatorName} 的更多操作`" @click.stop="openMenuId = openMenuId === item.job.jobId ? null : item.job.jobId">⋯</button>
                <div v-if="openMenuId === item.job.jobId" class="row-menu" role="menu" @click.stop>
                  <button type="button" role="menuitem" :disabled="!item.job.canDelete" :title="item.job.blockedReason || ''" @click="askDeleteSingle(item)">删除记录</button>
                  <p v-if="!item.job.canDelete">{{ item.job.blockedReason }}</p>
                </div>
              </div>
            </div>
          </div>
        </div>
      </div>

      <footer v-if="props.jobs.length" class="history-foot">
        <span class="lock-summary"><svg viewBox="0 0 20 20" width="15" height="15" fill="none" stroke="currentColor" stroke-width="1.7" aria-hidden="true"><rect x="4.5" y="9" width="11" height="8" rx="2" /><path d="M7 9V6.7a3 3 0 0 1 6 0V9" /></svg>{{ protectedCount }} 条任务受保护</span>
        <span>删除记录会保留视频和 Excel 文件</span>
      </footer>
    </div>

    <Teleport to="body">
      <Transition name="modal">
        <div v-if="confirmTargets" class="delete-backdrop" @mousedown.self="closeConfirm">
          <section class="delete-dialog" role="alertdialog" aria-modal="true" aria-labelledby="delete-title" aria-describedby="delete-desc">
            <div class="delete-heading">
              <span class="delete-icon" aria-hidden="true"><svg viewBox="0 0 24 24" width="23" height="23" fill="none" stroke="currentColor" stroke-width="1.8" stroke-linecap="round" stroke-linejoin="round"><path d="M5 7h14M9 7V4h6v3M7 7l.8 12h8.4L17 7M10 10.5v5m4-5v5" /></svg></span>
              <div><h2 id="delete-title">删除这 {{ confirmTargets.length }} 条任务记录？</h2><p id="delete-desc">视频和 Excel 清单会保留。删除后无法恢复记录、重试失败项或重新生成清单。</p></div>
            </div>
            <div class="delete-list">
              <div v-for="(t, i) in confirmTargets" :key="t.job.jobId" class="delete-row">
                <span class="delete-index">{{ String(i + 1).padStart(2, "0") }}</span>
                <strong>{{ t.job.creatorName }}</strong>
                <span>{{ t.job.year }}{{ t.job.month ? ` 年 ${t.job.month} 月` : " 全年" }}</span>
                <span class="delete-state">{{ jobStateLabel(t.job.state) }}</span>
                <code>#{{ shortId(t.job.jobId) }}</code>
              </div>
            </div>
            <p v-if="confirmHasFailures" class="delete-note">所选记录含失败 / 部分完成项，删除后将失去重试入口。</p>
            <p v-if="confirmConflict" class="delete-note error">列表或任务状态已发生变化，整批不会提交。请取消后刷新列表，重新选择仍可删除的记录。</p>
            <p v-if="confirmError" class="delete-note error">{{ confirmError }}。列表已刷新，请取消后重新确认。</p>
            <div class="delete-actions">
              <button ref="cancelButton" class="cancel-button" type="button" :disabled="submittingDelete" @click="closeConfirm">取消</button>
              <button class="confirm-delete-button" type="button" :disabled="submittingDelete || confirmConflict" @click="submitDelete">{{ submittingDelete ? "正在删除…" : `删除记录（${confirmTargets.length}）` }}</button>
            </div>
          </section>
        </div>
      </Transition>
    </Teleport>
  </section>
</template>

<style scoped>
.history-view { height: 100%; min-height: 0; padding: 18px 22px 16px; }
.history-card { height: 100%; min-height: 0; display: flex; flex-direction: column; background: var(--surface); border: 1px solid var(--line); border-radius: 16px; box-shadow: var(--shadow-sm); overflow: hidden; color: var(--text); }
.history-head { display: flex; align-items: center; justify-content: space-between; gap: 16px; padding: 18px 24px 12px; flex: 0 0 auto; }
.history-title { display: flex; align-items: baseline; gap: 12px; }
.history-title h1 { margin: 0; font-size: 22px; color: var(--text-strong); font-weight: 750; letter-spacing: .2px; }
.record-count { font-size: 13px; color: var(--muted); }
.history-head-actions { display: flex; align-items: center; gap: 9px; }
.ghost-button, .manage-button { height: 34px; border: 1px solid var(--line-strong); border-radius: 8px; background: var(--surface); color: var(--muted); padding: 0 13px; display: inline-flex; align-items: center; gap: 6px; font: inherit; font-size: 13px; font-weight: 600; cursor: pointer; white-space: nowrap; }
.ghost-button:hover:not(:disabled), .manage-button:hover { border-color: var(--accent); color: var(--accent); }
.ghost-button:disabled { opacity: .55; cursor: default; }
.manage-button { min-width: 88px; justify-content: center; }
.manage-button.active { border-color: var(--accent); color: var(--accent); background: var(--accent-soft); }
.ghost-button .spinning { animation: spin .9s linear infinite; }
.filter-row { display: flex; align-items: center; gap: 9px; padding: 0 24px 13px; flex-wrap: wrap; flex: 0 0 auto; }
.search-box { flex: 1 1 230px; max-width: 360px; height: 36px; display: flex; align-items: center; gap: 7px; border: 1px solid var(--line-strong); border-radius: 8px; padding: 0 11px; color: var(--muted); background: var(--surface); }
.search-box:focus-within { border-color: var(--accent); box-shadow: var(--focus-ring); }
.search-box input { flex: 1; min-width: 0; border: 0; outline: 0; background: transparent; color: var(--text); font: inherit; font-size: 13px; height: 32px; }
.filter-row select { height: 36px; padding: 0 8px; border: 1px solid var(--line-strong); border-radius: 8px; background: var(--surface); color: var(--text); font: inherit; font-size: 13px; max-width: 145px; }
.sort-note { margin-left: auto; padding-right: 2px; color: var(--muted-soft); font-size: 12px; white-space: nowrap; }
.manage-bar { display: flex; align-items: center; gap: 14px; min-height: 51px; margin: 0 24px 12px; padding: 8px 12px 8px 16px; border: 1px solid var(--accent-border, #bfd5ed); border-radius: 10px; background: var(--accent-soft); color: var(--accent); flex: 0 0 auto; flex-wrap: wrap; }
.manage-count { font-size: 14px; min-width: 80px; }
.manage-count strong { font-weight: 700; }
.inline-link { border: 0; background: transparent; color: var(--accent); font: inherit; font-size: 12.5px; padding: 3px 0; cursor: pointer; white-space: nowrap; }
.inline-link:hover:not(:disabled) { text-decoration: underline; text-underline-offset: 2px; }
.inline-link:disabled { opacity: .42; cursor: default; }
.manage-tail { margin-left: auto; display: flex; align-items: center; gap: 10px; }
.inline-link.with-icon { display: inline-flex; align-items: center; gap: 5px; color: var(--text); font-weight: 600; padding-right: 8px; }
.danger-button, .confirm-delete-button { border: 1px solid var(--danger); border-radius: 8px; background: var(--danger); color: var(--on-danger, #fff); height: 34px; padding: 0 13px; display: inline-flex; align-items: center; gap: 6px; font: inherit; font-size: 13px; font-weight: 650; cursor: pointer; white-space: nowrap; }
.danger-button { background: var(--danger-soft); color: var(--danger); }
.danger-button:hover:not(:disabled), .confirm-delete-button:hover:not(:disabled) { filter: brightness(.96); }
.danger-button:disabled, .confirm-delete-button:disabled { opacity: .42; cursor: default; }
.history-table-wrap { flex: 1 1 auto; min-height: 0; overflow: auto; border-top: 1px solid var(--line); outline: 0; }
.history-table-wrap:focus-visible { box-shadow: inset 0 0 0 2px var(--accent-border, #bfd5ed); }
.history-table { min-width: 0; }
.history-row { display: grid; grid-template-columns: minmax(110px, 1.3fr) minmax(78px, 0.9fr) minmax(108px, 1.1fr) minmax(130px, 1.3fr) 108px 104px; gap: 10px; align-items: center; padding: 12px 18px; border-bottom: 1px solid var(--line-soft); }
.history-row:has(.check-cell) { grid-template-columns: 24px minmax(110px, 1.3fr) minmax(78px, 0.9fr) minmax(108px, 1.1fr) minmax(130px, 1.3fr) 108px 104px; }
.history-header { grid-template-columns: minmax(110px, 1.3fr) minmax(78px, 0.9fr) minmax(108px, 1.1fr) minmax(130px, 1.3fr) 108px 104px; background: var(--table-head); color: var(--muted); font-size: 12.5px; font-weight: 650; padding-top: 10px; padding-bottom: 10px; border-bottom: 1px solid var(--line); position: sticky; top: 0; z-index: 2; }
.history-header:has(.check-cell) { grid-template-columns: 24px minmax(110px, 1.3fr) minmax(78px, 0.9fr) minmax(108px, 1.1fr) minmax(130px, 1.3fr) 108px 104px; }
.history-row:not(.history-header):hover { background: var(--row-hover); }
.history-row.current { background: var(--accent-soft); box-shadow: inset 3px 0 0 var(--accent); }
.history-row.selected { background: var(--selected-bg); }
.history-row.locked { opacity: .86; }
.check-cell { display: flex; align-items: center; justify-content: center; min-width: 0; }
.check-wrap { display: inline-flex; align-items: center; justify-content: center; width: 22px; height: 24px; }
.row-check { width: 16px; height: 16px; margin: 0; accent-color: var(--accent); cursor: pointer; }
.row-check:disabled { cursor: default; opacity: .5; }
.lock-wrap { display: inline-flex; align-items: center; justify-content: center; width: 20px; height: 24px; color: var(--muted-soft); cursor: help; border-radius: 5px; }
.lock-wrap:hover, .lock-wrap:focus-visible { color: var(--muted); outline: 2px solid var(--accent-border, #bfd5ed); }
.align-right { text-align: right; }
.cell { min-width: 0; font-size: 13px; color: var(--muted); }
.cell strong { display: block; color: var(--text-strong); font-size: 13.5px; font-weight: 650; overflow: hidden; text-overflow: ellipsis; white-space: nowrap; }
.cell span { display: block; overflow: hidden; text-overflow: ellipsis; white-space: nowrap; }
.cell small { display: block; margin-top: 3px; font-size: 11px; color: var(--muted-soft); letter-spacing: .3px; font-variant-numeric: tabular-nums; }
.creator-cell { display: flex; align-items: center; gap: 9px; }
.creator-text { min-width: 0; }
.creator-text span { color: var(--muted); font-size: 12px; margin-top: 1px; }
.period-cell span { margin-top: 2px; font-size: 12px; color: var(--muted-soft); }
.count-cell span { margin-top: 2px; font-size: 12px; color: var(--muted-soft); }
.state-cell { display: flex; flex-direction: column; gap: 3px; align-items: flex-start; }
.state-label { display: inline-flex !important; align-items: center; gap: 6px; font-size: 13px; font-weight: 650; color: var(--muted); white-space: nowrap; }
.state-label i { width: 7px; height: 7px; border-radius: 50%; background: currentColor; flex: 0 0 auto; }
.state-label.tone-ok { color: var(--ok); }
.state-label.tone-busy { color: var(--accent); }
.state-label.tone-warn { color: var(--warn); }
.state-label.tone-bad { color: var(--danger); }
.state-label.tone-neutral { color: var(--muted-soft); }
.state-note { display: block !important; max-width: 190px; font-size: 11px; line-height: 1.4; color: var(--muted-soft); white-space: normal !important; overflow: visible !important; text-overflow: clip !important; }
.time-cell { font-variant-numeric: tabular-nums; white-space: nowrap; font-size: 12.5px; color: var(--muted); }
.action-cell { display: flex; justify-content: flex-end; align-items: center; gap: 2px; position: relative; }
.view-button { border: 0; border-radius: 7px; background: transparent; color: var(--accent); padding: 5px 5px; font: inherit; font-size: 12.5px; font-weight: 600; cursor: pointer; white-space: nowrap; }
.view-button:hover { background: var(--accent-soft); }
.row-menu-wrap { position: relative; }
.row-menu-button { width: 24px; height: 27px; border: 0; border-radius: 7px; background: transparent; color: var(--muted-soft); font-size: 19px; line-height: 1; cursor: pointer; padding: 0 0 5px; }
.row-menu-button:hover, .row-menu-button[aria-expanded="true"] { background: var(--accent-soft); color: var(--accent); }
.row-menu { position: absolute; right: 0; top: 31px; z-index: 10; min-width: 205px; padding: 6px; border: 1px solid var(--line-strong); border-radius: 10px; background: var(--surface); box-shadow: 0 12px 30px rgba(17, 42, 75, .18); }
.row-menu button { width: 100%; border: 0; border-radius: 7px; background: transparent; color: var(--danger); font: inherit; font-size: 13px; text-align: left; padding: 7px 9px; cursor: pointer; }
.row-menu button:hover:not(:disabled) { background: var(--danger-soft); }
.row-menu button:disabled { opacity: .45; cursor: default; }
.row-menu p { margin: 3px 8px 6px; font-size: 11.5px; line-height: 1.55; color: var(--muted-soft); white-space: normal; }
.history-empty { flex: 1; min-height: 280px; display: flex; flex-direction: column; align-items: center; justify-content: center; text-align: center; padding: 26px; }
.compact-empty { min-height: 220px; }
.empty-emblem { margin-bottom: 4px; }
.history-empty h2 { margin: 10px 0 0; font-size: 17px; color: var(--text-strong); font-weight: 650; }
.history-empty p { margin: 7px 0 16px; font-size: 13px; line-height: 1.8; color: var(--muted-soft); }
.go-button { height: 38px; padding: 0 20px; border: 0; border-radius: 9px; background: var(--accent); color: #fff; font: inherit; font-size: 14px; font-weight: 650; cursor: pointer; box-shadow: var(--button-shadow); }
.go-button:hover { filter: brightness(.93); }
.history-foot { min-height: 44px; flex: 0 0 auto; display: flex; align-items: center; justify-content: space-between; gap: 12px; padding: 8px 24px; border-top: 1px solid var(--line); color: var(--muted-soft); font-size: 12px; }
.lock-summary { display: inline-flex; align-items: center; gap: 6px; }
.delete-backdrop { position: fixed; inset: 0; z-index: 120; background: rgba(12, 25, 43, .48); backdrop-filter: blur(3px); display: flex; align-items: center; justify-content: center; padding: 24px; }
.delete-dialog { width: min(760px, 100%); max-height: min(620px, calc(100vh - 48px)); display: flex; flex-direction: column; background: var(--surface); color: var(--text); border: 1px solid var(--line); border-radius: 17px; box-shadow: 0 28px 70px rgba(10, 25, 50, .30); padding: 24px 24px 20px; }
.delete-heading { display: flex; gap: 14px; align-items: flex-start; flex: 0 0 auto; }
.delete-icon { width: 42px; height: 42px; border-radius: 50%; display: inline-flex; align-items: center; justify-content: center; background: var(--danger-soft); color: var(--danger); flex: 0 0 auto; }
.delete-heading h2 { margin: 1px 0 5px; font-size: 21px; color: var(--text-strong); letter-spacing: .1px; }
.delete-heading p { margin: 0; font-size: 13px; line-height: 1.65; color: var(--muted); }
.delete-list { margin: 16px 0 10px; border: 1px solid var(--line); border-radius: 10px; background: var(--table-head); overflow-y: auto; max-height: 260px; flex: 0 1 auto; }
.delete-row { display: grid; grid-template-columns: 27px minmax(100px, 1.3fr) minmax(100px, 1fr) 110px 90px; gap: 10px; align-items: center; min-height: 44px; padding: 7px 13px; border-bottom: 1px solid var(--line-soft); font-size: 13px; }
.delete-row:last-child { border-bottom: 0; }
.delete-row strong { color: var(--text-strong); font-weight: 650; overflow: hidden; text-overflow: ellipsis; white-space: nowrap; }
.delete-row span { color: var(--muted); overflow: hidden; text-overflow: ellipsis; white-space: nowrap; }
.delete-row .delete-index { color: var(--muted-soft); font-size: 11px; font-variant-numeric: tabular-nums; }
.delete-row .delete-state { color: var(--muted); }
.delete-row code { color: var(--muted-soft); font-size: 12px; text-align: right; }
.delete-note { margin: 8px 0 0; font-size: 12.5px; line-height: 1.6; color: var(--warn); }
.delete-note.error { color: var(--danger); }
.delete-actions { display: flex; justify-content: flex-end; gap: 10px; margin-top: 16px; flex: 0 0 auto; }
.cancel-button { min-width: 112px; height: 40px; border: 1px solid var(--line-strong); border-radius: 8px; background: var(--surface); color: var(--text); font: inherit; font-size: 14px; font-weight: 650; cursor: pointer; }
.cancel-button:focus-visible { outline: 2px solid var(--accent); outline-offset: 2px; }
.confirm-delete-button { height: 40px; min-width: 148px; justify-content: center; }
.modal-enter-active, .modal-leave-active { transition: opacity .15s ease; }
.modal-enter-from, .modal-leave-to { opacity: 0; }
@keyframes spin { to { transform: rotate(360deg); } }
@media (prefers-reduced-motion: reduce) { .ghost-button .spinning { animation-duration: 2.5s; } .modal-enter-active, .modal-leave-active { transition: none; } }
@media (max-width: 1160px) {
  .history-view { padding-left: 14px; padding-right: 14px; }
  .history-row, .history-header { gap: 8px; padding-left: 14px; padding-right: 14px; }
  .sort-note { display: none; }
  .manage-tail { gap: 6px; }
}
</style>
