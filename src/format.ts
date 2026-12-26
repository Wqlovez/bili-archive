import type { Job, JobState, Summary } from "./types";

export const STATE_LABELS: Record<JobState, string> = {
  preview: "等待开始",
  incomplete: "清单不完整",
  running: "下载中",
  paused: "已暂停",
  waiting_resume: "等待恢复",
  completed: "全部完成",
  partial: "部分完成",
  failed: "下载失败",
  restricted: "来源受限",
  cancelled: "已取消",
  exported: "清单已导出",
  manifest_pending: "清单待更新",
  below_target: "未达画质下限",
};

export function jobStateLabel(state: JobState): string {
  return STATE_LABELS[state] ?? state;
}

export function jobStateTone(state: JobState): "ok" | "busy" | "warn" | "bad" | "neutral" {
  switch (state) {
    case "completed":
    case "exported":
      return "ok";
    case "running":
    case "waiting_resume":
    case "paused":
    case "preview":
      return "busy";
    case "manifest_pending":
    case "incomplete":
    case "partial":
    case "restricted":
    case "below_target":
      return "warn";
    case "failed":
      return "bad";
    default:
      return "neutral";
  }
}

export function periodLabel(year: number, month: number | null): string {
  return month == null ? `${year} 年全年` : `${year} 年 ${month} 月`;
}

export function periodShort(year: number, month: number | null): string {
  return month == null ? `${year}` : `${year}-${String(month).padStart(2, "0")}`;
}

export function formatBytes(bytes: number): string {
  if (!Number.isFinite(bytes) || bytes <= 0) return "0 B";
  const units = ["B", "KB", "MB", "GB", "TB"];
  let value = bytes;
  let index = 0;
  while (value >= 1024 && index < units.length - 1) {
    value /= 1024;
    index += 1;
  }
  return `${value >= 100 || index === 0 ? value.toFixed(0) : value.toFixed(1)} ${units[index]}`;
}

export function formatSpeed(bps: number): string {
  if (!bps || bps <= 0) return "0 B/s";
  return `${formatBytes(bps)}/s`;
}

export function formatCount(value: number | null | undefined): string {
  if (value == null) return "—";
  if (value >= 100_000_000) return `${(value / 100_000_000).toFixed(1)} 亿`;
  if (value >= 10_000) return `${(value / 10_000).toFixed(1)} 万`;
  return String(value);
}

export function formatDateTime(ts: number): string {
  if (!ts) return "—";
  const date = new Date(ts * 1000);
  const pad = (n: number) => String(n).padStart(2, "0");
  return `${date.getFullYear()}-${pad(date.getMonth() + 1)}-${pad(date.getDate())} ${pad(date.getHours())}:${pad(date.getMinutes())}`;
}

export function formatDuration(seconds: number): string {
  if (!seconds || seconds <= 0) return "—";
  const h = Math.floor(seconds / 3600);
  const m = Math.floor((seconds % 3600) / 60);
  const s = Math.floor(seconds % 60);
  const pad = (n: number) => String(n).padStart(2, "0");
  return h > 0 ? `${h}:${pad(m)}:${pad(s)}` : `${m}:${pad(s)}`;
}

export function summaryLine(summary: Summary): string {
  const parts = [
    `已完成 ${summary.doneParts} 个`,
    `复用 ${summary.reusedParts} 个`,
    `失败 ${summary.failedParts} 个`,
    `受限 ${summary.restrictedParts} 个`,
  ];
  if (summary.cancelledParts > 0) parts.push(`取消 ${summary.cancelledParts} 个`);
  if (summary.belowTargetParts > 0) parts.push(`未达目标 ${summary.belowTargetParts} 个`);
  return parts.join(" · ");
}

export function summaryProgressText(summary: Summary): string {
  return `已处理 ${summary.processedParts}/${summary.totalParts} 个文件`;
}

export function headlineForJob(job: Job, summary: Summary): string {
  const total = summary.totalParts;
  switch (job.state) {
    case "preview":
      return total > 0
        ? `准备就绪：共 ${total} 个文件，等待生成清单并下载`
        : "准备就绪：本期 0 条投稿，可生成空清单";
    case "incomplete":
      return "清单不完整，自动下载已锁定";
    case "running": {
      const index = summary.activeIndex ?? Math.min(summary.processedParts + 1, Math.max(total, 1));
      return `正在下载第 ${index} 个文件，共 ${total} 个`;
    }
    case "paused":
    case "waiting_resume":
      return `已暂停：已处理 ${summary.processedParts}/${total} 个文件`;
    case "cancelled":
      return "任务已取消，已完成的文件与清单仍保留";
    case "completed":
      return total === 0 ? "全部完成：本期 0 条投稿，空清单已生成" : `全部完成：${total} 个文件均已校验，清单已更新`;
    case "manifest_pending":
      return "文件已全部校验，Excel 清单待更新";
    case "below_target":
      return `未达画质下限：${summary.belowTargetParts} 个文件低于目标，旧文件已保留`;
    case "exported":
      return "清单已导出（仅导出模式，未下载媒体）";
    case "partial":
      return `部分完成：${summary.doneParts + summary.reusedParts}/${total} 个文件通过校验`;
    case "failed":
      return summary.doneParts + summary.reusedParts > 0
        ? "任务已停止，仍有文件未完成"
        : "下载失败：没有文件通过校验";
    case "restricted":
      return "来源受限：没有可下载的文件";
    default:
      return "";
  }
}

export function jobStateAfterScan(job: Job): string {
  if (job.state === "incomplete") return "扫描完成，但清单不完整";
  return `扫描完成：${job.rawCount} 条列表记录，核实到 ${job.ownCount} 条本人投稿`;
}

export function basename(path: string): string {
  return path.split(/[\\/]/).filter(Boolean).pop() ?? path;
}
