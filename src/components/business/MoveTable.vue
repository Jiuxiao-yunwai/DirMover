<script setup lang="ts">
import { ref } from "vue";
import { useColumnResize } from "@/composables/useColumnResize";
import BaseContextMenu from "@/components/base/BaseContextMenu.vue";
import PathCell from "./PathCell.vue";
import AppIcon from "@/components/base/AppIcon.vue";
import BaseButton from "@/components/base/BaseButton.vue";
import EmptyState from "@/components/base/EmptyState.vue";
import type { MoveRow } from "@/types/domain";
import { formatBytes, formatDate } from "@/utils/format";

defineProps<{
  rows: MoveRow[];
  sizes: Record<string, number>;
  measuring: string | null;
  busy: boolean;
  selectedId: string | null;
  anomaliesOnly: boolean;
}>();

const emit = defineEmits<{
  measure: [row: MoveRow];
  restore: [row: MoveRow];
  select: [row: MoveRow];
  open: [row: MoveRow];
  copy: [row: MoveRow];
  repair: [row: MoveRow];
  target: [row: MoveRow];
}>();

const { table, columnStyle, resizeHandle } = useColumnResize([84, 95, 95, 70, 65, 92]);
const menu = ref({ open: false, x: 0, y: 0, row: null as MoveRow | null });
const showMenu = (event: MouseEvent, row: MoveRow): void => {
  event.preventDefault();
  emit("select", row);
  menu.value = {
    open: true,
    x: Math.min(event.clientX, window.innerWidth - 205),
    y: Math.max(0, Math.min(event.clientY, window.innerHeight - (row.repairLabel ? 164 : 128))),
    row,
  };
};
const invokeMenu = (action: "open" | "copy" | "repair" | "target"): void => {
  const row = menu.value.row;
  menu.value.open = false;
  if (row) emit(action, row);
};
</script>

<template>
  <div class="table-shell">
    <div v-if="rows.length" class="table-scroll">
      <table ref="table" class="data-table">
        <thead>
          <tr>
            <th class="status-column" :style="columnStyle(0)">状态<span v-bind="resizeHandle(0, '状态')" /></th>
            <th :style="columnStyle(1)">原位置<span v-bind="resizeHandle(1, '原位置')" /></th>
            <th :style="columnStyle(2)">新位置<span v-bind="resizeHandle(2, '新位置')" /></th>
            <th class="time-column" :style="columnStyle(3)">迁移时间<span v-bind="resizeHandle(3, '迁移时间')" /></th>
            <th class="size-column" title="按当前目标目录的文件逻辑大小统计，跳过链接" :style="columnStyle(4)">逻辑大小<span v-bind="resizeHandle(4, '逻辑大小')" /></th>
            <th class="actions-column" :style="columnStyle(5)">操作<span v-bind="resizeHandle(5, '操作')" /></th>
          </tr>
        </thead>
        <tbody>
          <tr
            v-for="row in rows"
            :key="row.id"
            data-app-context-menu
            :class="{ selected: selectedId === row.id }"
            tabindex="0"
            @click="$emit('select', row)"
            @dblclick="$emit('open', row)"
            @contextmenu="showMenu($event, row)"
            @keydown.space.self.prevent="$emit('select', row)"
            @keydown.enter.self="$emit('open', row)"
          >
            <td :title="row.status">
              <span class="badge" :class="row.repairLabel || row.recoveryAvailable ? 'warn' : row.status === '有效' ? 'good' : 'bad'">
                <AppIcon :name="row.status === '有效' && !row.recoveryAvailable ? 'check' : 'warning'" :size="13" />
                {{ row.status }}
              </span>
            </td>
            <PathCell :path="row.source" />
            <PathCell :path="row.destination" />
            <td class="date">{{ formatDate(row.createdAtUtc) }}</td>
            <td class="size">{{ measuring === row.id ? "检测中…" : sizes[row.id] === undefined ? "—" : formatBytes(sizes[row.id]!) }}</td>
            <td class="row-actions" @click.stop @dblclick.stop>
              <template v-if="row.repairLabel">
                <BaseButton size="small" class="repair-action" :disabled="busy" @click="$emit('repair', row)">{{ row.repairLabel }}</BaseButton>
                <BaseButton v-if="['原链接丢失', '两处均有目录', '链接指向已改变'].includes(row.status)" size="small" variant="subtle" @click="$emit('target', row)">打开目标</BaseButton>
              </template>
              <template v-else>
                <BaseButton size="small" variant="subtle" :disabled="busy || !row.status.startsWith('有效')" @click="$emit('measure', row)">检测大小</BaseButton>
                <BaseButton size="small" variant="subtle" :disabled="busy || row.stage !== 'Active' || row.status !== '有效'" @click="$emit('restore', row)">移回原位置</BaseButton>
              </template>
            </td>
          </tr>
        </tbody>
      </table>
    </div>
    <EmptyState
      v-else
      :title="anomaliesOnly ? '没有异常记录' : '没有迁移记录'"
      :description="anomaliesOnly ? '取消“仅显示异常”可查看全部迁移记录。' : '完成一次目录迁移后，这里会持续核对原位置、目标位置和目录联接。'"
    />
  </div>

  <BaseContextMenu
    :open="menu.open"
    :x="menu.x"
    :y="menu.y"
    @close="menu.open = false"
  >
    <button type="button" role="menuitem" @click="invokeMenu('open')">
      在文件资源管理器中打开
    </button>
    <button type="button" role="menuitem" @click="invokeMenu('target')">打开目标位置</button>
    <button v-if="menu.row?.repairLabel" type="button" role="menuitem" :disabled="busy" @click="invokeMenu('repair')">
      {{ menu.row.repairLabel }}
    </button>
    <button type="button" role="menuitem" @click="invokeMenu('copy')">
      复制迁移信息
    </button>
  </BaseContextMenu>
</template>

<style scoped>
.table-shell, .table-scroll { min-height: 0; height: 100%; }
.table-scroll { overflow: auto; }
.status-column { width: clamp(133px, 11vw, 162px); }
.time-column { width: 106px; }
.size-column { width: 93px; }
.actions-column { width: 164px; }
.data-table .size, .size-column { text-align: right; }
.data-table td { height: 54px; }
.data-table .date { white-space: normal; font-size: 12px; }
.data-table td:first-child { white-space: normal; }
.badge { white-space: normal; line-height: 16px; padding: 3px 7px; }
.row-actions, .actions-column { text-align: center; }
.data-table td.row-actions { padding-inline: 2px; white-space: normal; }
.row-actions .base-button { padding: 0 7px; }
.row-actions .is-subtle:enabled { color: var(--accent); }
.row-actions .repair-action { color: var(--warning); background: var(--warning-subtle); border-color: transparent; }
.row-actions .repair-action:hover:enabled { border-color: var(--warning); }
@media (min-width: 1370px) {
  .time-column { width: 155px; }
  .actions-column { width: 184px; }
}
@media (max-width: 1100px) {
  .status-column { width: 124px; }
  .time-column { width: 89px; }
  .size-column { width: 80px; }
  .actions-column { width: 148px; }
  .row-actions .base-button { padding-inline: 5px; }
}
</style>
