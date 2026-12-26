<script setup lang="ts">
import Avatar from "./Avatar.vue";
import {
  formatDateTime,
  formatSpeed,
  jobStateLabel,
  jobStateTone,
  periodLabel,
  basename,
} from "../format";
import type { JobOverview } from "../types";

defineProps<{ jobs: JobOverview[]; activeJobId: string | null; loading?: boolean }>();
const emit = defineEmits<{
  (e: "view", jobId: string): void;
  (e: "refresh"): void;
  (e: "go-batch"): void;
}>();

function shortId(id: string): string {
  return id.slice(0, 8);
}
</script>

<template>
  <section id="panel-history" class="history-view" role="tabpanel" aria-labelledby="tab-history">
    <div class="history-card">
      <header class="history-head">
        <div>
          <h1>任务记录</h1>
          <p>扫描、下载、暂停与取消的任务都保存在本机；关闭应用后可以在这里恢复。</p>
        </div>
        <button class="refresh-button" type="button" :disabled="loading" aria-label="刷新任务记录" title="刷新任务记录" @click="emit('refresh')">
          <svg viewBox="0 0 20 20" width="16" height="16" fill="none" stroke="currentColor" stroke-width="1.7" stroke-linecap="round" stroke-linejoin="round" :class="{ spinning: loading }" aria-hidden="true"><path d="M16.2 8.4A6.5 6.5 0 1 0 16 12" /><path d="M16.4 3.8v4.8h-4.8" /></svg>
          刷新
        </button>
      </header>

      <div v-if="jobs.length === 0 && !loading" class="history-empty">
        <svg viewBox="0 0 72 64" width="74" height="66" fill="none" aria-hidden="true">
          <rect x="10" y="15" width="46" height="36" rx="9" fill="#edf3ff" stroke="#bfd0ee" stroke-width="1.5" />
          <path d="M23 27h20M23 34h14M23 41h17" stroke="#a8bde0" stroke-width="2.2" stroke-linecap="round" />
          <circle cx="53" cy="46" r="11" fill="#fff" stroke="#9eb7e4" stroke-width="1.8" />
          <path d="M53 40.5v6l3.8 2.1" stroke="#2a67e8" stroke-width="1.8" stroke-linecap="round" stroke-linejoin="round" />
        </svg>
        <h2>还没有任务记录</h2>
        <p>在「批量下载」里扫描一个 UP 主的年月投稿，<br />任务、清单和文件索引就会出现在这里。</p>
        <button class="go-button" type="button" @click="emit('go-batch')">去创建任务</button>
      </div>

      <div v-else class="history-table-wrap">
        <div class="history-table" role="table" aria-label="任务记录列表">
          <div class="history-row history-header" role="row">
            <div role="columnheader">创建时间</div>
            <div role="columnheader">UP 主</div>
            <div role="columnheader">归档范围</div>
            <div role="columnheader">投稿 / 文件</div>
            <div role="columnheader">状态</div>
            <div role="columnheader" class="align-right">操作</div>
          </div>
          <div v-for="item in jobs" :key="item.job.jobId" class="history-row" :class="{ current: item.job.jobId === activeJobId }" role="row">
            <div class="cell time-cell" role="cell">
              <span>{{ formatDateTime(item.job.createdAt) }}</span>
              <small>#{{ shortId(item.job.jobId) }}</small>
            </div>
            <div class="cell creator-cell" role="cell">
              <Avatar :name="item.job.creatorName" :src="item.job.creatorFace" :size="34" />
              <div class="creator-text">
                <strong :title="item.job.creatorName">{{ item.job.creatorName }}</strong>
                <span>UID {{ item.job.uid }}</span>
              </div>
            </div>
            <div class="cell period-cell" role="cell">
              <strong>{{ periodLabel(item.job.year, item.job.month) }}</strong>
              <span :title="item.job.root">{{ basename(item.job.root) || "未选择目录" }}</span>
            </div>
            <div class="cell count-cell" role="cell">
              <strong>{{ item.summary.totalVideos }} 条投稿 · {{ item.summary.totalParts }} 个文件</strong>
              <span>完成 {{ item.summary.doneParts }} · 复用 {{ item.summary.reusedParts }} · 失败 {{ item.summary.failedParts }}</span>
            </div>
            <div class="cell state-cell" role="cell">
              <span class="state-pill" :class="`tone-${jobStateTone(item.job.state)}`">
                <i aria-hidden="true"></i>{{ jobStateLabel(item.job.state) }}
              </span>
              <span v-if="item.job.state === 'running'" class="speed-text">{{ formatSpeed(item.summary.speedBps) }}</span>
              <span v-else-if="item.job.state === 'incomplete'" class="state-note">需重新扫描</span>
              <span v-else-if="item.job.state === 'paused' || item.job.state === 'waiting_resume'" class="state-note">进度已保存</span>
            </div>
            <div class="cell action-cell align-right" role="cell">
              <button type="button" class="view-button" @click="emit('view', item.job.jobId)">查看任务</button>
            </div>
          </div>
        </div>
      </div>
    </div>
  </section>
</template>

<style scoped>
.history-view { height: 100%; min-height: 0; padding: 21px 24px 19px; }
.history-card { height: 100%; min-height: 0; display: flex; flex-direction: column; background: #fff; border: 1px solid #dfe8f4; border-radius: 17px; box-shadow: 0 4px 15px rgba(31, 70, 132, 0.045); overflow: hidden; }
.history-head { display: flex; align-items: flex-start; justify-content: space-between; gap: 20px; padding: 22px 28px 18px; flex: 0 0 auto; }
.history-head h1 { margin: 0; font-size: 22px; line-height: 30px; color: #1c2a44; font-weight: 700; }
.history-head p { margin: 4px 0 0; font-size: 13.5px; line-height: 1.6; color: #8290a5; }
.refresh-button { border: 1px solid #d6e1f0; border-radius: 9px; background: #fff; color: #385477; height: 35px; padding: 0 13px; display: inline-flex; align-items: center; gap: 6px; font: inherit; font-size: 13px; cursor: pointer; white-space: nowrap; }
.refresh-button:hover:not(:disabled) { border-color: #a7c0ee; color: #1e5edc; background: #f8fbff; }
.refresh-button:disabled { opacity: 0.6; cursor: default; }
.refresh-button .spinning { animation: spin 0.9s linear infinite; }
.history-table-wrap { flex: 1 1 auto; min-height: 0; overflow-y: auto; border-top: 1px solid #e8eef7; }
.history-table { min-width: 900px; }
.history-row { display: grid; grid-template-columns: 142px minmax(150px, 1.1fr) minmax(150px, 1.1fr) minmax(170px, 1.25fr) 118px 86px; gap: 15px; align-items: center; padding: 14px 28px; border-bottom: 1px solid #eff3f9; }
.history-row:not(.history-header):hover { background: #fbfdff; }
.history-row.current { background: #f7faff; box-shadow: inset 3px 0 0 #3f76e9; }
.history-header { background: #edf3fd; color: #596d89; font-size: 13px; font-weight: 650; padding-top: 12px; padding-bottom: 12px; border-bottom: 1px solid #e0e9f5; position: sticky; top: 0; z-index: 2; }
.align-right { text-align: right; }
.cell { min-width: 0; font-size: 13px; color: #60728d; }
.cell strong { display: block; color: #253650; font-size: 14px; font-weight: 600; overflow: hidden; text-overflow: ellipsis; white-space: nowrap; }
.cell span { display: block; overflow: hidden; text-overflow: ellipsis; white-space: nowrap; }
.cell small { display: block; margin-top: 3px; font-size: 11px; color: #9aa7b9; letter-spacing: 0.3px; }
.time-cell { font-variant-numeric: tabular-nums; white-space: nowrap; font-size: 12.5px; color: #586c89; }
.creator-cell { display: flex; align-items: center; gap: 9px; }
.creator-text { min-width: 0; }
.period-cell { min-width: 0; }
.count-cell { min-width: 0; }
.state-cell { display: flex; flex-direction: column; gap: 3px; align-items: flex-start; }
.state-pill { display: inline-flex !important; align-items: center; gap: 6px; border-radius: 999px; padding: 3px 9px; font-size: 12px; font-weight: 600; white-space: nowrap; }
.state-pill i { width: 5px; height: 5px; border-radius: 50%; background: currentColor; }
.state-pill.tone-ok { background: #e7f6ef; color: #0f8d61; }
.state-pill.tone-busy { background: #eaf2ff; color: #245fda; }
.state-pill.tone-warn { background: #fff3e1; color: #af6f1d; }
.state-pill.tone-bad { background: #fff0ec; color: #b24d40; }
.state-pill.tone-neutral { background: #eef2f7; color: #6c7d95; }
.state-note, .speed-text { font-size: 11px; color: #8c9ab0; padding-left: 3px; }
.action-cell .view-button { border: 1px solid #ceddf4; border-radius: 8px; background: #fff; color: #1f5edc; height: 31px; padding: 0 11px; font: inherit; font-size: 12.5px; font-weight: 600; cursor: pointer; white-space: nowrap; }
.action-cell .view-button:hover { background: #edf4ff; border-color: #9fbbf1; }
.history-empty { flex: 1; min-height: 300px; display: flex; flex-direction: column; align-items: center; justify-content: center; text-align: center; padding: 30px; }
.history-empty h2 { margin: 12px 0 0; font-size: 17px; color: #4a5e7a; font-weight: 600; }
.history-empty p { margin: 7px 0 18px; font-size: 13px; line-height: 1.8; color: #8795a9; }
.go-button { height: 38px; padding: 0 20px; border: 0; border-radius: 9px; background: #2464e8; color: #fff; font: inherit; font-size: 14px; font-weight: 600; cursor: pointer; box-shadow: 0 3px 8px rgba(35, 100, 232, 0.2); }
.go-button:hover { background: #1b57d3; }
@keyframes spin { to { transform: rotate(360deg); } }
@media (prefers-reduced-motion: reduce) { .refresh-button .spinning { animation-duration: 2.5s; } }
@media (max-width: 1120px) {
  .history-view { padding-left: 18px; padding-right: 18px; }
  .history-row { padding-left: 20px; padding-right: 20px; gap: 10px; }
}
</style>
