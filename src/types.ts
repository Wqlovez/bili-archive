export interface Creator {
  mid: number;
  name: string;
  avatar: string;
  sign: string;
  fans?: number | null;
  videos?: number | null;
  official: string;
}

export type JobState =
  | "preview"
  | "incomplete"
  | "running"
  | "paused"
  | "waiting_resume"
  | "completed"
  | "partial"
  | "failed"
  | "restricted"
  | "cancelled"
  | "exported"
  | "manifest_pending"
  | "below_target";

export interface Job {
  jobId: string;
  uid: number;
  creatorName: string;
  creatorFace: string;
  year: number;
  month: number | null;
  startTs: number;
  endTs: number;
  root: string;
  rootId: number | null;
  state: JobState;
  scanComplete: boolean;
  issues: string | null;
  mode: string | null;
  minQuality: number;
  upgradeExisting: boolean;
  manifestPath: string | null;
  manifestVersion: number;
  manifestPending: boolean;
  lastError: string | null;
  reportedTotal: number;
  rawCount: number;
  ownCount: number;
  collabExcluded: number;
  pagesScanned: number;
  revision: number;
  canDelete: boolean;
  blockedReason: string | null;
  createdAt: number;
  updatedAt: number;
}

export interface PartView {
  cid: number;
  pIndex: number;
  partTitle: string;
  pageUrl: string;
  duration: number;
  status: string;
  error: string | null;
  retryCount: number;
  receivedBytes: number;
  totalBytes: number;
  relativePath: string | null;
  quality: string | null;
  mediaWidth: number | null;
  mediaHeight: number | null;
  videoCodec: string | null;
  audioCodec: string | null;
  fileSize: number | null;
  targetQuality: string | null;
  source: string | null;
  qualityNote: string | null;
  upgradeResult: string | null;
  videoFps: number | null;
  videoBitrate: number | null;
  audioBitrate: number | null;
}

export interface VideoView {
  bvid: string;
  title: string;
  pubdate: number;
  dateText: string;
  datetimeText: string;
  pageUrl: string;
  partCount: number;
  parseError: string | null;
  state: string;
  statusLabel: string;
  progress: number;
  completedParts: number;
  failedParts: number;
  restrictedParts: number;
  explanation: string;
  parts: PartView[];
  preview?: {
    state: "cached" | "pending" | "confirmed";
    verifiedAt: number | null;
    stale: boolean;
    reason: string | null;
  };
}

export interface Summary {
  totalParts: number;
  totalVideos: number;
  processedParts: number;
  doneParts: number;
  reusedParts: number;
  failedParts: number;
  restrictedParts: number;
  cancelledParts: number;
  pendingParts: number;
  activeIndex: number | null;
  activeBvid: string | null;
  activeCid: number | null;
  totalBytes: number;
  receivedBytes: number;
  speedBps: number;
  belowTargetParts: number;
}

export interface JobSnapshot {
  job: Job;
  videos: VideoView[];
  summary: Summary;
}

export interface JobOverview {
  job: Job;
  summary: Summary;
}

export interface DeleteJobRequest {
  jobId: string;
  revision: number;
}

export interface DeleteJobResult {
  deletedIds: string[];
}

export interface ScanProgress {
  scanId: string;
  stage: string;
  message: string;
  pagesScanned: number;
  reportedTotal: number;
  rawCount: number;
  verified: number;
  toVerify: number;
  included: number;
}

export interface ScanPreviewRow {
  bvid: string;
  title: string;
  pubdate: number;
  pageUrl: string;
  partCount: number;
  verifiedAt: number | null;
  state: "cached" | "pending" | "confirmed" | "removed";
  stale: boolean;
  reason: string | null;
}

export interface ScanPreviewEvent {
  scanId: string;
  seq: number;
  source: "cache" | "list" | "detail" | string;
  verifiedAt: number | null;
  rows: ScanPreviewRow[];
}

export interface Diagnostics {
  appVersion: string;
  dataDir: string;
  dbPath: string;
  ffmpegAvailable: boolean;
  ffmpegPath: string | null;
  ffprobePath: string | null;
  ffmpegVersion: string | null;
  ffprobeVersion: string | null;
  anonymousMode: boolean;
  notice: string;
}

export interface ToastMessage {
  id: number;
  kind: "error" | "success" | "info" | "warning";
  text: string;
}
