<script setup lang="ts">
import { nextTick, onBeforeUnmount, onMounted, ref, watch } from "vue";
import { api, errText, openLocalPath } from "../api";
import type { Diagnostics } from "../types";

const props = defineProps<{ open: boolean; minQuality: number; upgradeExisting: boolean }>();
const emit = defineEmits<{
  (e: "close"): void;
  (e: "notify", payload: { kind: "error" | "success" | "info" | "warning"; text: string }): void;
  (e: "quality-change", payload: { minQuality: number; upgradeExisting: boolean }): void;
}>();

const qualityMin = ref(props.minQuality);
const qualityUpgrade = ref(props.upgradeExisting);
watch(() => props.minQuality, (value) => { qualityMin.value = value; });
watch(() => props.upgradeExisting, (value) => { qualityUpgrade.value = value; });

function commitQuality() {
  emit("quality-change", { minQuality: qualityMin.value, upgradeExisting: qualityUpgrade.value });
  emit("notify", { kind: "info", text: `画质设置已保存：${qualityMin.value === 0 ? "最高可用" : `至少 ${qualityMin.value}P`}，升级已有视频：${qualityUpgrade.value ? "开启" : "关闭"}（对新开始的任务生效）` });
}

const diagnostics = ref<Diagnostics | null>(null);
const loading = ref(false);
const error = ref<string | null>(null);
const closeButton = ref<HTMLButtonElement | null>(null);

async function load() {
  loading.value = true;
  error.value = null;
  try {
    diagnostics.value = await api.getDiagnostics();
  } catch (e) {
    error.value = errText(e);
  } finally {
    loading.value = false;
  }
}

watch(
  () => props.open,
  async (open) => {
    if (open) {
      await load();
      await nextTick();
      closeButton.value?.focus();
    }
  },
);

async function revealDataDir() {
  const dir = diagnostics.value?.dataDir;
  if (!dir) return;
  try {
    await openLocalPath(dir);
  } catch (e) {
    emit("notify", { kind: "error", text: `无法打开数据目录：${errText(e)}` });
  }
}

function onKeydown(event: KeyboardEvent) {
  if (event.key === "Escape" && props.open) emit("close");
}
onMounted(() => window.addEventListener("keydown", onKeydown));
onBeforeUnmount(() => window.removeEventListener("keydown", onKeydown));
</script>

<template>
  <Teleport to="body">
    <Transition name="dialog">
      <div v-if="open" class="dialog-backdrop" @mousedown.self="emit('close')">
        <section class="settings-dialog" role="dialog" aria-modal="true" aria-labelledby="settings-title">
          <header class="dialog-head">
            <div>
              <span class="eyebrow">应用信息与接入诊断</span>
              <h2 id="settings-title">设置</h2>
            </div>
            <button ref="closeButton" class="dialog-close" type="button" aria-label="关闭设置" title="关闭" @click="emit('close')">
              <svg viewBox="0 0 18 18" width="16" height="16" aria-hidden="true"><path d="m4.5 4.5 9 9m0-9-9 9" fill="none" stroke="currentColor" stroke-width="1.5" stroke-linecap="round" /></svg>
            </button>
          </header>

          <div class="dialog-body">
            <section class="settings-section access-section">
              <div class="access-heading">
                <span class="shield" aria-hidden="true">
                  <svg viewBox="0 0 24 24" width="23" height="23" fill="none" stroke="currentColor" stroke-width="1.7" stroke-linejoin="round"><path d="M12 3.2 19.3 6v5.5c0 4.2-2.8 7.5-7.3 9.3-4.5-1.8-7.3-5.1-7.3-9.3V6L12 3.2Z" /><path d="m8.4 11.8 2.5 2.5 4.7-5" stroke-linecap="round" stroke-linejoin="round" /></svg>
                </span>
                <div>
                  <h3>接入方式：B 站公开匿名访问</h3>
                  <p>与普通未登录浏览器一样领取匿名访客身份、请求公开 Web 接口；不读取浏览器凭据。</p>
                </div>
                <span class="mode-tag">匿名模式</span>
              </div>
              <ul class="settings-list">
                <li>仅调用账号搜索、投稿列表、稿件详情／分 P、播放地址等公开接口。</li>
                <li>不保存 Cookie、登录令牌或临时媒体下载地址；数据库与 Excel 只存投稿页面链接。</li>
                <li>平台要求验证、限流或无权限时会提示并暂停，不会尝试绕过验证码、付费限制或 DRM。</li>
                <li>当前仅能获取匿名可列出的公开投稿与匿名可播放的清晰度；授权登录接入尚未启用。</li>
              </ul>
            </section>

            <section class="settings-section quality-section">
              <h3>下载画质</h3>
              <label class="quality-row" for="quality-min">
                <span>最低画质</span>
                <select id="quality-min" v-model.number="qualityMin" @change="commitQuality">
                  <option :value="0">最高可用（不设下限）</option>
                  <option :value="720">至少 720P</option>
                  <option :value="1080">至少 1080P</option>
                  <option :value="2160">至少 4K</option>
                </select>
              </label>
              <label class="quality-check">
                <input v-model="qualityUpgrade" type="checkbox" @change="commitQuality" />
                <span>检查并升级已有视频（重新解析可用画质；仅明确提升时替换，新文件通过校验前保留原版）</span>
              </label>
              <p class="license-note">默认「最高可用」：同一分 P 同时比较 HTML5 直连 MP4 与 DASH，按实测分辨率、帧率、编码与音轨选择。未知帧率或码率不冒充已核实；未达到所选下限时会保留文件并标记「未达画质下限」，不会显示全部完成。当前为匿名模式，未接入登录授权，4K/会员专属不在可保证范围。</p>
            </section>

            <section class="settings-section">
              <h3>媒体处理工具</h3>
              <div v-if="loading" class="diag-line muted">正在检查随附的 FFmpeg 与 ffprobe…</div>
              <div v-else-if="error" class="diag-line bad">诊断信息读取失败：{{ error }}</div>
              <template v-else-if="diagnostics">
                <div class="tool-status" :class="diagnostics.ffmpegAvailable ? 'ok' : 'bad'">
                  <span class="dot" aria-hidden="true"></span>
                  {{ diagnostics.ffmpegAvailable ? "FFmpeg 与 ffprobe 已就绪，可封装并校验 MP4" : "未找到 FFmpeg / ffprobe，仅可导出清单" }}
                </div>
                <div v-if="diagnostics.ffmpegAvailable" class="tool-lines">
                  <div><span>FFmpeg</span><code :title="diagnostics.ffmpegVersion || ''">{{ diagnostics.ffmpegVersion || "版本未知" }}</code></div>
                  <div><span>ffprobe</span><code :title="diagnostics.ffprobeVersion || ''">{{ diagnostics.ffprobeVersion || "版本未知" }}</code></div>
                </div>
                <p class="license-note">随附的 FFmpeg 9.1 essentials 来自 gyan.dev，按 GPL v3 分发；许可证与构建说明已随安装包附上。下载时只复制轨道，不重新编码。</p>
              </template>
            </section>

            <section class="settings-section">
              <h3>本地数据</h3>
              <div v-if="diagnostics" class="path-block">
                <div>
                  <span>数据目录</span>
                  <code :title="diagnostics.dataDir">{{ diagnostics.dataDir }}</code>
                </div>
                <div>
                  <span>任务数据库</span>
                  <code :title="diagnostics.dbPath">{{ diagnostics.dbPath }}</code>
                </div>
              </div>
              <div v-else class="diag-line muted">{{ loading ? "读取中…" : "暂无数据" }}</div>
              <button class="secondary-small" type="button" :disabled="!diagnostics" @click="revealDataDir">打开数据目录</button>
              <p class="license-note">任务、断点与文件索引保存在当前 Windows 用户的本地应用数据目录；视频与 Excel 清单位于你选择的保存位置。</p>
            </section>
          </div>

          <footer class="dialog-foot">
            <span class="version">帧匣 FrameDock · B 站批量下载器 · v{{ diagnostics?.appVersion || "0.1.0" }}</span>
            <button class="primary-small" type="button" @click="emit('close')">关闭</button>
          </footer>
        </section>
      </div>
    </Transition>
  </Teleport>
</template>

<style scoped>
.quality-row { display: flex; align-items: center; justify-content: space-between; gap: 16px; margin: 8px 0 12px; font-size: 13px; color: #33415c; }
.quality-row select { min-width: 210px; padding: 7px 10px; border: 1px solid #d8e0ea; border-radius: 8px; background: #fff; color: #1d2c42; }
.quality-check { display: flex; gap: 9px; align-items: flex-start; font-size: 13px; line-height: 1.55; color: #33415c; }
.quality-check input { margin-top: 3px; }
.dialog-backdrop { position: fixed; inset: 0; background: rgba(19, 34, 61, 0.34); backdrop-filter: blur(3px); display: flex; align-items: center; justify-content: center; z-index: 100; padding: 28px; }
.settings-dialog { width: min(700px, 100%); max-height: min(730px, calc(100vh - 56px)); background: #fff; border-radius: 18px; box-shadow: 0 26px 70px rgba(18, 38, 77, 0.25), 0 4px 14px rgba(18, 38, 77, 0.1); display: flex; flex-direction: column; overflow: hidden; border: 1px solid rgba(255, 255, 255, 0.7); }
.dialog-head { display: flex; justify-content: space-between; align-items: flex-start; padding: 22px 26px 16px; border-bottom: 1px solid #edf1f7; }
.eyebrow { display: block; font-size: 11.5px; letter-spacing: 0.8px; color: #8191a9; margin-bottom: 2px; }
.dialog-head h2 { margin: 0; font-size: 22px; line-height: 30px; color: #1c2a44; font-weight: 700; }
.dialog-close { width: 34px; height: 34px; border: 0; border-radius: 9px; background: #f4f7fb; color: #5d6d85; display: inline-flex; align-items: center; justify-content: center; cursor: pointer; }
.dialog-close:hover { background: #e9eff8; color: #253750; }
.dialog-body { overflow-y: auto; padding: 6px 26px 8px; }
.settings-section { padding: 16px 0 15px; border-bottom: 1px solid #eef2f8; }
.settings-section:last-child { border-bottom: 0; }
.settings-section h3 { margin: 0 0 9px; font-size: 15px; font-weight: 650; color: #243650; }
.access-section { padding-top: 18px; }
.access-heading { display: flex; align-items: flex-start; gap: 11px; }
.shield { width: 37px; height: 37px; border-radius: 11px; background: #e6f5ed; color: #109966; display: inline-flex; align-items: center; justify-content: center; flex: 0 0 auto; }
.access-heading h3 { margin: 1px 0 3px; font-size: 16px; }
.access-heading p { margin: 0; font-size: 12.5px; line-height: 1.65; color: #7b8aa0; }
.mode-tag { flex: 0 0 auto; margin-left: auto; background: #edf6f1; color: #13845d; font-size: 11.5px; font-weight: 650; border-radius: 999px; padding: 4px 9px; white-space: nowrap; }
.settings-list { margin: 11px 0 0 48px; padding: 0 0 0 16px; color: #63748e; font-size: 12.5px; line-height: 1.85; }
.settings-list li { padding-left: 1px; }
.settings-list li::marker { color: #4c77d5; }
.diag-line { font-size: 13px; line-height: 1.7; }
.diag-line.muted { color: #8090a7; }
.diag-line.bad { color: #ad4e41; }
.tool-status { display: flex; align-items: center; gap: 8px; font-size: 13.5px; font-weight: 600; padding: 9px 11px; border-radius: 9px; }
.tool-status.ok { color: #117b59; background: #edf8f3; }
.tool-status.bad { color: #a5493c; background: #fff2ef; }
.tool-status .dot { width: 7px; height: 7px; border-radius: 50%; background: currentColor; flex: 0 0 auto; }
.tool-lines { margin-top: 9px; display: flex; flex-direction: column; gap: 4px; }
.tool-lines > div { display: flex; align-items: center; gap: 12px; }
.tool-lines span { flex: 0 0 50px; color: #7e8da2; font-size: 12px; }
.tool-lines code { flex: 1; min-width: 0; background: #f5f8fc; border: 1px solid #e6edf6; padding: 4px 8px; border-radius: 6px; font-family: "Cascadia Code", Consolas, monospace; font-size: 11.5px; color: #3c5374; overflow: hidden; text-overflow: ellipsis; white-space: nowrap; }
.license-note { margin: 9px 0 0; font-size: 12px; line-height: 1.75; color: #8795a9; }
.path-block { display: flex; flex-direction: column; gap: 6px; margin-bottom: 10px; }
.path-block > div { display: flex; align-items: center; gap: 10px; }
.path-block span { flex: 0 0 66px; color: #7d8da4; font-size: 12px; }
.path-block code { flex: 1; min-width: 0; color: #526783; font-family: "Cascadia Code", Consolas, monospace; font-size: 11.5px; background: #f5f8fc; border: 1px solid #e6edf6; border-radius: 6px; padding: 4px 8px; overflow: hidden; text-overflow: ellipsis; white-space: nowrap; }
.secondary-small { height: 33px; padding: 0 13px; border: 1px solid #d4e0f0; border-radius: 8px; background: #fff; color: #2a5fc6; font: inherit; font-size: 12.5px; font-weight: 600; cursor: pointer; }
.secondary-small:hover:not(:disabled) { background: #f4f8ff; border-color: #afc6ef; }
.secondary-small:disabled { opacity: 0.5; cursor: default; }
.dialog-foot { flex: 0 0 auto; display: flex; align-items: center; justify-content: space-between; gap: 20px; padding: 13px 26px 15px; border-top: 1px solid #edf1f7; background: #fbfcff; }
.version { color: #8d9baf; font-size: 12px; }
.primary-small { height: 34px; min-width: 76px; padding: 0 18px; border: 0; border-radius: 8px; background: #2464e8; color: #fff; font: inherit; font-size: 13.5px; font-weight: 600; cursor: pointer; }
.primary-small:hover { background: #1b57d3; }
.dialog-enter-active, .dialog-leave-active { transition: opacity 0.16s ease; }
.dialog-enter-active .settings-dialog, .dialog-leave-active .settings-dialog { transition: transform 0.16s ease, opacity 0.16s ease; }
.dialog-enter-from, .dialog-leave-to { opacity: 0; }
.dialog-enter-from .settings-dialog, .dialog-leave-to .settings-dialog { transform: translateY(8px) scale(0.985); opacity: 0; }
@media (prefers-reduced-motion: reduce) { .dialog-enter-active, .dialog-leave-active, .dialog-enter-active .settings-dialog, .dialog-leave-active .settings-dialog { transition: none; } }
</style>
