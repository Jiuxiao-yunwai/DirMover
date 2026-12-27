<script setup lang="ts">
import { onBeforeUnmount, onMounted, ref } from "vue";
import BaseButton from "@/components/base/BaseButton.vue";
import { api } from "@/services/api";
import { normalizeAppError } from "@/services/tauri";
import type { DriveInfo, FileUsage, MigrationPlan } from "@/types/domain";
import { formatBytes, formatInteger } from "@/utils/format";

const props = defineProps<{
  plans: Pick<MigrationPlan, "source" | "destination">[];
  recordId?: string;
}>();
const emit = defineEmits<{ ready: [valid: boolean] }>();
const checking = ref(false);
const progress = ref(0);
const errors = ref<string[]>([]);
const released = ref(0);
const drives = ref<{ root: string; free: number; after: number }[]>([]);
const detecting = ref(false);
const usage = ref<{ path: string; result?: FileUsage; error?: string }[]>([]);
let stopped = false;
onBeforeUnmount(() => { stopped = true; });

async function check() {
  if (checking.value || detecting.value) return;
  checking.value = true;
  emit("ready", false);
  errors.value = [];
  usage.value = [];
  drives.value = [];
  progress.value = 0;
  released.value = 0;
  const volumes = new Map<string, { drive: DriveInfo; delta: number; required: number; reserve: number }>();
  const volume = (drive: DriveInfo) => {
    const key = drive.root.toUpperCase();
    const value = volumes.get(key) ?? { drive, delta: 0, required: 0, reserve: 0 };
    volumes.set(key, value);
    return value;
  };
  for (const { source, destination } of props.plans) {
    if (stopped) return;
    try {
      if (!destination) throw new Error("请选择有效的目标位置。");
      const estimate = await api.estimateMigration({ source, destination }, props.recordId);
      volume(estimate.source).delta += estimate.releasedBytes;
      const target = volume(estimate.target);
      target.delta -= estimate.requiredBytes;
      target.required += estimate.requiredBytes;
      target.reserve = estimate.reserveBytes;
      released.value += estimate.releasedBytes;
    } catch (reason) {
      errors.value.push(source + " · " + normalizeAppError(reason).message);
    }
    progress.value++;
  }
  if (stopped) return;
  for (const { drive, delta, required, reserve } of volumes.values()) {
    // Never rely on space that another queued migration might release.
    const missing = required + reserve - drive.freeBytes;
    if (missing > 0) errors.value.push(drive.root + " 合计还差 " + formatBytes(missing) + "（含预留空间）");
    drives.value.push({ root: drive.root, free: drive.freeBytes, after: drive.freeBytes + delta });
  }
  checking.value = false;
  emit("ready", props.plans.length > 0 && errors.value.length === 0);
}
onMounted(check);

async function detect() {
  if (checking.value || detecting.value) return;
  detecting.value = true;
  emit("ready", false);
  usage.value = [];
  for (const { source: path } of props.plans) {
    if (stopped) return;
    try {
      usage.value.push({ path, result: await api.detectFileUsage(path) });
    } catch (reason) {
      usage.value.push({ path, error: normalizeAppError(reason).message });
    }
  }
  detecting.value = false;
  if (!stopped) emit("ready", props.plans.length > 0 && errors.value.length === 0);
}
</script>

<template>
  <section class="estimate" aria-live="polite">
    <div class="checks">
      <strong v-if="checking">正在预检 {{ progress }} / {{ plans.length }}</strong>
      <strong v-else-if="errors.length" class="warning">预检未通过</strong>
      <strong v-else>预检通过 · 预计释放 {{ formatBytes(released) }}</strong>
      <BaseButton size="small" :disabled="checking || detecting" @click="check">重新预检</BaseButton>
    </div>
    <p v-for="(message, i) in errors" :key="i" class="warning">{{ message }}</p>
    <template v-if="!checking && !errors.length">
      <small>已检查路径、目录权限、链接、可读性与目标盘空间。提交后会再次核对。</small>
      <div v-for="drive in drives" :key="drive.root">
        {{ drive.root }} 可用空间 {{ formatBytes(drive.free) }} → {{ formatBytes(drive.after) }}
      </div>
      <small>按清理完成后估算，压缩和硬链接可能影响结果。</small>
    </template>
    <div class="checks">
      <strong>文件占用</strong>
      <BaseButton size="small" :disabled="checking" :loading="detecting" @click="detect">
        {{ detecting ? "检测中 " + usage.length + " / " + plans.length : usage.length ? "重新检测占用" : "检测占用" }}
      </BaseButton>
    </div>
    <div v-for="item in usage" :key="item.path" class="usage">
      <small v-if="plans.length > 1">{{ item.path }}</small>
      <p v-if="item.error" class="warning">检测失败 · {{ item.error }}</p>
      <template v-else-if="item.result">
        <p>已检查 {{ formatInteger(item.result.files) }} 个文件<span v-if="item.result.skipped" class="warning">，跳过 {{ item.result.skipped }} 个链接或不可读项</span></p>
        <p v-if="!item.result.processes.length">未检测到占用进程</p>
        <p v-for="app in item.result.processes" :key="app.pid" class="warning">{{ app.name }} · PID {{ app.pid }}</p>
      </template>
    </div>
    <small>建议关闭相关程序后重新检测。部分占用可能无法识别，DirMover 不会结束进程。</small>
  </section>
</template>

<style scoped>
.checks {
  display: flex;
  align-items: center;
  justify-content: space-between;
  gap: var(--space-2);
}
.checks:not(:first-child) {
  margin-top: var(--space-2);
  padding-top: var(--space-2);
  border-top: 1px solid var(--border-strong);
}
.usage { font-size: var(--font-size-small); }
.estimate {
  display: grid;
  gap: var(--space-1);
  margin-top: var(--space-3);
  padding: var(--space-3);
  background: var(--accent-subtle);
  border-radius: var(--radius-medium);
  overflow-wrap: anywhere;
  font-variant-numeric: tabular-nums;
}
small { color: var(--text-secondary); }
.warning { color: var(--warning); }
</style>
