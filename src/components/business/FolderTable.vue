<script setup lang="ts">
import { computed, onBeforeUnmount, ref } from "vue";
import BaseContextMenu from "@/components/base/BaseContextMenu.vue";
import AppIcon from "@/components/base/AppIcon.vue";
import EmptyState from "@/components/base/EmptyState.vue";
import type { FolderRow, SortDirection, SortField } from "@/types/domain";
import { normalizeColumnRatios, resizeColumnPair } from "@/utils/columnSizing";
import { formatByteChange, formatBytes, formatInteger } from "@/utils/format";

const props = defineProps<{
  rows: FolderRow[];
  searching?: boolean;
  selectedPaths: string[];
  sortField: SortField;
  sortDirection: SortDirection;
  totalAllocatedBytes: number;
}>();

const emit = defineEmits<{
  toggle: [row: FolderRow];
  toggleAll: [];
  sort: [field: SortField];
  open: [row: FolderRow];
  copy: [row: FolderRow];
  history: [row: FolderRow];
}>();

const menu = ref({ open: false, x: 0, y: 0, row: null as FolderRow | null });
const table = ref<HTMLTableElement | null>(null);
const columnRatios = ref<number[] | null>(null);
const resizingColumn = ref<number | null>(null);
const minimumColumnWidths = [36, 140, 100, 100, 100, 76, 98];
const usageColumns = [
  { field: "bytes", label: "逻辑占用", hint: "文件压缩前的大小，包含已迁移目录在目标位置的文件" },
  { field: "allocatedBytes", label: "实际占用", hint: "当前扫描位置的磁盘占用，排除迁移目标位置的数据" },
  { field: "changeBytes", label: "较上次", hint: "实际占用与上次有效扫描的差值，首次扫描或数据不完整时显示 —" },
] as const;

let stopPointerResize: (() => void) | null = null;
const selectedSet = computed(() => new Set(props.selectedPaths));
const allSelected = computed(
  () => props.rows.length > 0 && props.rows.every((row) => selectedSet.value.has(row.fullPath)),
);
const someSelected = computed(
  () => !allSelected.value && props.rows.some((row) => selectedSet.value.has(row.fullPath)),
);

const linkTones: Record<string, string> = {
  "已迁移": "moved",
  "普通链接": "link",
  "备份待清理": "cleanup",
  "目标丢失": "missing",
  "链接异常": "broken",
};

const statusTone = (row: FolderRow): string => {
  if (row.errorCount > 0) return "unreadable";
  if (row.isLink) return linkTones[row.note] ?? "link";
  return row.measured ? "scanned" : "pending";
};

const allocatedPercentage = (row: FolderRow): number => {
  if (!row.measured || props.totalAllocatedBytes <= 0) return 0;
  return Math.min(100, (row.allocatedBytes / props.totalAllocatedBytes) * 100);
};

const percentageLabel = (row: FolderRow): string => {
  const percentage = allocatedPercentage(row);
  if (percentage <= 0) return "0%";
  if (percentage < 0.1) return "<0.1%";
  return `${percentage.toFixed(1)}%`;
};

const sortClass = computed(() =>
  props.sortDirection === "ascending" ? "ascending" : "descending",
);
const columnStyle = (index: number): { width: string } | undefined => {
  const ratio = columnRatios.value?.[index];
  return ratio ? { width: `${ratio * 100}%` } : undefined;
};

const measureColumnWidths = (): number[] => {
  const headers = table.value?.querySelectorAll("thead th");
  return minimumColumnWidths.map((minimum, index) =>
    Math.max(minimum, headers?.[index]?.getBoundingClientRect().width ?? minimum),
  );
};

const resizedWidths = (initial: number[], index: number, requestedDelta: number): number[] => {
  return resizeColumnPair(initial, minimumColumnWidths, index, requestedDelta);
};

const startResize = (event: PointerEvent, index: number): void => {
  event.preventDefault();
  event.stopPropagation();
  stopPointerResize?.();
  const initial = measureColumnWidths();
  const startX = event.clientX;
  columnRatios.value = normalizeColumnRatios(initial);
  resizingColumn.value = index;
  const previousCursor = document.body.style.cursor;
  const previousUserSelect = document.body.style.userSelect;
  document.body.style.cursor = "col-resize";
  document.body.style.userSelect = "none";

  const move = (moveEvent: PointerEvent): void => {
    columnRatios.value = normalizeColumnRatios(
      resizedWidths(initial, index, moveEvent.clientX - startX),
    );
  };
  const stop = (): void => {
    window.removeEventListener("pointermove", move);
    window.removeEventListener("pointerup", stop);
    window.removeEventListener("pointercancel", stop);
    document.body.style.cursor = previousCursor;
    document.body.style.userSelect = previousUserSelect;
    resizingColumn.value = null;
    stopPointerResize = null;
  };
  stopPointerResize = stop;
  window.addEventListener("pointermove", move);
  window.addEventListener("pointerup", stop);
  window.addEventListener("pointercancel", stop);
};

const resizeWithKeyboard = (index: number, delta: number): void => {
  const initial = measureColumnWidths();
  columnRatios.value = normalizeColumnRatios(resizedWidths(initial, index, delta));
};

const resetColumnWidths = (): void => {
  stopPointerResize?.();
  columnRatios.value = null;
};

onBeforeUnmount(() => {
  stopPointerResize?.();
});

const showMenu = (event: MouseEvent, row: FolderRow): void => {
  event.preventDefault();
  menu.value = {
    open: true,
    x: Math.min(event.clientX, window.innerWidth - 205),
    y: Math.min(event.clientY, window.innerHeight - 110),
    row,
  };
};

const invokeMenu = (action: "open" | "copy" | "history"): void => {
  const row = menu.value.row;
  menu.value.open = false;
  if (row) emit(action, row);
};
</script>

<template>
  <div class="table-shell">
    <div v-if="rows.length > 0" class="table-scroll">
      <table ref="table" class="data-table" :class="{ resizing: resizingColumn !== null }">
        <colgroup>
          <col class="selection-column-width" :style="columnStyle(0)" />
          <col class="folder-column-width" :style="columnStyle(1)" />
          <col class="usage-column-width" :style="columnStyle(2)" />
          <col class="allocation-column-width" :style="columnStyle(3)" />
          <col class="usage-column-width" :style="columnStyle(4)" />
          <col class="count-column-width" :style="columnStyle(5)" />
          <col class="status-column-width" :style="columnStyle(6)" />
        </colgroup>
        <thead>
          <tr>
            <th class="selection-column">
              <input
                type="checkbox"
                aria-label="选择当前列表中的全部文件夹"
                :checked="allSelected"
                :indeterminate="someSelected"
                @change="$emit('toggleAll')"
              />
              <span
                class="resize-handle"
                role="separator"
                tabindex="0"
                aria-label="调整选择列宽度"
                title="拖动调整列宽；双击恢复默认"
                @pointerdown="startResize($event, 0)"
                @keydown.left.prevent="resizeWithKeyboard(0, -12)"
                @keydown.right.prevent="resizeWithKeyboard(0, 12)"
                @dblclick.stop="resetColumnWidths"
              />
            </th>
            <th
              class="align-left folder-column"
              :aria-sort="
                sortField === 'name'
                  ? sortDirection === 'ascending'
                    ? 'ascending'
                    : 'descending'
                  : 'none'
              "
            >
              <button type="button" @click="$emit('sort', 'name')">
                <span>文件夹</span>
                <span
                  v-if="sortField === 'name'"
                  class="sort-indicator"
                  :class="sortClass"
                  aria-hidden="true"
                />
              </button>
              <span
                class="resize-handle"
                role="separator"
                tabindex="0"
                aria-label="调整文件夹列宽度"
                title="拖动调整列宽；双击恢复默认"
                @pointerdown="startResize($event, 1)"
                @keydown.left.prevent="resizeWithKeyboard(1, -12)"
                @keydown.right.prevent="resizeWithKeyboard(1, 12)"
                @dblclick.stop="resetColumnWidths"
              />
            </th>
            <th
              v-for="(column, index) in usageColumns"
              :key="column.field"
              :aria-sort="sortField === column.field ? sortDirection : 'none'"
            >
              <button type="button" :title="column.hint" @click="$emit('sort', column.field)">
                <span>{{ column.label }}</span>
                <span
                  v-if="sortField === column.field"
                  class="sort-indicator"
                  :class="sortClass"
                  aria-hidden="true"
                />
              </button>
              <span
                class="resize-handle"
                role="separator"
                tabindex="0"
                :aria-label="`调整${column.label}列宽度`"
                title="拖动调整列宽；双击恢复默认"
                @pointerdown="startResize($event, index + 2)"
                @keydown.left.prevent="resizeWithKeyboard(index + 2, -12)"
                @keydown.right.prevent="resizeWithKeyboard(index + 2, 12)"
                @dblclick.stop="resetColumnWidths"
              />
            </th>
            <th
              :aria-sort="
                sortField === 'fileCount'
                  ? sortDirection === 'ascending'
                    ? 'ascending'
                    : 'descending'
                  : 'none'
              "
            >
              <button type="button" @click="$emit('sort', 'fileCount')">
                <span>文件数</span>
                <span
                  v-if="sortField === 'fileCount'"
                  class="sort-indicator"
                  :class="sortClass"
                  aria-hidden="true"
                />
              </button>
              <span
                class="resize-handle"
                role="separator"
                tabindex="0"
                aria-label="调整文件数列宽度"
                title="拖动调整列宽；双击恢复默认"
                @pointerdown="startResize($event, 5)"
                @keydown.left.prevent="resizeWithKeyboard(5, -12)"
                @keydown.right.prevent="resizeWithKeyboard(5, 12)"
                @dblclick.stop="resetColumnWidths"
              />
            </th>
            <th
              :aria-sort="
                sortField === 'status'
                  ? sortDirection === 'ascending'
                    ? 'ascending'
                    : 'descending'
                  : 'none'
              "
            >
              <button type="button" @click="$emit('sort', 'status')">
                <span>状态</span>
                <span
                  v-if="sortField === 'status'"
                  class="sort-indicator"
                  :class="sortClass"
                  aria-hidden="true"
                />
              </button>
              <span
                class="resize-handle"
                role="separator"
                tabindex="0"
                aria-label="调整状态列宽度"
                title="拖动调整列宽；双击恢复默认"
                @pointerdown="startResize($event, 6)"
                @keydown.left.prevent="resizeWithKeyboard(6, -12)"
                @keydown.right.prevent="resizeWithKeyboard(6, 12)"
                @dblclick.stop="resetColumnWidths"
              />
            </th>
          </tr>
        </thead>
        <tbody>
          <tr
            v-for="row in rows"
            :key="row.fullPath"
            data-app-context-menu
            :class="{ selected: selectedSet.has(row.fullPath), 'menu-target': menu.open && menu.row?.fullPath === row.fullPath }"
            :data-status="statusTone(row)"
            tabindex="0"
            @click="$emit('toggle', row)"
            @dblclick="$emit('open', row)"
            @contextmenu="showMenu($event, row)"
            @keydown.enter="$emit('open', row)"
            @keydown.space.prevent="$emit('toggle', row)"
          >
            <td class="selection-cell">
              <input
                type="checkbox"
                :checked="selectedSet.has(row.fullPath)"
                :aria-label="`选择 ${row.name}`"
                @click.stop="$emit('toggle', row)"
              />
            </td>
            <td class="align-left folder-name" :title="row.fullPath">
              <span class="folder-label">
                <AppIcon v-if="row.isLink" name="links" :size="18" />
                <svg v-else class="folder-icon" width="18" height="17" viewBox="0 0 20 18" aria-hidden="true">
                  <path fill="var(--folder-tab)" d="M1 3q0-2 2-2h5l2 2h7q2 0 2 2v9q0 2-2 2H3q-2 0-2-2Z" />
                  <path fill="var(--folder-fill)" d="M1 6h18v8q0 2-2 2H3q-2 0-2-2Z" />
                </svg>
                <span>{{ row.name }}</span>
              </span>
            </td>
            <td :title="row.measured ? formatInteger(row.bytes) + ' 字节' : undefined">
              {{ row.measured ? formatBytes(row.bytes) : "—" }}
            </td>
            <td
              class="usage-cell"
              :title="
                row.measured
                  ? `${formatBytes(row.allocatedBytes)}，占当前扫描总量 ${percentageLabel(row)}`
                  : '未扫描'
              "
            >
              <div class="amount">
                <span v-if="row.measured && totalAllocatedBytes > 0" class="usage-track" aria-hidden="true">
                  <span v-if="row.allocatedBytes" class="usage-bar" :style="{ width: allocatedPercentage(row) + '%' }" />
                </span>
                <span>{{ row.measured ? formatBytes(row.allocatedBytes) : "—" }}</span>
              </div>
            </td>
            <td
              :class="{ growth: (row.changeBytes ?? 0) > 0, reduction: (row.changeBytes ?? 0) < 0 }"
              :title="row.changeBytes == null ? '暂无可比较的扫描记录' : '实际占用变化 ' + formatByteChange(row.changeBytes)"
            >
              {{ formatByteChange(row.changeBytes) }}
            </td>
            <td>{{ row.measured ? formatInteger(row.fileCount) : "—" }}</td>
            <td :title="row.linkTarget ?? row.note">
              <span class="status">
                {{
                  row.isLink
                    ? row.note || "普通链接"
                    : !row.measured
                      ? "未扫描"
                      : row.errorCount > 0
                        ? `${formatInteger(row.errorCount)} 项不可读`
                        : "已扫描"
                }}
              </span>
            </td>
          </tr>
        </tbody>
      </table>
    </div>
    <EmptyState
      v-else
      :title="searching ? '没有匹配的文件夹' : '没有可显示的文件夹'"
      :description="searching ? '换个关键词或清空搜索框。' : '选择目录后即可列出一级文件夹。'"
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
    <button type="button" role="menuitem" @click="invokeMenu('history')">
      查看占用曲线
    </button>
    <button type="button" role="menuitem" @click="invokeMenu('copy')">
      复制完整路径
    </button>
  </BaseContextMenu>
</template>

<style scoped>
.table-shell, .table-scroll { min-height: 0; height: 100%; }
.table-scroll { overflow: hidden auto; scrollbar-gutter: stable; }
th { text-align: right; }
.data-table th { overflow: visible; }
th[aria-sort="ascending"], th[aria-sort="descending"], th button:hover { color: var(--accent); }

th button {
  display: inline-flex;
  width: 100%;
  height: 100%;
  align-items: center;
  justify-content: flex-end;
  gap: 6px;
  padding: 0 2px;
  white-space: nowrap;
  color: inherit;
  background: transparent;
  text-align: inherit;
}

.resize-handle {
  position: absolute;
  z-index: 12;
  top: 0;
  right: -5px;
  width: 10px;
  height: 100%;
  cursor: col-resize;
  touch-action: none;
}

.resize-handle::after {
  position: absolute;
  top: 7px;
  right: 4px;
  bottom: 7px;
  width: 2px;
  border-radius: 1px;
  background: transparent;
  content: "";
}

.resize-handle:hover::after,
.resize-handle:focus-visible::after,
.resizing .resize-handle::after {
  background: var(--accent);
}

.resize-handle:focus-visible {
  outline: 1px solid var(--accent);
  outline-offset: -2px;
}

.selection-column-width { width: 42px; }
.data-table .selection-column, .data-table .selection-cell { padding: 0; text-align: center; }
.folder-column button { justify-content: flex-start; padding-left: 0; }
.folder-column-width { width: auto; }
.usage-column-width { width: clamp(102px, 10vw, 158px); }
.allocation-column-width { width: clamp(138px, 16vw, 270px); }
.count-column-width { width: clamp(78px, 8vw, 155px); }
.status-column-width { width: clamp(106px, 10vw, 160px); }

.sort-indicator {
  width: 0;
  height: 0;
  border-right: 4px solid transparent;
  border-left: 4px solid transparent;
}

.sort-indicator.ascending {
  border-bottom: 6px solid currentColor;
}

.sort-indicator.descending {
  border-top: 6px solid currentColor;
}

.data-table td { height: 37px; text-align: right; }
.data-table .folder-name { color: var(--text-primary); text-align: left; font-weight: 500; }
.folder-label, .amount { display: flex; align-items: center; gap: 9px; }
.folder-label svg { flex-shrink: 0; color: var(--accent); }
.folder-label span { overflow: hidden; text-overflow: ellipsis; }
.amount { justify-content: flex-end; }
.usage-track {
  flex: 1;
  align-self: center;
  height: 5px;
  border-radius: 6px;
  background: var(--surface-tertiary);
}
.usage-track + span { min-width: 66px; color: var(--text-primary); }
.usage-bar { display: block; height: 100%; min-width: 2px; background: var(--data-blue); border-radius: inherit; }
.status { display: inline-flex; gap: 6px; align-items: center; font-size: 12px; color: var(--status-color); }
.status::before { content: ""; width: 6px; height: 6px; border-radius: 50%; background: currentColor; }
tr[data-status="scanned"] { --status-color: var(--success); }
tr[data-status="moved"] { --status-color: var(--accent); }
tr[data-status="link"] { --status-color: var(--violet); }
tr[data-status="cleanup"], tr[data-status="unreadable"] { --status-color: var(--warning); }
tr[data-status="missing"], tr[data-status="broken"] { --status-color: var(--danger); }
tr[data-status="pending"] td:not(.folder-name) { color: var(--text-disabled); }
tr[data-status="pending"] .status { color: var(--text-secondary); }
tr[data-status="pending"] .status::before { background: var(--border-strong); }
.data-table td.growth { color: var(--danger); }
.data-table td.reduction { color: var(--success); }
@media (max-height: 700px) { .data-table td { height: 33px; } }
</style>
