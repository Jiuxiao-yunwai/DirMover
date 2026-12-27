<script setup lang="ts">
import { computed, onMounted, ref, shallowRef } from "vue";
import BaseButton from "@/components/base/BaseButton.vue";
import BaseDialog from "@/components/base/BaseDialog.vue";
import { api } from "@/services/api";
import { normalizeAppError } from "@/services/tauri";
import type { MoveRow, RepairAction, RepairPreview, RepairRequest } from "@/types/domain";
import { formatBytes, formatDate, formatInteger } from "@/utils/format";

const props = defineProps<{ row: MoveRow; busy: boolean }>();
const emit = defineEmits<{
  close: [];
  submit: [request: RepairRequest, restore: boolean];
}>();
const preview = shallowRef<RepairPreview | null>(null);
const loading = ref(false);
const error = ref("");
const confirmVolume = ref(false);
type Choice = RepairAction | "restore";
const choice = ref<Choice | null>(null);
const options = computed<Choice[]>(() => {
  const actions = preview.value?.actions ?? [];
  return actions.includes("relink") ? ["relink", "restore", "archive"] : actions;
});
const link = computed(() => {
  const item = preview.value?.check.original;
  return item && item !== "missing" && "junction" in item ? item.junction : null;
});
const sides = computed(() => [
  { label: "原位置", path: props.row.source, info: preview.value?.originalInfo },
  { label: preview.value?.check.candidate ? "选定位置" : "目标位置",
    path: preview.value?.check.candidate ?? props.row.destination, info: preview.value?.targetInfo },
]);
const labels: Record<Choice, string> = {
  relink: "重建联接",
  restore: "移回原位置",
  keepDestination: "继续使用目标目录",
  replaceLink: "改回记录中的目标",
  archive: "移除记录",
  disconnect: "移除失效联接并归档",
  locate: "重新定位目标",
};
const descriptions: Record<Choice, string> = {
  relink: "让程序重新通过原路径访问目标数据。数据留在目标位置。",
  restore: "先重建联接，再复制并校验数据，成功后清理目标副本。请确保原磁盘空间充足。",
  keepDestination: "将原目录改名保留，再创建联接。两份数据不会合并。",
  replaceLink: "将当前联接改名保留，再创建指向记录目标的联接。请先核对当前指向。",
  archive: "仅将记录移至“已归档”。保留现有目录和联接，可以恢复记录。",
  disconnect: "只移除指向缺失目标的联接。恢复归档记录不会自动重建联接。",
  locate: "选择已移动的数据目录，核对迁移标记后更新联接和记录。不会复制文件。",
};

const inspect = async (candidate: string | null = null): Promise<void> => {
  loading.value = true;
  choice.value = null;
  confirmVolume.value = false;
  error.value = "";
  preview.value = null;
  try {
    const result = await api.inspectMove(props.row.id, candidate);
    if (result.check.source !== props.row.source || result.check.destination !== props.row.destination) {
      error.value = "记录路径已变化，请关闭窗口并重新检查。";
      return;
    }
    preview.value = result;
    if (candidate) choice.value = "locate";
  } catch (reason: unknown) {
    error.value = normalizeAppError(reason).message;
  } finally {
    loading.value = false;
  }
};
onMounted(() => inspect());

const choose = async (): Promise<void> => {
  try {
    const path = await api.chooseDirectory("选择实际存放数据的文件夹");
    if (path) await inspect(path);
  } catch (reason: unknown) {
    error.value = normalizeAppError(reason).message;
  }
};
const open = async (path: string): Promise<void> => {
  try { await api.openPath(path); }
  catch (reason: unknown) { error.value = normalizeAppError(reason).message; }
};
const ready = computed(() => {
  const info = preview.value;
  return !!info && !loading.value && !props.busy && !!choice.value
    && (choice.value !== "locate" || !!info.check.candidate)
    && (!info.check.differentVolume || confirmVolume.value);
});
const submit = (): void => {
  if (!ready.value || !preview.value || !choice.value) return;
  const restore = choice.value === "restore";
  emit("submit", {
    recordId: props.row.id,
    action: choice.value === "restore" ? "relink" : choice.value,
    expected: preview.value.check,
    confirmVolume: confirmVolume.value,
  }, restore);
};
</script>

<template>
  <BaseDialog
    open
    width="696px"
    :title="row.repairLabel === '处理冲突' ? '处理目录冲突' : '修复迁移异常'"
    :description="preview?.status ?? row.status"
    :close-on-backdrop="false"
    @close="!busy && emit('close')"
  >
    <div class="locations">
      <section v-for="side in sides" :key="side.label">
        <header>
          <strong>{{ side.label }}</strong>
          <BaseButton v-if="side.info" size="small" variant="subtle" @click="open(side.path)">打开</BaseButton>
        </header>
        <p class="path">{{ side.path }}</p>
        <template v-if="side.info">
          <p>{{ formatBytes(side.info.bytes) }} · {{ formatInteger(side.info.files) }} 个文件</p>
          <p>目录修改于 {{ formatDate(side.info.modified) }}</p>
          <p>{{ side.info.marker }}</p>
          <p v-if="side.info.skipped" class="warning">统计不完整，跳过 {{ side.info.skipped }} 项链接或不可读内容</p>
        </template>
        <p v-else-if="preview && side.label === '原位置' && link" class="warning">当前指向 {{ link }}</p>
        <p v-else-if="preview">路径不存在</p>
      </section>
    </div>
    <p v-if="loading" role="status">正在核对目录身份和文件大小…</p>
    <p v-if="error" class="warning" role="alert">{{ error }}</p>
    <template v-if="preview && !loading">
      <p v-if="preview.check.candidate">记录中的旧目标为 {{ row.destination }}</p>
      <p v-else-if="preview.check.target === 'missing'" class="warning">目标数据未找到。若文件已被删除，请先从备份恢复。DirMover 无法找回已删除的文件。</p>
      <p v-if="!options.length">当前联接已有效，请关闭窗口并重新检查。</p>
      <fieldset v-else :disabled="busy">
        <legend>请选择处理方式</legend>
        <label v-for="action in options" :key="action">
          <input v-model="choice" type="radio" name="repair" :value="action" />
          <span><strong>{{ action === "archive" && preview.originalInfo ? "保留原目录并移除记录" : labels[action] }}</strong>
            <small>{{ descriptions[action] }}</small>
          </span>
        </label>
      </fieldset>
      <p v-if="preview.check.preserved && (choice === 'keepDestination' || choice === 'replaceLink')" class="warning">
        原有内容将保留在 {{ preview.check.preserved }}
      </p>
      <div v-if="choice === 'locate'" class="picker">
        <BaseButton :disabled="busy" @click="choose">{{ preview.check.candidate ? "重新选择" : "选择数据目录" }}</BaseButton>
        <BaseButton v-if="preview.check.candidate" :disabled="busy" @click="inspect()">返回原诊断</BaseButton>
      </div>
      <label v-if="preview.check.differentVolume" class="warning">
        <input v-model="confirmVolume" :disabled="busy" type="checkbox" />
        新位置位于不同卷，原文件 ID 无法沿用。我已核对备份和数据，确认改用此目录。
      </label>
      <p v-if="choice && choice !== 'archive'">请先关闭正在使用这些目录的程序。</p>
    </template>
    <template #footer>
      <BaseButton :disabled="busy" @click="emit('close')">取消</BaseButton>
      <BaseButton v-if="!preview && !loading" :disabled="busy" @click="inspect()">重新检查</BaseButton>
      <BaseButton v-if="options.length" :variant="choice === 'disconnect' ? 'danger' : 'primary'" :disabled="!ready" :loading="busy" @click="submit">
        {{ choice ? '确认' + labels[choice] : '确认处理' }}
      </BaseButton>
    </template>
  </BaseDialog>
</template>

<style scoped>
.locations { display: grid; grid-template-columns: repeat(2, minmax(0, 1fr)); gap: var(--space-2); }
section { padding: var(--space-3); border: 1px solid var(--border-subtle); border-radius: var(--radius-medium); background: var(--surface-secondary); }
header, .picker { display: flex; align-items: center; min-height: 28px; gap: var(--space-2); }
header { justify-content: space-between; }
p, small { display: block; overflow-wrap: anywhere; font-size: var(--font-size-small); color: var(--text-secondary); margin: var(--space-1) 0 0; }
.path { color: var(--text-primary); user-select: text; margin-bottom: var(--space-2); }
.warning { color: var(--warning); user-select: text; }
fieldset { margin: var(--space-3) 0 0; padding: 0; border: 0; min-width: 0; }
legend { font-weight: 600; padding: 0; }
label { display: flex; align-items: flex-start; gap: var(--space-2); margin: var(--space-2) 0; padding: 10px 12px; border: 1px solid var(--border-subtle); border-radius: var(--radius-small); cursor: pointer; }
label:hover { background: var(--surface-hover); }
label:has(:checked) { border-color: var(--accent); background: var(--accent-subtle); }
input { accent-color: var(--accent); margin-top: 3px; flex-shrink: 0; }
</style>
