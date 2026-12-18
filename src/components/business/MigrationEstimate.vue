<script setup lang="ts">
import { onBeforeUnmount, onMounted, ref } from "vue";
import { api } from "@/services/api";
import { normalizeAppError } from "@/services/tauri";
import type { DriveInfo, MigrationPlan } from "@/types/domain";
import { formatBytes } from "@/utils/format";

const props = defineProps<{ plans: MigrationPlan[] }>();
const progress = ref(0);
const error = ref("");
const released = ref(0);
const drives = ref<{ root: string; free: number; after: number }[]>([]);
let stopped = false;
onBeforeUnmount(() => { stopped = true; });

onMounted(async () => {
  const volumes = new Map<string, { drive: DriveInfo; delta: number }>();
  const add = (drive: DriveInfo, delta: number) => {
    const key = drive.root.toUpperCase();
    volumes.set(key, { drive, delta: (volumes.get(key)?.delta ?? 0) + delta });
  };
  try {
    for (const plan of props.plans) {
      if (!plan.destination || stopped) return;
      const estimate = await api.estimateMigration({ source: plan.source, destination: plan.destination });
      if (stopped) return;
      add(estimate.source, estimate.releasedBytes);
      add(estimate.target, -estimate.requiredBytes);
      released.value += estimate.releasedBytes;
      progress.value++;
    }
    drives.value = Array.from(volumes.values(), ({ drive, delta }) => ({
      root: drive.root,
      free: drive.freeBytes,
      after: drive.freeBytes + delta,
    }));
  } catch (reason) {
    error.value = normalizeAppError(reason).message;
  }
});
</script>

<template>
  <section class="estimate" aria-live="polite">
    <span v-if="error" class="warning">无法完整估算 · {{ error }}</span>
    <span v-else-if="!drives.length">正在估算空间… {{ progress }} / {{ plans.length }}</span>
    <template v-else>
      <strong>预计释放 {{ formatBytes(released) }}</strong>
      <div v-for="drive in drives" :key="drive.root">
        {{ drive.root }} 可用空间 {{ formatBytes(drive.free) }} →
        <span v-if="drive.after < 0" class="warning">还差 {{ formatBytes(-drive.after) }}</span>
        <span v-else>{{ formatBytes(drive.after) }}</span>
      </div>
      <small>按清理完成后估算，压缩和硬链接可能影响结果。提交时会再次检查空间。</small>
    </template>
  </section>
</template>

<style scoped>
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
