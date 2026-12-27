import { invoke } from "@tauri-apps/api/core";
import { listen, type UnlistenFn } from "@tauri-apps/api/event";
import { isTauri } from "@tauri-apps/api/core";
import { open } from "@tauri-apps/plugin-dialog";
import type {
  Creator,
  DeleteJobRequest,
  DeleteJobResult,
  Diagnostics,
  JobOverview,
  JobSnapshot,
  ScanPreviewEvent,
  ScanProgress,
} from "./types";

export { isTauri };

export function errText(error: unknown): string {
  if (typeof error === "string") return error;
  if (error instanceof Error) return error.message;
  if (error && typeof error === "object" && "message" in error) {
    return String((error as { message: unknown }).message);
  }
  try {
    return JSON.stringify(error);
  } catch {
    return String(error);
  }
}

async function call<T>(command: string, args?: Record<string, unknown>): Promise<T> {
  if (!isTauri()) {
    throw new Error("此操作需要在「帧匣 FrameDock」桌面应用中进行（当前是浏览器预览）。");
  }
  try {
    return await invoke<T>(command, args);
  } catch (error) {
    throw new Error(errText(error));
  }
}

export const api = {
  searchCreator: (query: string) => call<Creator[]>("search_creator", { query }),
  resolveCreator: (uid: number) => call<Creator>("resolve_creator", { uid }),
  scanCreator: (scanId: string, uid: number, year: number, month: number | null, root: string) =>
    call<JobSnapshot>("scan_creator", { scanId, uid, year, month, root }),
  cancelScan: (scanId: string) => call<void>("cancel_scan", { scanId }),
  getJobSnapshot: (jobId: string) => call<JobSnapshot>("get_job_snapshot", { jobId }),
  listJobs: () => call<JobOverview[]>("list_jobs"),
  deleteJobRecords: (items: DeleteJobRequest[]) =>
    call<DeleteJobResult>("delete_job_records", { items }),
  startJob: (jobId: string, mode: "download" | "export_only", quality?: { minQuality: number; upgradeExisting: boolean }) =>
    call<JobSnapshot>("start_job", {
      jobId,
      mode,
      minQuality: quality?.minQuality ?? 0,
      upgradeExisting: quality?.upgradeExisting ?? false,
    }),
  pauseJob: (jobId: string) => call<void>("pause_job", { jobId }),
  resumeJob: (jobId: string) => call<void>("resume_job", { jobId }),
  retryFailedJob: (jobId: string) => call<void>("retry_failed_job", { jobId }),
  cancelJob: (jobId: string) => call<void>("cancel_job", { jobId }),
  syncManifest: (jobId: string) => call<JobSnapshot>("sync_manifest", { jobId }),
  getDiagnostics: () => call<Diagnostics>("get_diagnostics"),
};

export function onJobUpdated(handler: (snapshot: JobSnapshot) => void): Promise<UnlistenFn> {
  if (!isTauri()) return Promise.resolve(() => undefined);
  return listen<JobSnapshot>("job-updated", (event) => handler(event.payload));
}

export function onScanProgress(handler: (progress: ScanProgress) => void): Promise<UnlistenFn> {
  if (!isTauri()) return Promise.resolve(() => undefined);
  return listen<ScanProgress>("scan-progress", (event) => handler(event.payload));
}

export function onScanPreview(handler: (event: ScanPreviewEvent) => void): Promise<UnlistenFn> {
  if (!isTauri()) return Promise.resolve(() => undefined);
  return listen<ScanPreviewEvent>("scan-preview", (event) => handler(event.payload));
}

export async function chooseDirectory(defaultPath?: string): Promise<string | null> {
  if (!isTauri()) {
    throw new Error("目录选择器仅在桌面应用中可用，也可以直接输入完整路径。");
  }
  const selected = await open({
    directory: true,
    multiple: false,
    title: "选择保存位置",
    defaultPath: defaultPath?.trim() || undefined,
  });
  if (Array.isArray(selected)) return selected[0] ?? null;
  return selected ?? null;
}

export async function openLocalPath(path: string): Promise<void> {
  if (!isTauri()) {
    throw new Error("打开本地文件需要在桌面应用中进行。");
  }
  await call<void>("open_local_path", { path });
}

export async function openWebUrl(url: string): Promise<void> {
  if (isTauri()) {
    await call<void>("open_external_url", { url });
  } else {
    window.open(url, "_blank", "noopener,noreferrer");
  }
}
