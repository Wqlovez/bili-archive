<script setup lang="ts">
import { computed, nextTick, onBeforeUnmount, onMounted, ref, watch } from "vue";
import Avatar from "./Avatar.vue";
import { api, errText, openWebUrl } from "../api";
import { formatCount } from "../format";
import type { Creator } from "../types";

const props = withDefaults(defineProps<{ modelValue: Creator | null; disabled?: boolean }>(), {
  disabled: false,
});
const emit = defineEmits<{ (e: "update:modelValue", value: Creator | null): void }>();

const rootEl = ref<HTMLElement | null>(null);
const inputEl = ref<HTMLInputElement | null>(null);
const editing = ref(!props.modelValue);
const query = ref("");
const candidates = ref<Creator[]>([]);
const loading = ref(false);
const searched = ref(false);
const error = ref<string | null>(null);
const lastQuery = ref("");
const directLookup = ref(false);
const nameMode = ref(false);

const trimmedQuery = computed(() => query.value.trim());
const pureNumeric = computed(() => /^\d{1,20}$/.test(trimmedQuery.value));
const looksLikeSpaceUrl = computed(() => /space\.bilibili\.com\/\d+/i.test(trimmedQuery.value));
const showModeSwitch = computed(() => pureNumeric.value && !looksLikeSpaceUrl.value);

watch(
  () => props.modelValue,
  (value) => {
    if (value) {
      editing.value = false;
      candidates.value = [];
      error.value = null;
      searched.value = false;
    } else if (!editing.value) {
      editing.value = true;
      nextTick(() => inputEl.value?.focus());
    }
  },
  { immediate: true },
);

function startEdit() {
  if (props.disabled) return;
  editing.value = true;
  query.value = "";
  candidates.value = [];
  error.value = null;
  searched.value = false;
  nameMode.value = false;
  nextTick(() => inputEl.value?.focus());
}

function cancelEdit() {
  candidates.value = [];
  error.value = null;
  searched.value = false;
  query.value = "";
  if (props.modelValue) editing.value = false;
}

function parseUid(text: string): number | null {
  const urlMatch = text.match(/(?:space\.bilibili\.com\/|bilibili\.com\/space\/)(\d{1,20})/i);
  if (urlMatch) return Number(urlMatch[1]);
  const uidPrefix = text.match(/^uid[\s:：#-]*(\d{1,20})$/i);
  if (uidPrefix) return Number(uidPrefix[1]);
  if (!nameMode.value && /^\d{1,20}$/.test(text)) return Number(text);
  return null;
}

function normalized(value: string): string {
  return value.trim().replace(/\s+/g, " ").toLocaleLowerCase();
}

function exactLabel(c: Creator): string {
  if (directLookup.value) return "UID 精确解析";
  return normalized(c.name) === normalized(lastQuery.value) ? "精确匹配" : "";
}

async function runSearch() {
  if (props.disabled || loading.value) return;
  const text = query.value.trim();
  if (!text) {
    error.value = "请输入 UP 主昵称、UID 或空间链接";
    candidates.value = [];
    searched.value = true;
    return;
  }
  loading.value = true;
  error.value = null;
  candidates.value = [];
  searched.value = false;
  lastQuery.value = text;
  const uid = parseUid(text);
  directLookup.value = uid !== null;
  try {
    if (uid !== null) {
      if (!Number.isSafeInteger(uid) || uid <= 0) throw new Error("这个 UID 看起来无效，请输入正整数 UID");
      const creator = await api.resolveCreator(uid);
      candidates.value = [creator];
      if (props.modelValue) editing.value = true;
    } else {
      candidates.value = await api.searchCreator(text);
    }
    searched.value = true;
  } catch (e) {
    error.value = errText(e);
    searched.value = true;
  } finally {
    loading.value = false;
  }
}

function selectCandidate(c: Creator) {
  if (props.disabled) return;
  emit("update:modelValue", { ...c });
  editing.value = false;
  candidates.value = [];
  error.value = null;
  searched.value = false;
  query.value = "";
}

function clearSelection() {
  if (props.disabled) return;
  emit("update:modelValue", null);
  editing.value = true;
  query.value = "";
  candidates.value = [];
  error.value = null;
  searched.value = false;
  nextTick(() => inputEl.value?.focus());
}

function setMode(value: boolean) {
  nameMode.value = value;
  candidates.value = [];
  error.value = null;
  searched.value = false;
  nextTick(() => inputEl.value?.focus());
}

async function openSpace(c: Creator) {
  try {
    await openWebUrl(`https://space.bilibili.com/${c.mid}`);
  } catch {
    // Ignore external opener failure; the UID remains visible for manual opening.
  }
}

function onDocumentPointerDown(event: PointerEvent) {
  if (!rootEl.value) return;
  if (!rootEl.value.contains(event.target as Node)) {
    candidates.value = [];
    error.value = null;
    searched.value = false;
    if (props.modelValue) editing.value = false;
  }
}

function onEscape() {
  if (candidates.value.length || error.value) {
    candidates.value = [];
    error.value = null;
    searched.value = false;
  } else {
    cancelEdit();
  }
}

onMounted(() => document.addEventListener("pointerdown", onDocumentPointerDown));
onBeforeUnmount(() => document.removeEventListener("pointerdown", onDocumentPointerDown));
</script>

<template>
  <div ref="rootEl" class="creator-picker">
    <div
      v-if="!editing && modelValue"
      class="creator-card"
      :class="{ disabled }"
      role="button"
      tabindex="0"
      :aria-label="`已确认 UP 主 ${modelValue.name}，UID ${modelValue.mid}。点击更换`"
      @click="startEdit"
      @keydown.enter.prevent="startEdit"
      @keydown.space.prevent="startEdit"
    >
      <Avatar :name="modelValue.name" :src="modelValue.avatar" :size="42" />
      <div class="creator-main">
        <span class="creator-name">{{ modelValue.name }}</span>
        <span v-if="modelValue.official" class="creator-official" :title="modelValue.official">
          <svg viewBox="0 0 16 16" width="12" height="12" aria-hidden="true"><path d="m8 1.6 1.8 1.2 2.1-.2.8 2 1.8 1.2-.6 2.1.6 2.1-1.8 1.2-.8 2-2.1-.2L8 14.4l-1.8-1.2-2.1.2-.8-2L1.5 10l.6-2.1L1.5 5.8l1.8-1.2.8-2 2.1.2L8 1.6Z" fill="#2d6be8" /><path d="m5.2 8 1.8 1.8 3.8-3.8" fill="none" stroke="#fff" stroke-width="1.4" stroke-linecap="round" stroke-linejoin="round" /></svg>
          {{ modelValue.official }}
        </span>
      </div>
      <span class="creator-uid">UID {{ modelValue.mid }}</span>
      <span class="creator-change" aria-hidden="true">{{ disabled ? "" : "更换" }}</span>
    </div>

    <template v-else>
      <div class="creator-input-wrap" :class="{ 'has-error': !!error }">
        <svg class="search-leading" viewBox="0 0 24 24" width="19" height="19" fill="none" stroke="currentColor" stroke-width="1.9" stroke-linecap="round" aria-hidden="true">
          <circle cx="10.7" cy="10.7" r="6.4" />
          <path d="m15.6 15.6 4.3 4.3" />
        </svg>
        <input
          ref="inputEl"
          v-model="query"
          class="creator-input"
          type="text"
          autocomplete="off"
          spellcheck="false"
          :disabled="disabled"
          placeholder="搜索 UP 主，或粘贴 UID / 空间链接"
          aria-label="搜索 UP 主、输入 UID 或空间链接"
          :aria-expanded="candidates.length > 0 || !!error"
          aria-controls="creator-candidates"
          @keydown.enter.prevent="runSearch"
          @keydown.esc.prevent="onEscape"
        />
        <button v-if="modelValue" class="clear-edit" type="button" title="返回已确认账号" aria-label="返回已确认账号" @click="cancelEdit">
          <svg viewBox="0 0 16 16" width="13" height="13" aria-hidden="true"><path d="m4 4 8 8m0-8-8 8" fill="none" stroke="currentColor" stroke-width="1.4" stroke-linecap="round" /></svg>
        </button>
        <button class="search-trigger" type="button" :disabled="disabled || loading" @click="runSearch">
          <span v-if="loading" class="mini-spinner" aria-hidden="true"></span>
          {{ loading ? "查找中" : "查找" }}
        </button>
      </div>
      <div v-if="showModeSwitch" class="mode-row">
        <span class="mode-hint">纯数字输入：</span>
        <button type="button" class="mode-pill" :class="{ active: !nameMode }" @click="setMode(false)">按 UID 查找</button>
        <button type="button" class="mode-pill" :class="{ active: nameMode }" @click="setMode(true)">按昵称查找</button>
        <span class="mode-tip">{{ nameMode ? "将把数字当作昵称搜索" : "不会自动当作昵称" }}</span>
      </div>
    </template>

    <div v-if="editing && (loading || error || (searched && (candidates.length > 0 || lastQuery)))" id="creator-candidates" class="candidate-popover" role="listbox" aria-label="候选 UP 主">
      <div v-if="loading" class="candidate-loading"><span class="mini-spinner large" aria-hidden="true"></span>正在向 B 站查询候选账号…</div>
      <div v-else-if="error" class="candidate-message error">
        <svg viewBox="0 0 24 24" width="25" height="25" fill="none" stroke="currentColor" stroke-width="1.8" aria-hidden="true"><path d="M12 3.5 21 19H3L12 3.5Z" stroke-linejoin="round" /><path d="M12 9v5m0 2.6v.2" stroke-linecap="round" /></svg>
        <div>
          <strong>没有完成查询</strong>
          <p>{{ error }}</p>
          <button type="button" class="text-button" @click="runSearch">重试</button>
        </div>
      </div>
      <div v-else-if="candidates.length === 0" class="candidate-message">
        <div>
          <strong>没有找到匹配账号</strong>
          <p v-if="directLookup">请检查 UID 是否正确；如果账号已注销或被封禁，可能无法显示。</p>
          <p v-else>可以换一个关键词，或直接粘贴 UID、<code>space.bilibili.com/UID</code> 空间链接。</p>
        </div>
      </div>
      <template v-else>
        <div v-for="c in candidates" :key="c.mid" class="candidate-row" :class="{ exact: !!exactLabel(c) }" role="option" tabindex="0" :aria-label="`确认账号 ${c.name}，UID ${c.mid}`" @click="selectCandidate(c)" @keydown.enter.prevent="selectCandidate(c)">
          <Avatar :name="c.name" :src="c.avatar" :size="40" />
          <div class="candidate-body">
            <div class="candidate-top">
              <span class="candidate-name">{{ c.name }}</span>
              <span v-if="exactLabel(c)" class="exact-badge">{{ exactLabel(c) }}</span>
            </div>
            <div class="candidate-meta">
              <span>UID {{ c.mid }}</span>
              <span v-if="c.fans != null">{{ formatCount(c.fans) }} 粉丝</span>
              <span v-if="c.videos != null">{{ formatCount(c.videos) }} 个投稿</span>
            </div>
            <div v-if="c.official || c.sign" class="candidate-sub">
              <span v-if="c.official" class="official-inline">{{ c.official }}</span>
              <span v-if="c.sign" class="sign-text">{{ c.sign }}</span>
            </div>
          </div>
          <div class="candidate-side">
            <button type="button" class="space-link" title="在浏览器打开空间核对" @click.stop="openSpace(c)">空间 ↗</button>
            <span class="confirm-text">确认选择</span>
          </div>
        </div>
        <div class="candidate-foot">
          <span v-if="directLookup">已按 UID 精确解析；仍需要你点击候选确认，不会自动选中。</span>
          <span v-else>请人工确认头像、昵称与 UID；程序不会自动选中搜索结果的第一名。</span>
        </div>
      </template>
    </div>
  </div>
</template>

<style scoped>
.creator-picker { position: relative; min-width: 0; }
.creator-card {
  display: flex;
  align-items: center;
  gap: 11px;
  height: 58px;
  padding: 0 15px 0 11px;
  background: #fff;
  border: 1px solid var(--field-border);
  border-radius: 12px;
  cursor: pointer;
  transition: border-color 0.16s ease, box-shadow 0.16s ease;
  outline: none;
}
.creator-card:hover:not(.disabled) { border-color: #95b3ee; box-shadow: 0 0 0 3px rgba(42, 103, 232, 0.07); }
.creator-card:focus-visible { border-color: var(--blue); box-shadow: var(--focus-ring); }
.creator-card.disabled { cursor: default; background: #f8faff; }
.creator-main { display: flex; flex-direction: column; gap: 2px; min-width: 0; flex: 1; }
.creator-name { font-size: 18px; line-height: 24px; font-weight: 650; color: #1b2943; overflow: hidden; text-overflow: ellipsis; white-space: nowrap; }
.creator-official { display: inline-flex; align-items: center; gap: 4px; color: #4770b9; font-size: 11px; line-height: 15px; overflow: hidden; text-overflow: ellipsis; white-space: nowrap; max-width: 100%; }
.creator-uid { color: #6f7e96; font-size: 15px; white-space: nowrap; letter-spacing: 0.1px; font-variant-numeric: tabular-nums; flex: 0 0 auto; }
.creator-change { font-size: 12px; color: #2c67df; border-left: 1px solid #e4eaf3; padding-left: 10px; margin-left: 1px; min-width: 0; flex: 0 0 auto; }
.creator-change:empty { display: none; }
.creator-input-wrap {
  display: flex;
  align-items: center;
  height: 58px;
  padding: 0 8px 0 14px;
  background: #fff;
  border: 1.5px solid #b7cdf4;
  border-radius: 12px;
  box-shadow: 0 0 0 3px rgba(42, 103, 232, 0.08);
  transition: border-color 0.16s, box-shadow 0.16s;
}
.creator-input-wrap:focus-within { border-color: var(--blue); box-shadow: var(--focus-ring); }
.creator-input-wrap.has-error { border-color: #e6a047; box-shadow: 0 0 0 3px rgba(230, 160, 71, 0.1); }
.search-leading { color: #8493aa; flex: 0 0 auto; margin-right: 8px; }
.creator-input { flex: 1; min-width: 0; height: 52px; border: 0; outline: 0; background: transparent; font: inherit; font-size: 16px; color: #1c2a44; }
.creator-input::placeholder { color: #8998ae; font-size: 15px; }
.creator-input:disabled { color: #8b98ad; }
.clear-edit { width: 27px; height: 27px; border: 0; border-radius: 50%; background: #eef2f8; color: #728098; display: inline-flex; align-items: center; justify-content: center; cursor: pointer; flex: 0 0 auto; }
.clear-edit:hover { background: #e2e9f5; color: #34435d; }
.search-trigger { height: 36px; min-width: 59px; padding: 0 12px; margin-left: 5px; border: 0; border-radius: 9px; background: #edf3ff; color: #1e5edc; font: inherit; font-size: 14px; font-weight: 650; cursor: pointer; display: inline-flex; align-items: center; justify-content: center; gap: 6px; white-space: nowrap; flex: 0 0 auto; }
.search-trigger:hover:not(:disabled) { background: #e0ebff; }
.search-trigger:disabled { opacity: 0.7; cursor: default; }
.mode-row { display: flex; align-items: center; flex-wrap: wrap; gap: 5px; margin-top: 7px; padding: 0 2px; font-size: 12px; color: #76859b; }
.mode-pill { border: 1px solid #dce5f2; border-radius: 999px; background: #fff; color: #687992; padding: 2px 9px; font: inherit; cursor: pointer; }
.mode-pill.active { background: #e9f1ff; border-color: #abc5f4; color: #1e5edc; font-weight: 650; }
.mode-tip { margin-left: 4px; color: #8a97aa; }
.candidate-popover {
  position: absolute;
  left: 0;
  top: calc(100% + 8px);
  width: min(560px, calc(100vw - 68px));
  max-height: 380px;
  overflow-y: auto;
  background: #fff;
  border: 1px solid #d7e2f2;
  border-radius: 13px;
  box-shadow: 0 14px 38px rgba(27, 55, 107, 0.16), 0 2px 6px rgba(27, 55, 107, 0.06);
  z-index: 60;
  padding: 6px;
  overscroll-behavior: contain;
}
.candidate-loading { display: flex; align-items: center; gap: 10px; padding: 22px 16px; color: #61728e; font-size: 14px; }
.candidate-message { display: flex; align-items: flex-start; gap: 10px; padding: 16px 14px; color: #7a5a2e; font-size: 13px; line-height: 1.6; }
.candidate-message.error svg { flex: 0 0 auto; margin-top: 1px; color: #c6842f; }
.candidate-message strong { display: block; color: #4c3c24; font-size: 14px; margin-bottom: 2px; }
.candidate-message p { margin: 0; }
.candidate-message code { background: #f3f6fb; border-radius: 4px; padding: 1px 4px; font-size: 12px; }
.text-button { border: 0; background: transparent; color: #1f5edc; padding: 4px 0 0; font: inherit; font-weight: 650; cursor: pointer; }
.candidate-row { display: flex; align-items: flex-start; gap: 10px; padding: 10px 10px; border-radius: 10px; cursor: pointer; outline: none; transition: background 0.12s ease; }
.candidate-row:hover, .candidate-row:focus-visible { background: #f3f7ff; }
.candidate-row.exact { background: #edf4ff; box-shadow: inset 3px 0 0 #2a67e8; }
.candidate-row.exact:hover, .candidate-row.exact:focus-visible { background: #e8f1ff; }
.candidate-body { flex: 1; min-width: 0; }
.candidate-top { display: flex; align-items: center; flex-wrap: wrap; gap: 6px; }
.candidate-name { font-size: 15px; font-weight: 650; color: #1c2b45; overflow-wrap: anywhere; }
.exact-badge { display: inline-block; border-radius: 5px; padding: 1px 6px; background: #2564e8; color: #fff; font-size: 10.5px; font-weight: 650; line-height: 17px; }
.candidate-meta { display: flex; flex-wrap: wrap; gap: 0 10px; margin-top: 2px; color: #6a7a92; font-size: 12px; font-variant-numeric: tabular-nums; }
.candidate-sub { display: flex; flex-wrap: wrap; gap: 2px 8px; margin-top: 3px; color: #7b899e; font-size: 11.5px; line-height: 16px; }
.official-inline { color: #4070c8; max-width: 100%; overflow: hidden; text-overflow: ellipsis; white-space: nowrap; }
.sign-text { overflow: hidden; text-overflow: ellipsis; white-space: nowrap; max-width: 100%; flex: 1; min-width: 0; }
.candidate-side { display: flex; flex-direction: column; align-items: flex-end; gap: 6px; flex: 0 0 auto; padding-top: 1px; }
.space-link { border: 0; background: transparent; color: #5f76a0; padding: 1px 2px; font: inherit; font-size: 11.5px; cursor: pointer; }
.space-link:hover { color: #1f5edc; }
.confirm-text { color: #2963de; font-size: 11.5px; font-weight: 650; }
.candidate-foot { border-top: 1px solid #eef2f8; margin-top: 3px; padding: 9px 12px 6px; color: #7d8ca1; font-size: 11.5px; line-height: 1.5; }
.mini-spinner { width: 13px; height: 13px; border: 2px solid currentColor; border-right-color: transparent; border-radius: 50%; display: inline-block; animation: spin 0.8s linear infinite; flex: 0 0 auto; }
.mini-spinner.large { width: 18px; height: 18px; color: #2a67e8; }
@keyframes spin { to { transform: rotate(360deg); } }
@media (prefers-reduced-motion: reduce) { .mini-spinner { animation-duration: 2.5s; } }
</style>
