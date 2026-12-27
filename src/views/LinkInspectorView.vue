<script setup lang="ts">
import { computed, ref, shallowRef, watch } from "vue";
import BaseButton from "@/components/base/BaseButton.vue";
import LinkTable from "@/components/business/LinkTable.vue";
import { api } from "@/services/api";
import { normalizeAppError } from "@/services/tauri";
import type { BootstrapData, LinkRow } from "@/types/domain";
import { copyText } from "@/utils/format";

const props = defineProps<{ bootstrap: BootstrapData }>();
const emit = defineEmits<{
  status: [message: string];
  busy: [busy: boolean];
  refreshData: [];
  notify: [message: string, tone?: "info" | "success" | "warning" | "error"];
}>();

const rows = shallowRef<LinkRow[]>(props.bootstrap.links);
const selected = ref<LinkRow | null>(null);
const busy = ref(false);
const invalid = computed(() => rows.value.filter(row => row.state !== "有效").length);

watch(
  () => props.bootstrap.links,
  (links) => {
    rows.value = links;
  },
);

const detect = async (): Promise<void> => {
  const root = await api.chooseDirectory("选择要检测链接的目录");
  if (!root) return;
  busy.value = true;
  emit("busy", true);
  emit("status", `正在检测 ${root} 的直接子项…`);
  try {
    const found = await api.detectLinks(root);
    emit("notify", `检测完成：找到 ${found.length} 个链接。`, "success");
    emit("refreshData");
  } catch (error: unknown) {
    emit("notify", normalizeAppError(error).message, "error");
  } finally {
    busy.value = false;
    emit("busy", false);
  }
};

const openLink = async (row: LinkRow): Promise<void> => {
  try {
    await api.openPath(row.path, true);
  } catch (error: unknown) {
    emit("notify", normalizeAppError(error).message, "error");
  }
};

const copyLink = async (row: LinkRow): Promise<void> => {
  await copyText(`链接：${row.path}\n目标：${row.target}`);
  emit("notify", "链接信息已复制。", "success");
};
</script>

<template>
  <section class="view">
    <header class="page-header">
      <h1>链接检测</h1>
      <BaseButton icon="scan" variant="primary" :loading="busy" @click="detect">
        选择目录并检测
      </BaseButton>
    </header>
    <section class="content-panel panel">
      <header>
        <strong>链接记录</strong>
        <span class="badge">{{ rows.length }} 条</span>
        <span v-if="invalid" class="badge bad">{{ invalid }} 条异常</span>
        <span class="hint">仅检测所选目录的直接子项</span>
      </header>
      <LinkTable
        :rows="rows"
        :selected-path="selected?.path ?? null"
        @select="selected = $event"
        @open="openLink"
        @copy="copyLink"
      />
    </section>
  </section>
</template>

<style scoped>
.view {
  display: grid;
  height: 100%;
  grid-template-rows: auto minmax(0, 1fr);
  gap: var(--space-4);
  padding: 18px var(--space-5) var(--space-4);
}
.content-panel { display: grid; grid-template-rows: auto minmax(0, 1fr); }
.content-panel header {
  display: flex;
  gap: 10px;
  align-items: center;
  height: 53px;
  padding: 0 16px;
  border-bottom: 1px solid var(--border-subtle);
  font-size: var(--font-size-heading);
}
.hint { margin-left: auto; color: var(--text-secondary); font-size: 12px; }
</style>
