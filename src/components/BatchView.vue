<script setup lang="ts">
import { computed } from "vue";
import Avatar from "./Avatar.vue";
import CreatorPicker from "./CreatorPicker.vue";
import VideoTable from "./VideoTable.vue";
import { chooseDirectory, errText, openLocalPath } from "../api";
import {
  formatBytes,
  formatDuration,
  formatSpeed,
  headlineForJob,
  summaryLine,
  summaryProgressText,
} from "../format";
import type { Creator, JobSnapshot, ScanProgress, VideoView } from "../types";

const props = defineProps<{
  creator: Creator | null;
  year: number;
  month: number | null;
  root: string;
  job: JobSnapshot | null;
  scanning: boolean;
  scanProgress: ScanProgress | null;
  busyAction: string | null;
  yearOptions: number[];
  minQuality: number;
  upgradeExisting: boolean;
  scanPreviewVideos: VideoView[];
  scanPreviewConfirmed: number;
  scanPreviewInterrupted: boolean;
  cancellingScan: boolean;
}>();
const emit = defineEmits<{
  (e: "update:creator", value: Creator | null): void;
  (e: "update:year", value: number): void;
  (e: "update:month", value: number | null): void;
  (e: "update:root", value: string): void;
  (e: "scan"): void;
  (e: "rescan"): void;
  (e: "action", id: string): void;
  (e: "cancel-scan"): void;
  (e: "notify", payload: { kind: "error" | "success" | "info" | "warning"; text: string }): void;
}>();

type FooterAction = { id: string; label: string; variant: "primary" | "secondary" };
const footerActions = computed<FooterAction[]>(() => {
  const snap = props.job;
  if (!snap) return [];
  const { job, summary } = snap;
  const state = job.state;
  if (state === "preview") {
    const label = summary.totalParts === 0 ? "生成空清单" : "生成清单并下载";
    return [
      { id: "export", label: "仅导出清单", variant: "secondary" },
      { id: "start", label, variant: "primary" },
    ];
  }
  if (state === "incomplete") return [{ id: "rescan", label: "重新扫描", variant: "primary" }];
  if (state === "running") {
    return [
      { id: "cancel", label: "取消任务", variant: "secondary" },
      { id: "pause", label: "暂停下载", variant: "primary" },
    ];
  }
  if (state === "paused" || state === "waiting_resume") {
    return [
      { id: "cancel", label: "取消任务", variant: "secondary" },
      { id: "resume", label: "继续下载", variant: "primary" },
    ];
  }
  if (state === "manifest_pending") {
    const actions: FooterAction[] = [];
    if (job.manifestPath) actions.push({ id: "open-manifest", label: "打开旧版清单", variant: "secondary" });
    actions.push({ id: "sync", label: "重试更新清单", variant: "primary" });
    return actions;
  }
  if (state === "below_target") {
    const actions: FooterAction[] = [];
    actions.push({ id: "rescan", label: "重新扫描", variant: "secondary" });
    if (job.manifestPath) actions.push({ id: "open-manifest", label: "打开 Excel 清单", variant: "primary" });
    return actions;
  }
  if (state === "completed" || state === "exported") {
    const actions: FooterAction[] = [];
    actions.push({ id: "rescan", label: "重新扫描", variant: "secondary" });
    if (job.manifestPath) actions.push({ id: "open-manifest", label: "打开 Excel 清单", variant: "primary" });
    return actions;
  }
  if (state === "cancelled") {
    const actions: FooterAction[] = [];
    actions.push({ id: "rescan", label: "重新扫描", variant: "secondary" });
    if (job.manifestPath) actions.push({ id: "open-manifest", label: "打开 Excel 清单", variant: "primary" });
    return actions;
  }
  if (state === "partial" || state === "failed" || state === "restricted") {
    const actions: FooterAction[] = [];
    if (job.manifestPath) actions.push({ id: "open-manifest", label: "打开 Excel 清单", variant: "secondary" });
    if ((state === "partial" || state === "failed") && summary.failedParts > 0) {
      actions.push({ id: "retry-failed", label: "重试失败项", variant: "primary" });
    } else {
      actions.push({ id: "rescan", label: "重新扫描", variant: "primary" });
    }
    return actions;
  }
  return [];
});

function actionLabel(a: FooterAction): string {
  const b = props.busyAction;
  if (!b) return a.label;
  if (a.id === "start" && b === "start") return "正在生成清单…";
  if (a.id === "export" && b === "export") return "正在导出…";
  if (a.id === "pause" && b === "pause") return "正在暂停…";
  if (a.id === "resume" && b === "resume") return "正在继续…";
  if (a.id === "cancel" && b === "cancel") return "正在取消…";
  if (a.id === "retry-failed" && b === "retry-failed") return "正在重试…";
  if (a.id === "sync" && b === "sync") return "正在更新…";
  return a.label;
}

const locked = computed(() => props.scanning || props.job?.job.state === "running");
const busy = computed(() => props.busyAction !== null);
const previewActive = computed(() => props.scanPreviewVideos.length > 0 && (props.scanning || !props.job));
const videos = computed<VideoView[]>(() => previewActive.value ? props.scanPreviewVideos : (props.job?.videos ?? []));
const summary = computed(() => props.job?.summary ?? null);
const previewCachedCount = computed(() => props.scanPreviewVideos.filter((v) => v.preview?.state === "cached").length);
const totalParts = computed(() => summary.value?.totalParts ?? 0);
const currentJob = computed(() => props.job?.job ?? null);
const isIncomplete = computed(() => currentJob.value?.state === "incomplete" || (!!currentJob.value && !currentJob.value.scanComplete));

const statusTone = computed<"idle" | "busy" | "ok" | "warn">(() => {
  if (props.scanning) return "busy";
  if (previewActive.value && props.scanPreviewInterrupted) return "warn";
  const job = currentJob.value;
  if (!job) return "idle";
  if (job.state === "incomplete" || job.state === "manifest_pending" || job.state === "below_target") return "warn";
  if (["failed", "partial", "restricted"].includes(job.state)) return "warn";
  return "ok";
});

const statusTitle = computed(() => {
  if (props.scanning && props.cancellingScan) return "正在取消扫描";
  if (props.scanning) return "正在扫描投稿";
  if (previewActive.value && props.scanPreviewInterrupted) return "扫描中断，保留候选预览";
  const job = currentJob.value;
  if (!job) return "选择账号与范围后扫描投稿";
  if (job.state === "incomplete") return "清单不完整";
  if (job.state === "preview") return "投稿已核实，预览已生成";
  if (job.state === "manifest_pending") return "Excel 清单待更新";
  if (job.state === "below_target") return "未达画质下限";
  if (job.manifestPath) return "清单已生成";
  return "等待生成清单";
});

const statusCounts = computed(() => {
  if (previewActive.value) {
    const progress = props.scanProgress;
    const extra = props.scanning && progress ? ` · 本期核实 ${progress.verified}/${progress.toVerify} 条` : "";
    return `候选 ${videos.value.length} 条（缓存预览 ${previewCachedCount.value} 条）· 本轮已确认 ${props.scanPreviewConfirmed} 条${extra}`;
  }
  const job = currentJob.value;
  if (!job) return "";
  const count = summary.value;
  const base = `${videos.value.length} 条投稿，共 ${count?.totalParts ?? 0} 个文件`;
  if (job.collabExcluded > 0) return `${base} · 已排除 ${job.collabExcluded} 条他人投稿`;
  return base;
});

const statusMessage = computed(() => {
  if (props.scanning) return props.scanProgress?.message || "正在定位目标日期并核实本期投稿…";
  const job = currentJob.value;
  if (!job) return "";
  if (job.state === "incomplete") return job.issues ? `已停止自动下载：${job.issues}` : "请重新扫描后再开始。";
  return "";
});

const banners = computed<{ tone: "warn" | "error"; title: string; text: string }[]>(() => {
  const result: { tone: "warn" | "error"; title: string; text: string }[] = [];
  if (previewActive.value && props.scanPreviewInterrupted) {
    result.push({
      tone: "warn",
      title: "扫描未完成，已保留候选预览",
      text: "表格中的缓存预览、待核实与已确认行仅供参考，刷新前的本地预览不能用于正式导出或下载；请重新扫描完成本期核实。",
    });
  }
  const snap = props.job;
  if (!snap) return result;
  const job = snap.job;
  if (job.issues) result.push({ tone: "warn", title: "扫描复查未通过", text: job.issues });
  if (job.lastError) {
    const tone = ["preview", "partial", "failed", "restricted"].includes(job.state) ? "error" : "warn";
    const title = job.state === "preview" ? "首次生成清单失败，未开始下载" : "任务提示";
    result.push({ tone, title, text: job.lastError });
  }
  if (job.manifestPending && job.state !== "manifest_pending" && !(job.lastError || "").includes("清单")) {
    result.push({ tone: "warn", title: "清单待更新", text: "Excel 清单暂时无法替换，可能是文件正被占用。关闭占用程序后点击「重试更新清单」。" });
  }
  return result;
});

const headline = computed(() => {
  if (props.scanning) {
    if (props.cancellingScan) return "正在取消扫描：保留已显示的候选预览，等待当前请求收尾…";
    const p = props.scanProgress;
    if (!p) return "正在开始扫描…";
    if (p.stage === "locate") return p.message || "正在定位目标日期…";
    if (p.stage === "pages") return p.message || `正在读取本期候选页${p.rawCount ? `（候选 ${p.rawCount} 条）` : "…"}`;
    if (p.stage === "details") return `正在核实本期投稿（${p.verified}/${p.toVerify}）`;
    if (p.stage === "wait") return p.message;
    return p.message || "正在扫描投稿…";
  }
  if (previewActive.value && props.scanPreviewInterrupted) return "扫描未完成：已保留候选预览，正式清单不可用，请重新扫描";
  if (!props.job) return "准备开始：先在上方确认账号、范围和保存位置";
  return headlineForJob(props.job.job, props.job.summary);
});

const subline = computed(() => {
  if (props.scanning) {
    const p = props.scanProgress;
    return p
      ? `候选 ${videos.value.length} 条（缓存预览 ${previewCachedCount.value} 条）· 本轮已确认 ${props.scanPreviewConfirmed} 条 · 已读 ${p.pagesScanned} 个列表页（本期候选 ${p.rawCount} 条）· 详情核实 ${p.verified}/${p.toVerify} 条`
      : "正在读取本地缓存预览；日期按北京时间（UTC+08:00）筛选";
  }
  if (previewActive.value && props.scanPreviewInterrupted) {
    return `保留 ${videos.value.length} 条候选预览 · 本轮已确认 ${props.scanPreviewConfirmed} 条 · 未核实候选不能计入正式清单`;
  }
  const snap = props.job;
  if (!snap) return "日期按北京时间（UTC+08:00）筛选 · 清单与文件均保存在本机";
  const { job, summary } = snap;
  const bits: string[] = [];
  const target = job.state === "preview" ? props.minQuality : job.minQuality;
  const upgrade = job.state === "preview" ? props.upgradeExisting : job.upgradeExisting;
  bits.push(target === 0 ? "画质：最高可用" : `画质：至少 ${target}P`);
  if (upgrade) bits.push("升级已有视频");
  if (job.state === "preview") {
    bits.push("已核实可见投稿与分 P");
    bits.push("生成清单后按发布时间从早到晚串行下载");
    if (job.collabExcluded > 0) bits.push(`排除 ${job.collabExcluded} 条仅参与合作的他人投稿`);
    return bits.join(" · ");
  }
  if (job.state === "incomplete") {
    return `平台报告 ${job.reportedTotal} 条 · 已读取去重 ${job.rawCount} 条 · 请稍后重新扫描`;
  }
  bits.push(summaryLine(summary));
  if (job.state === "running") {
    bits.push(formatSpeed(summary.speedBps));
  }
  if (summary.totalBytes > 0) bits.push(`已接收 ${formatBytes(summary.receivedBytes)} / ${formatBytes(summary.totalBytes)}`);
  if (job.state !== "completed" && job.state !== "exported" && job.state !== "manifest_pending") {
    bits.push(summaryProgressText(summary));
  }
  return bits.join(" · ");
});

function onCreator(value: Creator | null) { emit("update:creator", value); }
function onYear(event: Event) { emit("update:year", Number((event.target as HTMLSelectElement).value)); }
function onMonth(event: Event) {
  const value = (event.target as HTMLSelectElement).value;
  emit("update:month", value === "all" ? null : Number(value));
}
function onRoot(event: Event) { emit("update:root", (event.target as HTMLInputElement).value); }

async function browse() {
  if (locked.value) return;
  try {
    const path = await chooseDirectory(props.root);
    if (path) emit("update:root", path);
  } catch (e) {
    emit("notify", { kind: "error", text: errText(e) });
  }
}

async function openManifest() {
  const path = currentJob.value?.manifestPath;
  if (!path) return;
  try {
    await openLocalPath(path);
  } catch (e) {
    emit("notify", { kind: "error", text: `无法打开 Excel 清单：${errText(e)}` });
  }
}

function statusAction() {
  const job = currentJob.value;
  if (props.scanning || busy.value) return;
  if (!job || !job.manifestPath) emit("rescan");
  else openManifest();
}
</script>

<template>
  <section id="panel-batch" class="batch-view" role="tabpanel" aria-labelledby="tab-batch">
    <header class="view-heading">
      <div>
        <h1>批量下载</h1>
        <p>帧匣 FrameDock · B 站批量下载器 · 只定位目标日期并核实本期投稿</p>
      </div>
    </header>
    <div class="form-card">
      <div class="form-grid">
        <div class="field creator-field">
          <label class="field-label">UP 主</label>
          <CreatorPicker :model-value="creator" :disabled="locked" @update:model-value="onCreator" />
        </div>
        <div class="field">
          <label class="field-label" for="year-select">发布年份</label>
          <div class="select-wrap">
            <select id="year-select" class="field-control" :value="year" :disabled="locked" @change="onYear">
              <option v-for="y in yearOptions" :key="y" :value="y">{{ y }} 年</option>
            </select>
            <svg class="select-chevron" viewBox="0 0 16 16" width="14" height="14" aria-hidden="true"><path d="m3.5 5.7 4.5 4.6 4.5-4.6" fill="none" stroke="currentColor" stroke-width="1.8" stroke-linecap="round" stroke-linejoin="round" /></svg>
          </div>
        </div>
        <div class="field">
          <label class="field-label" for="month-select">月份</label>
          <div class="select-wrap">
            <select id="month-select" class="field-control" :value="month === null ? 'all' : String(month)" :disabled="locked" @change="onMonth">
              <option value="all">全年</option>
              <option v-for="m in 12" :key="m" :value="String(m)">{{ m }} 月</option>
            </select>
            <svg class="select-chevron" viewBox="0 0 16 16" width="14" height="14" aria-hidden="true"><path d="m3.5 5.7 4.5 4.6 4.5-4.6" fill="none" stroke="currentColor" stroke-width="1.8" stroke-linecap="round" stroke-linejoin="round" /></svg>
          </div>
        </div>
        <div class="field">
          <label class="field-label" for="root-input">保存位置</label>
          <div class="root-control" :class="{ disabled: locked }">
            <svg class="folder-icon" viewBox="0 0 24 24" width="22" height="22" fill="none" stroke="currentColor" stroke-width="1.7" stroke-linejoin="round" aria-hidden="true"><path d="M3.3 7.4c0-1 .8-1.8 1.8-1.8h5l2 2.2h6.8c1 0 1.8.8 1.8 1.8v7.6c0 1-.8 1.8-1.8 1.8H5.1c-1 0-1.8-.8-1.8-1.8V7.4Z" /></svg>
            <input id="root-input" class="root-input" type="text" autocomplete="off" spellcheck="false" :value="root" :disabled="locked" placeholder="选择保存文件夹…" aria-label="保存位置" @input="onRoot" />
            <button class="browse-button" type="button" title="选择保存文件夹" aria-label="选择保存文件夹" :disabled="locked" @click="browse">
              <svg viewBox="0 0 24 24" width="22" height="22" fill="currentColor" aria-hidden="true"><circle cx="5" cy="12" r="1.8" /><circle cx="12" cy="12" r="1.8" /><circle cx="19" cy="12" r="1.8" /></svg>
            </button>
          </div>
        </div>
      </div>

      <div class="status-row">
        <div class="status-main">
          <span v-if="statusTone === 'busy'" class="status-spinner" aria-hidden="true"></span>
          <span v-else-if="statusTone === 'ok'" class="status-check" aria-hidden="true">
            <svg viewBox="0 0 22 22" width="22" height="22"><circle cx="11" cy="11" r="10" fill="#109e6b" /><path d="m6.4 11.2 3 3.1 6.2-6.6" fill="none" stroke="#fff" stroke-width="1.9" stroke-linecap="round" stroke-linejoin="round" /></svg>
          </span>
          <span v-else-if="statusTone === 'warn'" class="status-warning" aria-hidden="true">
            <svg viewBox="0 0 22 22" width="22" height="22"><circle cx="11" cy="11" r="10" fill="#d8922b" /><path d="M11 6.2v6.2m0 2.9v.2" fill="none" stroke="#fff" stroke-width="2" stroke-linecap="round" /></svg>
          </span>
          <span v-else class="status-idle" aria-hidden="true">
            <svg viewBox="0 0 22 22" width="22" height="22"><circle cx="11" cy="11" r="9.2" fill="none" stroke="#98a9c2" stroke-width="1.5" /><path d="M11 7.2v4.3l2.8 1.7" fill="none" stroke="#98a9c2" stroke-width="1.6" stroke-linecap="round" stroke-linejoin="round" /></svg>
          </span>
          <span class="status-title" :class="`tone-${statusTone}`">{{ statusTitle }}</span>
          <span v-if="statusCounts" class="status-divider" aria-hidden="true"></span>
          <span v-if="statusCounts" class="status-counts">{{ statusCounts }}</span>
          <span v-if="statusMessage" class="status-detail" :title="statusMessage">{{ statusMessage }}</span>
        </div>
        <div class="status-actions">
          <button v-if="scanning" class="text-link cancel-scan" type="button" :disabled="cancellingScan" @click="emit('cancel-scan')">
            {{ cancellingScan ? "正在取消…" : "取消扫描" }}
          </button>
          <button v-else-if="!currentJob" class="scan-button" type="button" :disabled="locked || busy" @click="emit('scan')">
            扫描投稿
            <svg viewBox="0 0 20 20" width="15" height="15" aria-hidden="true"><path d="m7.3 4.6 5.5 5.4-5.5 5.4" fill="none" stroke="currentColor" stroke-width="1.8" stroke-linecap="round" stroke-linejoin="round" /></svg>
          </button>
          <button v-else-if="currentJob && !currentJob.manifestPath && currentJob.state !== 'incomplete'" class="text-link" type="button" :disabled="busy" @click="emit('rescan')">
            重新扫描
          </button>
          <button v-else class="text-link open-link" type="button" :disabled="busy" @click="statusAction">
            <template v-if="currentJob?.manifestPath">打开 Excel 清单 <span aria-hidden="true">›</span></template>
            <template v-else>重新扫描</template>
          </button>
        </div>
      </div>
    </div>

    <div v-if="banners.length" class="banner-stack">
      <div v-for="(b, i) in banners" :key="i" class="banner" :class="`tone-${b.tone}`" role="status">
        <svg v-if="b.tone === 'error'" viewBox="0 0 24 24" width="19" height="19" fill="none" stroke="currentColor" stroke-width="1.8" aria-hidden="true"><path d="M12 3.5 21 19H3L12 3.5Z" stroke-linejoin="round" /><path d="M12 9v5m0 2.7v.2" stroke-linecap="round" /></svg>
        <svg v-else viewBox="0 0 24 24" width="19" height="19" fill="none" stroke="currentColor" stroke-width="1.8" aria-hidden="true"><circle cx="12" cy="12" r="9" /><path d="M12 7.5v5.2m0 2.7v.2" stroke-linecap="round" /></svg>
        <div class="banner-text"><strong>{{ b.title }}：</strong>{{ b.text }}</div>
      </div>
    </div>

    <div class="table-card">
      <VideoTable :videos="videos" :job-exists="!!job" :scanning="scanning" :incomplete="isIncomplete" />
    </div>

    <footer class="footer-bar">
      <div class="footer-main">
        <div class="footer-headline" :title="headline">{{ headline }}</div>
        <div class="footer-subline" :title="subline">{{ subline }}</div>
      </div>
      <div v-if="footerActions.length" class="footer-actions">
        <button
          v-for="a in footerActions"
          :key="a.id"
          type="button"
          class="footer-button"
          :class="a.variant"
          :disabled="busy"
          @click="a.id === 'open-manifest' ? openManifest() : emit('action', a.id)"
        >{{ actionLabel(a) }}</button>
      </div>
    </footer>
  </section>
</template>

<style scoped>
.batch-view { display: flex; flex-direction: column; min-height: 0; height: 100%; padding: 21px 24px 19px; gap: 14px; }
.view-heading { flex: 0 0 auto; display: flex; align-items: center; justify-content: space-between; padding: 0 3px 2px; }
.view-heading h1 { margin: 0; font-size: 23px; line-height: 31px; letter-spacing: .2px; font-weight: 750; color: var(--text-strong, #13243a); }
.view-heading p { margin: 2px 0 0; font-size: 12.5px; line-height: 19px; color: var(--muted-soft, #70839a); }
.form-card {
  flex: 0 0 auto;
  background: #fff;
  border: 1px solid #dfe8f4;
  border-radius: 17px;
  box-shadow: 0 4px 15px rgba(31, 70, 132, 0.045);
  padding: 19px 26px 17px;
  position: relative;
  z-index: 5;
}
.form-grid { display: grid; grid-template-columns: minmax(0, 1.9fr) minmax(0, 0.85fr) minmax(0, 0.8fr) minmax(0, 1.35fr); gap: 16px; align-items: start; }
.field { min-width: 0; }
.field-label { display: block; font-size: 15px; line-height: 21px; color: #63738b; margin: 0 0 9px 1px; font-weight: 500; letter-spacing: 0.2px; }
.field-control {
  width: 100%;
  height: 58px;
  border: 1px solid var(--field-border);
  border-radius: 12px;
  background: #fff;
  color: #1c2a44;
  font: inherit;
  font-size: 18px;
  font-weight: 600;
  padding: 0 42px 0 19px;
  appearance: none;
  -webkit-appearance: none;
  outline: none;
  cursor: pointer;
  transition: border-color 0.16s ease, box-shadow 0.16s ease;
}
.field-control:hover:not(:disabled) { border-color: #a9c1ee; }
.field-control:focus-visible { border-color: var(--blue); box-shadow: var(--focus-ring); }
.field-control:disabled { background: #f8faff; color: #71809a; cursor: default; }
.select-wrap { position: relative; }
.select-chevron { position: absolute; right: 17px; top: 50%; transform: translateY(-50%); color: #66778f; pointer-events: none; }
.root-control {
  display: flex;
  align-items: center;
  height: 58px;
  border: 1px solid var(--field-border);
  border-radius: 12px;
  background: #fff;
  padding: 0 8px 0 15px;
  transition: border-color 0.16s ease, box-shadow 0.16s ease;
}
.root-control:focus-within { border-color: var(--blue); box-shadow: var(--focus-ring); }
.root-control.disabled { background: #f8faff; }
.folder-icon { flex: 0 0 auto; color: #6d7f98; margin-right: 10px; }
.root-input { flex: 1; min-width: 0; border: 0; outline: 0; background: transparent; height: 52px; font: inherit; font-size: 17px; color: #1c2a44; }
.root-input::placeholder { color: #8b99ad; font-size: 15px; }
.root-input:disabled { color: #71809a; }
.browse-button { width: 36px; height: 36px; border: 0; border-radius: 9px; background: transparent; color: #5f718b; display: inline-flex; align-items: center; justify-content: center; cursor: pointer; flex: 0 0 auto; }
.browse-button:hover:not(:disabled) { background: #edf3ff; color: #1e5edc; }
.browse-button:disabled { opacity: 0.55; cursor: default; }
.status-row { display: flex; align-items: flex-start; justify-content: space-between; gap: 18px; margin-top: 15px; min-height: 27px; }
.status-main { display: flex; align-items: center; flex-wrap: wrap; gap: 9px; min-width: 0; padding-top: 1px; }
.status-check, .status-warning, .status-idle, .status-spinner { display: inline-flex; align-items: center; flex: 0 0 auto; }
.status-spinner { width: 18px; height: 18px; border: 2px solid #bdcff1; border-top-color: #2464e8; border-radius: 50%; animation: spin 0.9s linear infinite; margin: 2px; }
.status-title { font-size: 16px; font-weight: 600; white-space: nowrap; }
.status-title.tone-ok { color: #138a62; }
.status-title.tone-busy { color: #2464e0; }
.status-title.tone-warn { color: #b2731e; }
.status-title.tone-idle { color: #687a94; font-weight: 500; }
.status-divider { display: inline-block; width: 1px; height: 18px; background: #dbe3ee; margin: 0 4px; }
.status-counts { font-size: 15px; color: #4d5f79; white-space: nowrap; font-variant-numeric: tabular-nums; }
.status-detail { font-size: 13px; color: #7e8da2; overflow: hidden; text-overflow: ellipsis; white-space: nowrap; max-width: 480px; }
.status-actions { flex: 0 0 auto; display: flex; align-items: center; min-height: 27px; }
.scan-button {
  border: 0;
  border-radius: 9px;
  background: #2464e8;
  color: #fff;
  height: 35px;
  padding: 0 15px 0 18px;
  display: inline-flex;
  align-items: center;
  gap: 4px;
  font: inherit;
  font-size: 14.5px;
  font-weight: 600;
  cursor: pointer;
  box-shadow: 0 3px 8px rgba(35, 100, 232, 0.2);
  white-space: nowrap;
}
.scan-button:hover:not(:disabled) { background: #1b57d3; }
.scan-button:disabled { opacity: 0.55; box-shadow: none; cursor: default; }
.text-link { border: 0; background: transparent; color: #2464e0; font: inherit; font-size: 16px; font-weight: 500; padding: 3px 0 3px 10px; cursor: pointer; white-space: nowrap; display: inline-flex; align-items: center; gap: 3px; border-radius: 6px; }
.text-link:hover:not(:disabled) { color: #1747ae; text-decoration: underline; text-underline-offset: 3px; }
.text-link:disabled { opacity: 0.5; cursor: default; }
.cancel-scan { color: #b4534b; font-weight: 650; border: 1px solid #edc9c5; border-radius: 8px; padding: 5px 12px; background: #fff8f6; }
.cancel-scan:hover:not(:disabled) { color: #963b32; text-decoration: none; background: #fff0ed; }
.open-link span { font-size: 21px; line-height: 15px; font-weight: 400; margin-left: 1px; }
.banner-stack { display: flex; flex-direction: column; gap: 7px; flex: 0 0 auto; max-height: 96px; overflow-y: auto; }
.banner { display: flex; align-items: flex-start; gap: 9px; border-radius: 10px; padding: 9px 13px; font-size: 13px; line-height: 1.65; max-height: 92px; overflow-y: auto; }
.banner svg { flex: 0 0 auto; margin-top: 1px; }
.banner.tone-warn { background: #fff7e9; border: 1px solid #f1ddb9; color: #8a6320; }
.banner.tone-error { background: #fff2ef; border: 1px solid #f4d4cb; color: #9c4538; }
.banner-text { min-width: 0; overflow-wrap: anywhere; }
.banner-text strong { font-weight: 700; }
.table-card {
  flex: 1 1 auto;
  min-height: 200px;
  background: #fff;
  border: 1px solid #dbe5f2;
  border-radius: 17px;
  box-shadow: 0 4px 15px rgba(31, 70, 132, 0.045);
  overflow: hidden;
  position: relative;
  z-index: 1;
}
.footer-bar { flex: 0 0 auto; min-height: 62px; display: flex; align-items: center; justify-content: space-between; gap: 20px; padding: 0 4px 0 5px; }
.footer-main { min-width: 0; flex: 1 1 auto; }
.footer-headline { font-size: 20px; line-height: 29px; font-weight: 700; color: #1a2942; letter-spacing: 0.1px; overflow: hidden; text-overflow: ellipsis; white-space: nowrap; }
.footer-subline { font-size: 14.5px; line-height: 23px; color: #78889e; overflow: hidden; text-overflow: ellipsis; white-space: nowrap; font-variant-numeric: tabular-nums; }
.footer-actions { flex: 0 0 auto; display: flex; align-items: center; gap: 12px; padding-top: 2px; }
.footer-button { height: 48px; min-width: 112px; padding: 0 24px; border-radius: 10px; font: inherit; font-size: 16px; font-weight: 600; cursor: pointer; white-space: nowrap; transition: background 0.14s ease, border-color 0.14s ease, box-shadow 0.14s ease; }
.footer-button.primary { background: #2464e8; color: #fff; border: 1px solid #2464e8; box-shadow: 0 4px 11px rgba(35, 100, 232, 0.2); }
.footer-button.primary:hover:not(:disabled) { background: #1c58d5; border-color: #1c58d5; }
.footer-button.secondary { background: #fff; color: #273952; border: 1px solid #d3deee; }
.footer-button.secondary:hover:not(:disabled) { background: #f8fbff; border-color: #b9caea; }
.footer-button:disabled { opacity: 0.58; cursor: default; box-shadow: none; }
@keyframes spin { to { transform: rotate(360deg); } }
@media (prefers-reduced-motion: reduce) { .status-spinner { animation-duration: 2.5s; } }
@media (max-width: 1120px) {
  .batch-view { padding-left: 18px; padding-right: 18px; }
  .form-card { padding-left: 20px; padding-right: 20px; }
  .form-grid { gap: 12px; }
  .footer-headline { font-size: 18px; }
  .footer-subline { font-size: 13px; }
  .footer-button { height: 44px; padding: 0 18px; font-size: 15px; }
  .status-detail { max-width: 270px; }
}
</style>
