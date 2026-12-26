<script setup lang="ts">
import { computed, onBeforeUnmount, onMounted, ref } from "vue";
import type { UnlistenFn } from "@tauri-apps/api/event";
import TopBar from "./components/TopBar.vue";
import BatchView from "./components/BatchView.vue";
import HistoryView from "./components/HistoryView.vue";
import SettingsDialog from "./components/SettingsDialog.vue";
import ToastStack from "./components/ToastStack.vue";
import { api, errText, isTauri, onJobUpdated, onScanProgress } from "./api";
import type {
  Creator,
  Job,
  JobOverview,
  JobSnapshot,
  ScanProgress,
  ToastMessage,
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
const scanProgress = ref<ScanProgress | null>(null);
const busyAction = ref<string | null>(null);
const busyJobId = ref<string | null>(null);
const toasts = ref<ToastMessage[]>([]);
const minQuality = ref(0);
const upgradeExisting = ref(false);
const QUALITY_SETTINGS_KEY = "bili-archive-quality-settings";

const yearOptions = computed(() => {
  const top = Math.max(new Date().getFullYear(), year.value);
  const years: number[] = [];
  for (let y = top; y >= 2009; y -= 1) years.push(y);
  return years;
});

let toastSeq = 0;
let scanTick = 0;
let unlistenJob: UnlistenFn | null = null;
let unlistenScan: UnlistenFn | null = null;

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
  selectedCreator.value = value;
  clearJobForEdit();
}
function onYearUpdate(value: number) {
  if (scanning.value || job.value?.job.state === "running") return;
  year.value = value;
  clearJobForEdit();
}
function onMonthUpdate(value: number | null) {
  if (scanning.value || job.value?.job.state === "running") return;
  month.value = value;
  clearJobForEdit();
}
function onRootUpdate(value: string) {
  if (scanning.value || job.value?.job.state === "running") return;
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
  scanning.value = true;
  scanProgress.value = {
    scanId: "",
    stage: "creator",
    message: "确认 UP 主账号…",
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
    const snap = await api.scanCreator(uid, year.value, month.value ?? null, root.value.trim());
    if (scanning.value && activeScan === scanTick) {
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
    pushToast("error", errText(e), 14000);
  } finally {
    if (activeScan === scanTick) {
      scanning.value = false;
      scanProgress.value = null;
    }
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
    unlistenScan = await onScanProgress((p) => {
      if (scanning.value) scanProgress.value = p;
    });
  } catch (e) {
    pushToast("error", `无法订阅任务进度：${errText(e)}`);
  }
  await refreshJobs(true);
});

onBeforeUnmount(() => {
  unlistenJob?.();
  unlistenScan?.();
});
</script>

<template>
  <div class="app-shell">
    <TopBar :active-tab="activeTab" @select-tab="activeTab = $event" @open-settings="openSettings" />
    <main class="main-area">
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
        @update:creator="onCreatorUpdate"
        @update:year="onYearUpdate"
        @update:month="onMonthUpdate"
        @update:root="onRootUpdate"
        @scan="startScan"
        @rescan="startScan"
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
      />
    </main>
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
