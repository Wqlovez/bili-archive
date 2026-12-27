<script setup lang="ts">
import { computed, onBeforeUnmount, onMounted, ref } from "vue";
import type { UnlistenFn } from "@tauri-apps/api/event";
import TopBar from "./components/TopBar.vue";
import BatchView from "./components/BatchView.vue";
import HistoryView from "./components/HistoryView.vue";
import SettingsDialog from "./components/SettingsDialog.vue";
import ToastStack from "./components/ToastStack.vue";
import { api, errText, isTauri, onJobUpdated, onScanPreview, onScanProgress } from "./api";
import { formatDateTime } from "./format";
import type {
  Creator,
  Job,
  JobOverview,
  JobSnapshot,
  ScanPreviewEvent,
  ScanPreviewRow,
  ScanProgress,
  ToastMessage,
  VideoView,
} from "./types";

const activeTab = ref<"batch" | "history">("batch");
const settingsOpen = ref(false);
const jobs = ref<JobOverview[]>([]);
const jobsLoading = ref(false);
const job = ref<JobSnapshot | null>(null);
const selectedCreator = ref<Creator | null>(null);
const current = new Date();
const year = ref(current.getFullYear());
const month = ref<number | null>(current.getMonth() + 1);
const root = ref("");
const scanning = ref(false);
const cancellingScan = ref(false);
const scanProgress = ref<ScanProgress | null>(null);
const busyAction = ref<string | null>(null);
const busyJobId = ref<string | null>(null);
const toasts = ref<ToastMessage[]>([]);
const minQuality = ref(0);
const upgradeExisting = ref(false);
const QUALITY_SETTINGS_KEY = "bili-archive-quality-settings";
const scanPreviewRows = ref<ScanPreviewRow[]>([]);
const scanPreviewInterrupted = ref(false);
const activeScanId = ref("");
let lastPreviewSeq = 0;
type ThemeMode = "auto" | "light" | "dark";
const THEME_KEY = "framedock-theme";
const themeMode = ref<ThemeMode>("auto");
const recentRoots = computed(() => {
  const roots: string[] = [];
  for (const overview of jobs.value) {
    const root = overview.job.root;
    if (root && !roots.includes(root)) roots.push(root);
  }
  return roots.slice(0, 3);
});

function resolvedTheme(): "light" | "dark" {
  if (themeMode.value === "light" || themeMode.value === "dark") return themeMode.value;
  return typeof window !== "undefined" && window.matchMedia("(prefers-color-scheme: dark)").matches ? "dark" : "light";
}

function applyTheme() {
  const theme = resolvedTheme();
  document.documentElement.dataset.theme = theme;
  document.documentElement.style.colorScheme = theme;
}

function onThemeChange(mode: ThemeMode) {
  themeMode.value = mode;
  try { localStorage.setItem(THEME_KEY, mode); } catch { /* local only */ }
  applyTheme();
}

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

const yearOptions = computed(() => {
  const top = Math.max(new Date().getFullYear(), year.value);
  const years: number[] = [];
  for (let y = top; y >= 2009; y -= 1) years.push(y);
  return years;
});

const PREVIEW_PRIORITY: Record<ScanPreviewRow["state"], number> = { pending: 0, cached: 1, confirmed: 2, removed: 99 };

function applyPreviewEvent(event: ScanPreviewEvent) {
  if (!scanning.value || event.scanId !== activeScanId.value || event.seq <= lastPreviewSeq) return;
  lastPreviewSeq = event.seq;
  const rows = scanPreviewRows.value.slice();
  for (const row of event.rows) {
    const index = rows.findIndex((old) => old.bvid === row.bvid);
    if (row.state === "removed") {
      if (index >= 0) rows.splice(index, 1);
      continue;
    }
    if (index < 0) {
      rows.push(row);
    } else if (PREVIEW_PRIORITY[row.state] >= PREVIEW_PRIORITY[rows[index].state]) {
      rows[index] = row;
    }
  }
  rows.sort((a, b) => {
    const pa = a.pubdate > 0 ? a.pubdate : Number.MAX_SAFE_INTEGER;
    const pb = b.pubdate > 0 ? b.pubdate : Number.MAX_SAFE_INTEGER;
    return pa - pb || a.bvid.localeCompare(b.bvid);
  });
  scanPreviewRows.value = rows;
}

const scanPreviewVideos = computed<VideoView[]>(() => scanPreviewRows.value.map((row) => {
  const when = row.pubdate > 0 ? formatDateTime(row.pubdate) : "";
  const verifiedWhen = row.verifiedAt ? formatDateTime(row.verifiedAt) : "";
  let statusLabel = "待核实";
  let explanation = row.pubdate > 0
    ? "来自列表的待核实候选，列表日期仅作初步定位，后台会以详情原始发布时间为准。"
    : "列表日期缺失，待后台核实原始发布时间与分 P。";
  if (row.state === "cached") {
    statusLabel = row.stale ? "缓存预览（待刷新）" : "缓存预览 · 待核实";
    explanation = `本地缓存预览：上次核实于 ${verifiedWhen || "未知时间"}。${row.stale ? "已超过 24 小时，待刷新。" : ""}后台仍会重新核实，不计入本轮已确认数。`;
  } else if (row.state === "confirmed") {
    statusLabel = "已确认入选";
    explanation = `本轮详情已核实：本人发布、原始发布时间在所选范围内${verifiedWhen ? `（核实于 ${verifiedWhen}）` : ""}。`;
  } else if (row.reason) {
    explanation = row.reason;
  }
  return {
    bvid: row.bvid,
    title: row.title || row.bvid,
    pubdate: row.pubdate,
    dateText: when ? when.slice(0, 10) : "待核实",
    datetimeText: when || "待核实",
    pageUrl: row.pageUrl,
    partCount: row.partCount,
    parseError: null,
    state: row.state === "confirmed" ? "preview-confirmed" : "preview",
    statusLabel,
    progress: 0,
    completedParts: 0,
    failedParts: 0,
    restrictedParts: 0,
    explanation,
    parts: [],
    preview: { state: row.state, verifiedAt: row.verifiedAt, stale: row.stale, reason: row.reason },
  } as VideoView;
}));
const scanPreviewConfirmed = computed(() => scanPreviewRows.value.filter((row) => row.state === "confirmed").length);

function clearScanPreview() {
  scanPreviewRows.value = [];
  scanPreviewInterrupted.value = false;
  lastPreviewSeq = 0;
  activeScanId.value = "";
}

let toastSeq = 0;
let scanTick = 0;
let unlistenJob: UnlistenFn | null = null;
let unlistenScan: UnlistenFn | null = null;
let unlistenPreview: UnlistenFn | null = null;
let themeMedia: MediaQueryList | null = null;
let onThemeMediaChange: (() => void) | null = null;

function pushToast(kind: ToastMessage["kind"], text: string, ms?: number) {
  const id = ++toastSeq;
  toasts.value = [...toasts.value, { id, kind, text }].slice(-4);
  const lifetime = ms ?? (kind === "error" ? 9500 : kind === "warning" ? 7000 : 5000);
  if (lifetime > 0) window.setTimeout(() => dismissToast(id), lifetime);
}

function dismissToast(id: number) {
  toasts.value = toasts.value.filter((t) => t.id !== id);
}

function notify(payload: { kind: ToastMessage["kind"]; text: string }) {
  pushToast(payload.kind, payload.text);
}

function creatorFromJob(j: Job): Creator {
  return {
    mid: j.uid,
    name: j.creatorName,
    avatar: j.creatorFace,
    sign: "",
    official: "",
  };
}

function overviewFromSnapshot(snap: JobSnapshot): JobOverview {
  return { job: snap.job, summary: snap.summary };
}

function upsertOverview(snap: JobSnapshot) {
  const overview = overviewFromSnapshot(snap);
  const existing = jobs.value.findIndex((o) => o.job.jobId === snap.job.jobId);
  if (existing >= 0) {
    const copy = jobs.value.slice();
    copy.splice(existing, 1, overview);
    jobs.value = copy;
  } else {
    jobs.value = [overview, ...jobs.value].sort((a, b) => b.job.createdAt - a.job.createdAt);
  }
}

function applySnapshot(snap: JobSnapshot, syncForm: boolean) {
  job.value = snap;
  upsertOverview(snap);
  if (syncForm) {
    selectedCreator.value = creatorFromJob(snap.job);
    year.value = snap.job.year;
    month.value = snap.job.month;
    root.value = snap.job.root;
  }
}

function settleBusy(jobId: string, state: string) {
  if (busyJobId.value !== jobId) return;
  const action = busyAction.value;
  let settled = false;
  if (action === "pause" && state !== "running") settled = true;
  if (action === "cancel" && !["running", "paused", "waiting_resume"].includes(state)) settled = true;
  if (action === "resume" && state === "running") settled = true;
  if (action === "retry-failed" && state === "running") settled = true;
  if (settled) {
    busyAction.value = null;
    busyJobId.value = null;
  }
}

function onJobEvent(snap: JobSnapshot) {
  upsertOverview(snap);
  if (job.value && job.value.job.jobId === snap.job.jobId) {
    job.value = snap;
  }
  settleBusy(snap.job.jobId, snap.job.state);
}

async function refreshJobs(autoOpen = false) {
  if (!isTauri()) return;
  jobsLoading.value = true;
  try {
    jobs.value = await api.listJobs();
    if (autoOpen && !job.value) {
      const interrupted = jobs.value.find((o) => o.job.state === "waiting_resume");
      if (interrupted) {
        await viewJob(interrupted.job.jobId, false);
        pushToast("info", "已恢复上次中断的任务，下载断点仍保留。确认后点击「继续下载」即可。", 8000);
      }
    }
  } catch (e) {
    if (!autoOpen) pushToast("error", `读取任务记录失败：${errText(e)}`);
  } finally {
    jobsLoading.value = false;
  }
}

async function viewJob(jobId: string, switchTab = true) {
  if (scanning.value) {
    pushToast("info", "正在扫描投稿，请等待这次扫描完成后再切换任务。");
    return;
  }
  try {
    const snap = await api.getJobSnapshot(jobId);
    busyAction.value = null;
    busyJobId.value = null;
    clearScanPreview();
    applySnapshot(snap, true);
    if (switchTab) activeTab.value = "batch";
  } catch (e) {
    pushToast("error", `无法打开任务：${errText(e)}`);
  }
}

function clearJobForEdit() {
  if (!job.value) return;
  if (scanning.value || job.value.job.state === "running") return;
  job.value = null;
  busyAction.value = null;
  busyJobId.value = null;
}

function onCreatorUpdate(value: Creator | null) {
  if (scanning.value || job.value?.job.state === "running") return;
  clearScanPreview();
  selectedCreator.value = value;
  clearJobForEdit();
}
function onYearUpdate(value: number) {
  if (scanning.value || job.value?.job.state === "running") return;
  clearScanPreview();
  year.value = value;
  clearJobForEdit();
}
function onMonthUpdate(value: number | null) {
  if (scanning.value || job.value?.job.state === "running") return;
  clearScanPreview();
  month.value = value;
  clearJobForEdit();
}
function onRootUpdate(value: string) {
  if (scanning.value || job.value?.job.state === "running") return;
  clearScanPreview();
  root.value = value;
  clearJobForEdit();
}

async function startScan() {
  if (scanning.value) return;
  if (!isTauri()) {
    pushToast("info", "当前是浏览器预览；请启动 Tauri 桌面应用来扫描真实投稿。");
    return;
  }
  if (!selectedCreator.value) {
    pushToast("warning", "请先搜索并手动确认一个 UP 主。");
    return;
  }
  if (!root.value.trim()) {
    pushToast("warning", "请选择或输入一个保存文件夹。");
    return;
  }
  const uid = selectedCreator.value.mid;
  const scanId = typeof crypto !== "undefined" && "randomUUID" in crypto
    ? crypto.randomUUID()
    : `${Date.now()}-${Math.random().toString(16).slice(2)}`;
  clearScanPreview();
  activeScanId.value = scanId;
  cancellingScan.value = false;
  scanning.value = true;
  scanProgress.value = {
    scanId,
    stage: "creator",
    message: "读取本地缓存预览并确认账号…",
    pagesScanned: 0,
    reportedTotal: 0,
    rawCount: 0,
    verified: 0,
    toVerify: 0,
    included: 0,
  };
  job.value = null;
  busyAction.value = null;
  busyJobId.value = null;
  const activeScan = ++scanTick;
  try {
    const snap = await api.scanCreator(scanId, uid, year.value, month.value ?? null, root.value.trim());
    if (scanning.value && activeScan === scanTick) {
      scanPreviewRows.value = [];
      scanPreviewInterrupted.value = false;
      applySnapshot(snap, true);
      if (snap.job.state === "incomplete") {
        pushToast("warning", "扫描已完成，但清单不完整；自动下载已锁定，请稍后重新扫描。", 10000);
      } else {
        pushToast(
          "success",
          snap.videos.length === 0
            ? "扫描完整：本期 0 条投稿，仍可生成空清单。"
            : `已核实 ${snap.videos.length} 条投稿，共 ${snap.summary.totalParts} 个文件，等待生成清单。`,
        );
      }
    }
  } catch (e) {
    const message = errText(e);
    if (message.includes("SCAN_CANCELLED")) {
      if (scanning.value && activeScan === scanTick) {
        scanPreviewInterrupted.value = scanPreviewRows.value.length > 0;
      }
      pushToast("info", "已取消扫描。保留当前候选预览，不会生成正式清单。", 7000);
    } else {
      if (scanning.value && activeScan === scanTick) {
        scanPreviewInterrupted.value = scanPreviewRows.value.length > 0;
      }
      pushToast("error", message, 14000);
    }
  } finally {
    if (activeScan === scanTick) {
      scanning.value = false;
      cancellingScan.value = false;
      scanProgress.value = null;
    }
  }
}

async function cancelScan() {
  if (!scanning.value || !activeScanId.value || cancellingScan.value) return;
  cancellingScan.value = true;
  try {
    await api.cancelScan(activeScanId.value);
    pushToast("info", "正在取消扫描，等待当前请求收尾…", 5000);
  } catch (e) {
    cancellingScan.value = false;
    if (scanning.value) pushToast("error", `无法取消扫描：${errText(e)}`, 9000);
  }
}

async function reloadSnapshot(jobId: string) {
  try {
    const snap = await api.getJobSnapshot(jobId);
    upsertOverview(snap);
    if (job.value && job.value.job.jobId === jobId) job.value = snap;
    settleBusy(jobId, snap.job.state);
  } catch {
    // A disappearing snapshot should not hide the original action error.
  }
}

async function handleAction(id: string) {
  const snap = job.value;
  if (!snap) return;
  if (id === "rescan") {
    await startScan();
    return;
  }
  if (busyAction.value) return;
  const jobId = snap.job.jobId;
  busyJobId.value = jobId;
  if (id === "start" || id === "export") {
    busyAction.value = id;
    try {
      const updated = await api.startJob(jobId, id === "start" ? "download" : "export_only", {
        minQuality: minQuality.value,
        upgradeExisting: upgradeExisting.value,
      });
      applySnapshot(updated, false);
      if (id === "export") pushToast("success", "Excel 清单已导出到所选目录。");
    } catch (e) {
      pushToast("error", errText(e), 14000);
      await reloadSnapshot(jobId);
    } finally {
      if (busyJobId.value === jobId) {
        busyAction.value = null;
        busyJobId.value = null;
      }
    }
    return;
  }
  if (id === "pause" || id === "cancel" || id === "resume" || id === "retry-failed") {
    busyAction.value = id;
    try {
      if (id === "pause") await api.pauseJob(jobId);
      else if (id === "cancel") await api.cancelJob(jobId);
      else if (id === "resume") await api.resumeJob(jobId);
      else await api.retryFailedJob(jobId);
      await reloadSnapshot(jobId);
    } catch (e) {
      pushToast("error", errText(e), 12000);
      busyAction.value = null;
      busyJobId.value = null;
      await reloadSnapshot(jobId);
    }
    return;
  }
  if (id === "sync") {
    busyAction.value = "sync";
    try {
      const updated = await api.syncManifest(jobId);
      applySnapshot(updated, false);
      pushToast("success", "Excel 清单已更新并通过校验。");
    } catch (e) {
      pushToast("error", errText(e), 12000);
      await reloadSnapshot(jobId);
    } finally {
      if (busyJobId.value === jobId) {
        busyAction.value = null;
        busyJobId.value = null;
      }
    }
    return;
  }
  busyAction.value = null;
  busyJobId.value = null;
}

function openSettings() {
  settingsOpen.value = true;
}

async function onJobsDeleted(deletedIds: string[]) {
  if (job.value && deletedIds.includes(job.value.job.jobId)) {
    clearScanPreview();
    job.value = null;
    busyAction.value = null;
    busyJobId.value = null;
  }
  await refreshJobs(false);
}

function onQualitySettings(payload: { minQuality: number; upgradeExisting: boolean }) {
  minQuality.value = payload.minQuality;
  upgradeExisting.value = payload.upgradeExisting;
  try {
    localStorage.setItem(QUALITY_SETTINGS_KEY, JSON.stringify(payload));
  } catch {
    // Private storage failures just mean the policy is not remembered.
  }
}

function goBatch() {
  activeTab.value = "batch";
}

onMounted(async () => {
  try {
    const savedTheme = localStorage.getItem(THEME_KEY);
    if (savedTheme === "auto" || savedTheme === "light" || savedTheme === "dark") themeMode.value = savedTheme;
  } catch { /* local only */ }
  applyTheme();
  themeMedia = window.matchMedia("(prefers-color-scheme: dark)");
  onThemeMediaChange = () => { if (themeMode.value === "auto") applyTheme(); };
  themeMedia.addEventListener("change", onThemeMediaChange);
  try {
    const saved = JSON.parse(localStorage.getItem(QUALITY_SETTINGS_KEY) || "null");
    if (saved && [0, 720, 1080, 2160].includes(Number(saved.minQuality))) {
      minQuality.value = Number(saved.minQuality);
      upgradeExisting.value = Boolean(saved.upgradeExisting);
    }
  } catch {
    // Ignore malformed local settings and start from defaults.
  }
  if (!isTauri()) return;
  try {
    unlistenJob = await onJobUpdated(onJobEvent);
    unlistenPreview = await onScanPreview(applyPreviewEvent);
    unlistenScan = await onScanProgress((p) => {
      if (scanning.value && p.scanId === activeScanId.value) scanProgress.value = p;
    });
  } catch (e) {
    pushToast("error", `无法订阅任务进度：${errText(e)}`);
  }
  await refreshJobs(true);
});

onBeforeUnmount(() => {
  unlistenJob?.();
  unlistenScan?.();
  unlistenPreview?.();
  if (themeMedia && onThemeMediaChange) themeMedia.removeEventListener("change", onThemeMediaChange);
});
</script>

<template>
  <div class="app-shell">
    <TopBar
      :active-tab="activeTab"
      :theme="themeMode"
      :recent-roots="recentRoots"
      @select-tab="activeTab = $event"
      @open-settings="openSettings"
      @set-theme="onThemeChange"
    />
    <main class="main-area" data-tauri-drag-region>
      <BatchView
        v-show="activeTab === 'batch'"
        :creator="selectedCreator"
        :year="year"
        :month="month"
        :root="root"
        :job="job"
        :scanning="scanning"
        :scan-progress="scanProgress"
        :busy-action="busyAction"
        :year-options="yearOptions"
        :min-quality="minQuality"
        :upgrade-existing="upgradeExisting"
        :scan-preview-videos="scanPreviewVideos"
        :scan-preview-confirmed="scanPreviewConfirmed"
        :scan-preview-interrupted="scanPreviewInterrupted"
        :cancelling-scan="cancellingScan"
        @update:creator="onCreatorUpdate"
        @update:year="onYearUpdate"
        @update:month="onMonthUpdate"
        @update:root="onRootUpdate"
        @scan="startScan"
        @rescan="startScan"
        @cancel-scan="cancelScan"
        @action="handleAction"
        @notify="notify"
      />
      <HistoryView
        v-if="activeTab === 'history'"
        :jobs="jobs"
        :active-job-id="job?.job.jobId ?? null"
        :loading="jobsLoading"
        @view="viewJob"
        @refresh="refreshJobs(false)"
        @go-batch="goBatch"
        @deleted="onJobsDeleted"
        @notify="notify"
      />
    </main>
    <div class="window-dock" @dblclick.stop>
      <button type="button" class="window-dock-button" aria-label="最小化窗口" title="最小化" @click="windowAction('minimize')">
        <svg viewBox="0 0 16 16" width="13" height="13" aria-hidden="true"><path d="M3 8h10" fill="none" stroke="currentColor" stroke-width="1.3" stroke-linecap="round" /></svg>
      </button>
      <button type="button" class="window-dock-button" aria-label="最大化或还原窗口" title="最大化 / 还原" @click="windowAction('toggleMaximize')">
        <svg viewBox="0 0 16 16" width="13" height="13" aria-hidden="true"><rect x="3.5" y="3.5" width="9" height="9" rx="1" fill="none" stroke="currentColor" stroke-width="1.25" /></svg>
      </button>
      <button type="button" class="window-dock-button close" aria-label="关闭窗口" title="关闭" @click="windowAction('close')">
        <svg viewBox="0 0 16 16" width="14" height="14" aria-hidden="true"><path d="m4 4 8 8m0-8-8 8" fill="none" stroke="currentColor" stroke-width="1.35" stroke-linecap="round" /></svg>
      </button>
    </div>
    <SettingsDialog
      :open="settingsOpen"
      :min-quality="minQuality"
      :upgrade-existing="upgradeExisting"
      @close="settingsOpen = false"
      @notify="notify"
      @quality-change="onQualitySettings"
    />
    <ToastStack :toasts="toasts" @dismiss="dismissToast" />
  </div>
</template>
