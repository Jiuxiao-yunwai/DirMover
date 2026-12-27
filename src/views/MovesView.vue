<script setup lang="ts">
import { computed, ref, shallowRef, watch } from "vue";
import { getCurrentWindow } from "@tauri-apps/api/window";
import BaseButton from "@/components/base/BaseButton.vue";
import BaseDialog from "@/components/base/BaseDialog.vue";
import TaskProgress from "@/components/business/TaskProgress.vue";
import { mergeTaskState } from "@/utils/taskState";
import MoveTable from "@/components/business/MoveTable.vue";
import MoveRepairDialog from "@/components/business/MoveRepairDialog.vue";
import MigrationEstimate from "@/components/business/MigrationEstimate.vue";
import { api } from "@/services/api";
import { normalizeAppError } from "@/services/tauri";
import type { BootstrapData, MigrationRequest, MoveRow, RepairRequest, TaskDescriptor, TaskEvent } from "@/types/domain";
import { copyText } from "@/utils/format";

const props = defineProps<{ bootstrap: BootstrapData }>();
const emit = defineEmits<{
  status: [message: string];
  busy: [busy: boolean];
  refreshData: [];
  checked: [moves: MoveRow[]];
  notify: [message: string, tone?: "info" | "success" | "warning" | "error"];
}>();

const rows = shallowRef<MoveRow[]>(props.bootstrap.moves);
const selected = ref<MoveRow | null>(null);
const activeTask = shallowRef<TaskDescriptor | null>(null);
const confirmRestoreOpen = ref(false);
const pendingAction = ref<"refresh" | "restore" | "recover" | "relocate" | "repair" | "archive" | null>(null);
const anomaliesOnly = ref(false);
const anomalies = computed(() => rows.value.filter(row => row.repairLabel || row.recoveryAvailable));
const visibleRows = computed(() => anomaliesOnly.value ? anomalies.value : rows.value);
const repairRow = shallowRef<MoveRow | null>(null);
const archive = shallowRef<MoveRow[] | null>(null);
watch(visibleRows, (moves) => {
  if (selected.value && !moves.some(row => selected.value?.id === row.id)) selected.value = null;
});
const relocation = shallowRef<{ row: MoveRow; request: MigrationRequest } | null>(null);
const relocationReady = ref(false);
const cancelling = ref(false);
const sizes = ref<Record<string, number>>({});
const measuring = ref<string | null>(null);
let rowsRevision = 0;

watch(
  () => props.bootstrap.moves,
  (moves) => {
    sizes.value = {};
    rowsRevision += 1;
    rows.value = moves;
    if (selected.value) selected.value = moves.find((move) => move.id === selected.value?.id) ?? null;
  },
);

const taskActive = computed(() =>
  ["queued", "running"].includes(activeTask.value?.state ?? ""),
);
const busy = computed(() => pendingAction.value !== null || measuring.value !== null || taskActive.value);
watch(busy, (value) => emit("busy", value), { flush: "sync" });

const refresh = async (): Promise<void> => {
  if (busy.value) return;
  pendingAction.value = "refresh";
  const revision = rowsRevision;
  emit("status", "正在检查迁移记录…");
  try {
    const moves = await api.listMoves();
    if (revision !== rowsRevision) return;
    sizes.value = {};
    rows.value = moves;
    emit("checked", moves);
    if (selected.value) selected.value = moves.find((move) => move.id === selected.value?.id) ?? null;
    emit("status", `已检查 ${rows.value.length} 条迁移记录`);
  } catch (error: unknown) {
    notifyError(error);
  } finally {
    pendingAction.value = null;
  }
};

const measurable = computed(() => visibleRows.value.filter(row => row.status.startsWith("有效")));
const measureRows = async (items: MoveRow[]): Promise<void> => {
  if (busy.value) return;
  const revision = rowsRevision;
  let failures = 0;
  let lastError = "";
  try {
    for (const [index, row] of items.entries()) {
      if (revision !== rowsRevision) return;
      measuring.value = row.id;
      emit("status", `正在检测大小（${index + 1}/${items.length}）…`);
      delete sizes.value[row.id];
      try {
        const bytes = await api.measureMove(row.id);
        if (revision === rowsRevision) sizes.value[row.id] = bytes;
      } catch (error: unknown) {
        failures++;
        lastError = `${row.destination}：${normalizeAppError(error).message}`;
      }
    }
    if (revision !== rowsRevision) return;
    emit("status", `大小检测完成，成功 ${items.length - failures} 项，失败 ${failures} 项。`);
    if (failures) emit("notify", `${failures} 项检测失败。
${lastError}`, "warning");
  } finally {
    measuring.value = null;
  }
};

const requestRestore = (): void => {
  if (busy.value) return;
  if (!selected.value) {
    emit("notify", "请先选择一条迁移记录。", "warning");
    return;
  }
  confirmRestoreOpen.value = true;
};

const canRelocate = computed(() => selected.value?.stage === "Active" && selected.value.status === "有效" && !selected.value.recoveryAvailable);

const chooseRelocation = async (): Promise<void> => {
  const row = selected.value;
  if (!row || busy.value || !canRelocate.value) return;
  pendingAction.value = "relocate";
  try {
    if (!props.bootstrap.isAdministrator) {
      await elevate();
      return;
    }
    const root = await api.chooseDirectory("选择新的托管根目录");
    if (!root) return;
    const plan = await api.planMigration(row.source, root);
    if (!plan.available || !plan.destination) {
      emit("notify", plan.reason ?? "无法使用此目标目录。", "warning");
      return;
    }
    relocationReady.value = false;
    relocation.value = { row, request: { source: row.destination, destination: plan.destination } };
  } catch (error: unknown) {
    notifyError(error);
  } finally {
    pendingAction.value = null;
  }
};

const relocate = async (): Promise<void> => {
  const plan = relocation.value;
  if (!plan || !relocationReady.value || busy.value) return;
  pendingAction.value = "relocate";
  try {
    activeTask.value = await api.startRelocation(plan.row.id, plan.request, onTaskEvent);
    relocation.value = null;
    delete sizes.value[plan.row.id];
  } catch (error: unknown) {
    notifyError(error);
  } finally {
    pendingAction.value = null;
  }
};

const restore = async (): Promise<void> => {
  const row = selected.value;
  if (!row || busy.value) return;
  pendingAction.value = "restore";
  try {
    if (!props.bootstrap.isAdministrator) {
      await elevate();
      return;
    }
    confirmRestoreOpen.value = false;
    activeTask.value = await api.startRestore(row.id, onTaskEvent);
  } catch (error: unknown) {
    notifyError(error);
  } finally {
    pendingAction.value = null;
  }
};

const recover = async (): Promise<void> => {
  const row = selected.value;
  if (!row || busy.value) return;
  pendingAction.value = "recover";
  try {
    const message = await api.recoverMove(row.id);
    emit("notify", message, "success");
  } catch (error: unknown) {
    notifyError(error);
  } finally {
    emit("refreshData");
    pendingAction.value = null;
  }
};

const showArchive = async (): Promise<void> => {
  if (busy.value) return;
  pendingAction.value = "archive";
  try { archive.value = await api.archivedMoves(); }
  catch (error: unknown) { notifyError(error); }
  finally { pendingAction.value = null; }
};

const inspect = (row: MoveRow | null): void => {
  if (busy.value || !row?.repairLabel) return;
  selected.value = row;
  repairRow.value = row;
};

const repair = async (request: RepairRequest, restoreAfter = false): Promise<void> => {
  if (busy.value) return;
  if (restoreAfter && !props.bootstrap.isAdministrator) {
    pendingAction.value = "repair";
    try { await elevate(); }
    finally { pendingAction.value = null; }
    return;
  }
  pendingAction.value = "repair";
  emit("status", "正在复查迁移记录并处理…");
  try {
    const message = await api.repairMove(request);
    emit("status", message);
    emit("notify", message, "success");
    if (restoreAfter) activeTask.value = await api.startRestore(request.recordId, onTaskEvent);
  } catch (error: unknown) {
    notifyError(error);
  } finally {
    repairRow.value = null;
    archive.value = null;
    emit("refreshData");
    pendingAction.value = null;
  }
};

const onTaskEvent = (event: TaskEvent): void => {
  activeTask.value = mergeTaskState(activeTask.value ?? undefined, event.task);
  emit("status", event.task.message);
  if (event.type === "progress") return;
  if (event.task.runningAtUtc !== null) emit("refreshData");
  if (event.type === "completed") {
    emit("notify", event.summary, "success");
    selected.value = null;
  } else if (event.type === "failed") {
    emit("notify", event.message, "error");
  } else {
    emit("notify", event.task.kind === "migration" ? "二次迁移已取消。" : "还原任务已取消。", "warning");
  }
};

const cancel = async (): Promise<void> => {
  if (!activeTask.value?.canCancel || cancelling.value) return;
  const id = activeTask.value.id;
  cancelling.value = true;
  try {
    const result = await api.cancelTask(id);
    if (activeTask.value?.id !== id) return;
    activeTask.value = mergeTaskState(activeTask.value, result);
    emit("status", activeTask.value.message);
  } catch (error: unknown) { notifyError(error); }
  finally { cancelling.value = false; }
};

const openMove = async (row: MoveRow): Promise<void> => {
  try {
    await api.openPath(row.source);
  } catch {
    await openTarget(row);
  }
};

const openTarget = async (row: MoveRow): Promise<void> => {
  try { await api.openPath(row.destination); }
  catch (error: unknown) { notifyError(error); }
};

const copyMove = async (row: MoveRow): Promise<void> => {
  await copyText(`原位置：${row.source}\n新位置：${row.destination}`);
  emit("notify", "迁移信息已复制。", "success");
};

const openStore = async (): Promise<void> => {
  try {
    await api.openPath(props.bootstrap.dataDirectory);
  } catch (error: unknown) {
    notifyError(error);
  }
};

const openDiagnostics = async (): Promise<void> => {
  try { await api.openDiagnostics(); }
  catch (error: unknown) { notifyError(error); }
};

const elevate = async (): Promise<void> => {
  try {
    if (await api.requestElevation(null)) {
      await getCurrentWindow().close();
    }
  } catch (error: unknown) {
    notifyError(error);
  }
};

const notifyError = (error: unknown): void => {
  emit("notify", normalizeAppError(error).message, "error");
  emit("status", "操作未完成");
};
</script>

<template>
  <section class="view">
    <header class="page-header">
      <div class="heading"><h1>迁移记录</h1><span class="badge">{{ rows.length }} 条</span></div>
      <div class="view-actions">
        <BaseButton icon="archive" variant="subtle" :disabled="busy" :loading="pendingAction === 'archive'" @click="showArchive">已归档</BaseButton>
        <BaseButton icon="folder" variant="subtle" :disabled="busy" @click="openStore">打开记录位置</BaseButton>
        <BaseButton icon="file" variant="subtle" @click="openDiagnostics">诊断日志</BaseButton>
        <BaseButton icon="refresh" variant="primary" :disabled="busy" :loading="pendingAction === 'refresh'" @click="refresh">重新检查</BaseButton>
      </div>
    </header>

    <div v-if="activeTask?.state === 'queued' || activeTask?.state === 'running'" class="task-progress">
      <TaskProgress :task="activeTask" />
      <BaseButton :disabled="!activeTask.canCancel || cancelling" @click="cancel">{{ activeTask.canCancel ? "停止" : activeTask.cancelRequested ? "正在停止" : "安全收尾中" }}</BaseButton>
    </div>

    <section class="content-panel panel">
      <div class="toolbar">
        <label :class="{ filtered: anomaliesOnly }">
          <input v-model="anomaliesOnly" type="checkbox" :disabled="busy" />
          仅显示异常 <span :class="['badge', { warn: anomalies.length }]">{{ anomalies.length }}</span>
        </label>
        <div class="view-actions">
          <BaseButton size="small" icon="scan" :disabled="busy || !measurable.length" @click="measureRows(measurable)">一键检测大小</BaseButton>
          <BaseButton size="small" icon="tools" :variant="selected?.repairLabel ? 'primary' : 'secondary'" :disabled="busy || !selected?.repairLabel" @click="inspect(selected)">修复异常</BaseButton>
          <BaseButton size="small" :disabled="busy || !selected?.recoveryAvailable" :loading="pendingAction === 'recover'" @click="recover">恢复中断操作</BaseButton>
          <BaseButton size="small" icon="moves" :disabled="busy || !canRelocate" title="将已迁移的数据直接移到另一分区，保留原路径" @click="chooseRelocation">二次迁移</BaseButton>
          <BaseButton size="small" icon="back" :disabled="busy || selected?.stage !== 'Active' || selected.status !== '有效'" @click="requestRestore">还原选中项</BaseButton>
        </div>
      </div>
      <MoveTable
        :rows="visibleRows"
        :anomalies-only="anomaliesOnly"
        :sizes="sizes"
        :measuring="measuring"
        :busy="busy"
        :selected-id="selected?.id ?? null"
        @measure="measureRows([$event])"
        @restore="selected = $event; requestRestore()"
        @select="selected = $event"
        @open="openMove"
        @target="openTarget"
        @repair="inspect"
        @copy="copyMove"
      />
    </section>
  </section>

  <MoveRepairDialog
    v-if="repairRow"
    :row="repairRow"
    :busy="busy"
    @close="repairRow = null"
    @submit="repair"
  />
  <BaseDialog
    :open="archive !== null"
    title="已归档的迁移记录"
    description="恢复记录只会将它放回列表并重新检查。不会重建联接、恢复文件或覆盖已有迁移。"
    width="680px"
    @close="!busy && (archive = null)"
  >
    <p v-if="!archive?.length" class="dialog-text">暂无归档记录。</p>
    <div v-for="item in archive" :key="item.id" class="archive-row">
      <div><strong>{{ item.source }}</strong><div class="dialog-text">{{ item.destination }}</div></div>
      <BaseButton size="small" :disabled="busy" @click="repair({ recordId: item.id, action: 'unarchive' })">恢复记录</BaseButton>
    </div>
    <template #footer><BaseButton :disabled="busy" @click="archive = null">关闭</BaseButton></template>
  </BaseDialog>

  <BaseDialog
    :open="!!relocation"
    title="确认二次迁移"
    description="直接复制到新分区，验证原联接切换成功后再清理旧数据。"
    width="620px"
    @close="!busy && (relocation = null)"
  >
    <template v-if="relocation">
      <dl>
        <dt>原路径不变</dt><dd>{{ relocation.row.source }}</dd>
        <dt>当前数据</dt><dd>{{ relocation.request.source }}</dd>
        <dt>新位置</dt><dd>{{ relocation.request.destination }}</dd>
      </dl>
      <MigrationEstimate
        :plans="[relocation.request]"
        :record-id="relocation.row.id"
        @ready="relocationReady = $event"
      />
    </template>
    <template #footer>
      <BaseButton :disabled="busy" @click="relocation = null">取消</BaseButton>
      <BaseButton variant="primary" :disabled="busy || !relocationReady" :loading="pendingAction === 'relocate'" @click="relocate">开始二次迁移</BaseButton>
    </template>
  </BaseDialog>

  <BaseDialog
    :open="confirmRestoreOpen"
    title="确认还原"
    description="数据复制和校验完成后，将恢复原目录并清理新位置副本"
    @close="confirmRestoreOpen = false"
  >
    <p class="dialog-text">还原需要原磁盘有足够空间，请先关闭正在使用目录的程序。</p>
    <dl>
      <dt>原位置</dt>
      <dd>{{ selected?.source }}</dd>
      <dt>当前数据</dt>
      <dd>{{ selected?.destination }}</dd>
    </dl>
    <template #footer>
      <BaseButton @click="confirmRestoreOpen = false">取消</BaseButton>
      <BaseButton variant="primary" :disabled="busy" :loading="pendingAction === 'restore'" @click="restore">开始还原</BaseButton>
    </template>
  </BaseDialog>
</template>

<style scoped>
.view {
  display: flex;
  flex-direction: column;
  gap: var(--space-4);
  height: 100%;
  padding: 18px var(--space-5) var(--space-4);
}
.heading, .toolbar label, .toolbar {
  display: flex;
  align-items: center;
  gap: var(--space-2);
}
.heading { white-space: nowrap; gap: 12px; }
.toolbar {
  justify-content: space-between;
  padding: 12px 14px;
  border-bottom: 1px solid var(--border-subtle);
  flex-wrap: wrap;
}
.toolbar label { font-size: 13px; font-weight: 500; }
.filtered { color: var(--accent); }
.toolbar .view-actions { flex-wrap: wrap; }
.archive-row {
  display: grid;
  gap: 10px;
  align-items: center;
  grid-template-columns: minmax(0, 1fr) auto;
  overflow-wrap: anywhere;
  padding: var(--space-3) 0;
  border-bottom: 1px solid var(--border-subtle);
}

.task-progress {
  display: grid;
  grid-template-columns: minmax(0, 1fr) auto;
  align-items: center;
  gap: 12px;
  padding: 10px 16px;
  border-radius: var(--radius-medium);
  background: var(--accent-subtle);
}
.content-panel {
  display: grid;
  grid-template-rows: auto minmax(0, 1fr);
  flex: 1;
}
@media (max-width: 1100px) {
  .view-actions { gap: 5px; }
  .view-actions .base-button { padding-inline: 7px; }
}
.dialog-text {
  color: var(--text-secondary);
}

dl {
  display: grid;
  grid-template-columns: 84px minmax(0, 1fr);
  gap: var(--space-2);
  margin: var(--space-4) 0 0;
}

dt {
  color: var(--text-secondary);
}

dd {
  margin: 0;
  overflow-wrap: anywhere;
  font-family: "Cascadia Mono", Consolas, monospace;
  font-size: 12px;
}
</style>
