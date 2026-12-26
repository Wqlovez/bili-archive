<script setup lang="ts">
import { computed, ref, watch } from "vue";

const props = withDefaults(
  defineProps<{
    name: string;
    src?: string;
    size?: number;
    rounded?: "circle" | "square";
  }>(),
  { src: "", size: 40, rounded: "circle" },
);

const failed = ref(false);
watch(
  () => props.src,
  () => {
    failed.value = false;
  },
);

const showImage = computed(() => Boolean(props.src) && !failed.value);
const initial = computed(() => Array.from((props.name || "U").trim())[0] ?? "U");
const hue = computed(() => {
  let h = 0;
  for (const ch of `${props.name}${props.src}`) h = (h * 31 + ch.codePointAt(0)!) % 360;
  return h;
});
const fallbackStyle = computed(() => ({
  width: `${props.size}px`,
  height: `${props.size}px`,
  fontSize: `${Math.max(12, props.size * 0.4)}px`,
  background: `linear-gradient(140deg, hsl(${hue.value} 48% 66%), hsl(${(hue.value + 38) % 360} 44% 43%))`,
  borderRadius: props.rounded === "circle" ? "50%" : `${Math.round(props.size * 0.25)}px`,
}));
const imgStyle = computed(() => ({
  width: `${props.size}px`,
  height: `${props.size}px`,
  borderRadius: props.rounded === "circle" ? "50%" : `${Math.round(props.size * 0.25)}px`,
}));
</script>

<template>
  <img
    v-if="showImage"
    class="avatar-img"
    :src="src"
    :alt="`${name} 的头像`"
    :style="imgStyle"
    referrerpolicy="no-referrer"
    loading="lazy"
    @error="failed = true"
  />
  <span v-else class="avatar-fallback" :style="fallbackStyle" aria-hidden="true">{{ initial }}</span>
</template>

<style scoped>
.avatar-img,
.avatar-fallback {
  flex: 0 0 auto;
  display: inline-flex;
  align-items: center;
  justify-content: center;
  object-fit: cover;
  overflow: hidden;
  background: #e8eef8;
  box-shadow: inset 0 0 0 1px rgba(20, 44, 87, 0.08);
  user-select: none;
}
.avatar-fallback {
  color: #fff;
  font-weight: 700;
  letter-spacing: 0;
  line-height: 1;
}
</style>
