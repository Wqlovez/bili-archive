<script setup lang="ts">
import { openWebUrl } from "../api";
import type { VideoView } from "../types";

withDefaults(
  defineProps<{
    videos: VideoView[];
    jobExists: boolean;
    scanning?: boolean;
    incomplete?: boolean;
  }>(),
  { scanning: false, incomplete: false },
);

function percent(video: VideoView): number {
  if (video.state === "done") return 100;
  const p = Number(video.progress);
  if (!Number.isFinite(p)) return 0;
  return Math.max(0, Math.min(100, Math.round(p)));
}

function tone(video: VideoView): "done" | "active" | "failed" | "paused" | "idle" | "cancelled" {
  switch (video.state) {
    case "done": return "done";
    case "downloading":
    case "preview-confirmed": return "active";
    case "failed":
    case "partial":
    case "restricted":
    case "parse_error": return "failed";
    case "paused": return "paused";
    case "cancelled": return "cancelled";
    default: return "idle";
  }
}

async function openVideo(url: string) {
  try {
    await openWebUrl(url);
  } catch {
    // Opening in a browser is optional; the URL is still visible in the Excel manifest.
  }
}
</script>

<template>
  <div class="video-table" role="table" aria-label="视频下载列表">
    <div class="table-head" role="row">
      <div class="head-cell title-col" role="columnheader">视频名称</div>
      <div class="head-cell date-col" role="columnheader">发布日期</div>
      <div class="head-cell progress-col" role="columnheader">下载进度</div>
      <div class="head-cell status-col" role="columnheader">状态</div>
    </div>

    <div class="table-body" role="rowgroup">
      <template v-if="videos.length > 0">
        <div v-for="video in videos" :key="video.bvid" class="table-row" :class="`tone-${tone(video)}`" role="row">
          <div class="cell title-cell" role="cell">
            <button type="button" class="play-button" :title="`在浏览器打开发布页：${video.title}`" :aria-label="`打开视频 ${video.title}`" @click="openVideo(video.pageUrl)">
              <svg viewBox="0 0 18 18" width="13" height="13" aria-hidden="true"><path d="M5.4 3.4c0-.6.6-.9 1.1-.6l7.4 5.1c.4.3.4.9 0 1.2L6.5 14.2c-.5.3-1.1 0-1.1-.6V3.4Z" fill="currentColor" /></svg>
            </button>
            <button type="button" class="video-title" :title="video.title" @click="openVideo(video.pageUrl)">{{ video.title }}</button>
            <span v-if="video.partCount > 1" class="part-badge" :title="`共 ${video.partCount} 个分 P`">{{ video.partCount }}P</span>
            <span v-if="video.parseError" class="row-warning" :title="video.parseError">待核实</span>
          </div>
          <div class="cell date-cell" role="cell">{{ video.dateText }}</div>
          <div class="cell progress-cell" role="cell" :title="video.explanation">
            <span v-if="video.preview" class="preview-label">{{ video.preview.state === "confirmed" ? "本轮已确认" : video.preview.state === "cached" ? "本地缓存" : "待核实" }}</span>
            <div
              v-else
              class="progress-track"
              role="progressbar"
              :aria-label="`${video.title} 下载进度`"
              aria-valuemin="0"
              aria-valuemax="100"
              :aria-valuenow="percent(video)"
            >
              <div class="progress-fill" :style="{ width: `${percent(video)}%` }"></div>
            </div>
            <span v-if="!video.preview" class="progress-text">{{ percent(video) }}%</span>
          </div>
          <div class="cell status-cell" role="cell" :title="video.explanation">
            <span class="status-dot" aria-hidden="true"></span>
            <span class="status-text">{{ video.statusLabel }}</span>
          </div>
        </div>
      </template>

      <div v-else-if="scanning" class="table-empty scanning-empty">
        <span class="large-spinner" aria-hidden="true"></span>
        <div class="empty-title">正在定位目标日期并核实本期投稿</div>
        <p class="empty-copy">只读取目标日期范围内的候选并核实详情，不遍历无关页面。不会在清单核实前下载任何视频。</p>
      </div>

      <div v-else-if="!jobExists" class="table-empty">
        <span class="empty-illustration" aria-hidden="true">
          <svg viewBox="0 0 64 54" width="62" height="52" fill="none">
            <rect x="7" y="10" width="44" height="32" rx="8" fill="#edf3ff" stroke="#bfd1f2" stroke-width="1.5" />
            <path d="M18 34V19l9 5.5L36 19v15" stroke="#4b78d8" stroke-width="2.3" stroke-linecap="round" stroke-linejoin="round" />
            <rect x="46" y="18" width="12" height="23" rx="5" fill="#fff" stroke="#bfd1f2" stroke-width="1.5" />
            <path d="M52 25v9m-4.5-4.5h9" stroke="#e4a64e" stroke-width="2.2" stroke-linecap="round" />
          </svg>
        </span>
        <div class="empty-title">还没有待下载的投稿清单</div>
        <p class="empty-copy">在上方确认 UP 主，选择发布年份、月份与保存位置，<br />然后点击「扫描投稿」核对投稿与分 P。</p>
      </div>

      <div v-else-if="incomplete" class="table-empty">
        <span class="empty-warning" aria-hidden="true">
          <svg viewBox="0 0 48 48" width="46" height="46" fill="none"><circle cx="24" cy="24" r="20" fill="#fff4e2" /><path d="M24 13.5 35 32.5H13L24 13.5Z" fill="none" stroke="#d9922e" stroke-width="2.3" stroke-linejoin="round" /><path d="M24 20.5v6.2m0 2.8v.3" stroke="#d9922e" stroke-width="2.3" stroke-linecap="round" /></svg>
        </span>
        <div class="empty-title">清单不完整，未取得可核实的投稿</div>
        <p class="empty-copy">平台返回的页数、总数或两轮 ID 集合不一致。自动下载已锁定，请稍后重新扫描。</p>
      </div>

      <div v-else class="table-empty">
        <span class="empty-illustration" aria-hidden="true">
          <svg viewBox="0 0 64 54" width="62" height="52" fill="none">
            <rect x="9" y="10" width="46" height="34" rx="9" fill="#f1f6ff" stroke="#c7d7f1" stroke-width="1.5" />
            <rect x="18" y="19" width="28" height="5" rx="2.5" fill="#c8d8f3" />
            <rect x="18" y="29" width="18" height="5" rx="2.5" fill="#dce7f8" />
          </svg>
        </span>
        <div class="empty-title">这个时间范围内没有符合条件的投稿</div>
        <p class="empty-copy">本次扫描完整且已核实为 0 条。仍可生成仅有表头的空清单，不会创建视频文件。</p>
      </div>
    </div>
  </div>
</template>

<style scoped>
.video-table { display: flex; flex-direction: column; min-height: 0; height: 100%; }
.table-head,
.table-row {
  display: grid;
  grid-template-columns: minmax(0, 2.15fr) 132px minmax(235px, 1.45fr) 138px;
  align-items: center;
  column-gap: 20px;
  padding-left: 34px;
  padding-right: 34px;
}
.table-head {
  min-height: 57px;
  background: #edf3fd;
  border-bottom: 1px solid #e1e9f5;
  color: #566983;
  font-size: 15px;
  font-weight: 650;
  letter-spacing: 0.2px;
  flex: 0 0 auto;
}
.table-body { flex: 1 1 auto; min-height: 0; overflow-y: auto; overscroll-behavior: contain; background: #fff; }
.table-row { min-height: 68px; border-bottom: 1px solid #eef2f8; padding-top: 9px; padding-bottom: 9px; }
.table-row:last-child { border-bottom: 0; }
.table-row:hover { background: #fbfdff; }
.cell { min-width: 0; }
.title-cell { display: flex; align-items: center; gap: 12px; }
.play-button {
  width: 31px;
  height: 31px;
  border: 0;
  border-radius: 9px;
  background: #eff5ff;
  color: #2563e7;
  display: inline-flex;
  align-items: center;
  justify-content: center;
  cursor: pointer;
  flex: 0 0 auto;
  padding-left: 1px;
  transition: background 0.14s ease, transform 0.14s ease;
}
.play-button:hover { background: #dfebff; transform: translateY(-1px); }
.play-button:active { transform: translateY(0); }
.tone-idle .play-button { background: #f2f5fa; color: #506887; }
.tone-done .play-button { background: #e4f6ef; color: #0e9b69; }
.tone-failed .play-button { background: #fff1e4; color: #d3862c; }
.video-title {
  min-width: 0;
  border: 0;
  background: transparent;
  padding: 2px 0;
  font: inherit;
  font-size: 17px;
  font-weight: 600;
  line-height: 1.45;
  color: #1c2a44;
  text-align: left;
  overflow: hidden;
  text-overflow: ellipsis;
  white-space: nowrap;
  cursor: pointer;
}
.video-title:hover { color: #1e5edc; }
.part-badge { flex: 0 0 auto; font-size: 11px; font-weight: 650; line-height: 18px; padding: 0 5px; border-radius: 5px; background: #eaf2ff; color: #2a63d8; }
.row-warning { flex: 0 0 auto; font-size: 11px; line-height: 18px; padding: 0 6px; border-radius: 5px; background: #fff1db; color: #a86516; }
.date-cell { color: #43536b; font-size: 16px; font-variant-numeric: tabular-nums; white-space: nowrap; }
.progress-cell { display: flex; align-items: center; gap: 14px; }
.progress-track { flex: 1 1 auto; height: 7px; min-width: 60px; background: #e6ecf5; border-radius: 999px; overflow: hidden; }
.progress-fill { height: 100%; border-radius: inherit; background: #2b67e7; transition: width 0.24s ease; }
.tone-done .progress-fill { background: #13a36e; }
.tone-failed .progress-fill { background: #e29b3c; }
.tone-paused .progress-fill { background: #6991df; }
.tone-cancelled .progress-fill { background: #a6b3c7; }
.tone-idle .progress-fill { background: transparent; }
.progress-text { flex: 0 0 46px; text-align: right; font-size: 16px; font-weight: 600; color: #43536b; font-variant-numeric: tabular-nums; }
.preview-label { flex: 1 1 auto; font-size: 14px; font-weight: 600; color: #687b96; background: #f1f5fb; border-radius: 7px; padding: 4px 9px; text-align: center; }
.tone-active .preview-label { background: #eaf2ff; color: #1e5edc; }
.tone-active .progress-text { color: #1e5edc; }
.tone-done .progress-text { color: #0f9465; }
.status-cell { display: flex; align-items: center; gap: 9px; font-size: 16px; font-weight: 500; color: #526783; white-space: nowrap; }
.status-dot { width: 7px; height: 7px; border-radius: 50%; background: #8493a9; flex: 0 0 auto; }
.tone-done .status-dot { background: #109e6b; }
.tone-done .status-text { color: #0f8f63; }
.tone-active .status-dot { background: #2563e8; box-shadow: 0 0 0 3px rgba(37, 99, 232, 0.12); }
.tone-active .status-text { color: #1e5edc; font-weight: 600; }
.tone-paused .status-dot { background: #6f8dc8; }
.tone-paused .status-text { color: #4d6cab; }
.tone-failed .status-dot { background: #dc8b30; }
.tone-failed .status-text { color: #b06c20; }
.tone-failed.tone-partial .status-dot { background: #dc8b30; }
.tone-cancelled .status-dot { background: #9aa7ba; }
.tone-cancelled .status-text { color: #78879c; }
.table-empty {
  min-height: 100%;
  display: flex;
  flex-direction: column;
  align-items: center;
  justify-content: center;
  text-align: center;
  padding: 30px 24px 36px;
  color: #687991;
}
.empty-illustration, .empty-warning { display: inline-flex; margin-bottom: 9px; }
.empty-title { color: #4e607b; font-size: 16px; font-weight: 600; line-height: 1.5; }
.empty-copy { margin: 7px 0 0; max-width: 540px; font-size: 13px; line-height: 1.8; color: #8290a5; }
.large-spinner { width: 29px; height: 29px; border: 3px solid #cddcf5; border-top-color: #2a67e8; border-radius: 50%; margin-bottom: 13px; animation: spin 0.9s linear infinite; }
@keyframes spin { to { transform: rotate(360deg); } }
@media (prefers-reduced-motion: reduce) { .large-spinner { animation-duration: 2.6s; } .progress-fill { transition: none; } }
@media (max-width: 1120px) {
  .table-head, .table-row { grid-template-columns: minmax(0, 1.65fr) 112px minmax(172px, 1.1fr) 122px; column-gap: 14px; padding-left: 24px; padding-right: 24px; }
  .video-title { font-size: 16px; }
  .date-cell, .status-cell, .progress-text { font-size: 14.5px; }
  .head-cell { font-size: 14px; }
  .progress-text { flex-basis: 39px; }
}
</style>
