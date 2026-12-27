<script setup lang="ts">
import { ref } from "vue";
import { useColumnResize } from "@/composables/useColumnResize";
import PathCell from "./PathCell.vue";
import AppIcon from "@/components/base/AppIcon.vue";
import BaseContextMenu from "@/components/base/BaseContextMenu.vue";
import EmptyState from "@/components/base/EmptyState.vue";
import type { LinkRow } from "@/types/domain";
import { formatDate } from "@/utils/format";

defineProps<{
  rows: LinkRow[];
  selectedPath: string | null;
}>();

const emit = defineEmits<{
  select: [row: LinkRow];
  open: [row: LinkRow];
  copy: [row: LinkRow];
}>();
const { table, columnStyle, resizeHandle } = useColumnResize([80, 95, 95, 68, 90]);
const menu = ref({ open: false, x: 0, y: 0, row: null as LinkRow | null });
const showMenu = (event: MouseEvent, row: LinkRow): void => {
  event.preventDefault();
  emit("select", row);
  menu.value = {
    open: true,
    x: Math.min(event.clientX, window.innerWidth - 205),
    y: Math.min(event.clientY, window.innerHeight - 92),
    row,
  };
};
const invokeMenu = (action: "open" | "copy"): void => {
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
            <th class="kind-column" :style="columnStyle(0)">类型<span v-bind="resizeHandle(0, '类型')" /></th>
            <th :style="columnStyle(1)">链接位置<span v-bind="resizeHandle(1, '链接位置')" /></th>
            <th :style="columnStyle(2)">指向位置<span v-bind="resizeHandle(2, '指向位置')" /></th>
            <th class="state-column" :style="columnStyle(3)">状态<span v-bind="resizeHandle(3, '状态')" /></th>
            <th class="time-column" :style="columnStyle(4)">检测时间<span v-bind="resizeHandle(4, '检测时间')" /></th>
          </tr>
        </thead>
        <tbody>
          <tr
            v-for="row in rows"
            :key="`${row.scanRoot}:${row.path}`"
            data-app-context-menu
            :class="{ selected: selectedPath === row.path }"
            tabindex="0"
            @click="$emit('select', row)"
            @dblclick="$emit('open', row)"
            @contextmenu="showMenu($event, row)"
            @keydown.enter="$emit('open', row)"
          >
            <td><span class="kind"><AppIcon name="links" :size="16" />{{ row.kind }}</span></td>
            <PathCell :path="row.path" />
            <PathCell :path="row.target" />
            <td>
              <span class="badge" :class="row.state === '有效' ? 'good' : 'bad'">
                <AppIcon :name="row.state === '有效' ? 'check' : 'warning'" :size="13" />{{ row.state }}
              </span>
            </td>
            <td>{{ formatDate(row.detectedAtUtc) }}</td>
          </tr>
        </tbody>
      </table>
    </div>
    <EmptyState
      v-else
      title="没有链接记录"
      description="选择目录后检测其直接子项；检测过程不会进入链接目标。"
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
    <button type="button" role="menuitem" @click="invokeMenu('copy')">
      复制链接信息
    </button>
  </BaseContextMenu>
</template>

<style scoped>
.table-shell, .table-scroll { height: 100%; min-height: 0; }
.table-scroll { overflow: auto; }
.kind-column { width: 122px; }
.state-column { width: 100px; }
.time-column { width: 158px; }
.kind { display: inline-flex; align-items: center; gap: 7px; }
.kind svg { color: var(--accent); }
.data-table td { height: 54px; }
.data-table td:last-child { font-size: 12px; }
</style>
