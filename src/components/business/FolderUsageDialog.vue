<script setup lang="ts">
import { computed, onMounted, ref, shallowRef, useId } from "vue";
import BaseButton from "@/components/base/BaseButton.vue";
import BaseDialog from "@/components/base/BaseDialog.vue";
import EmptyState from "@/components/base/EmptyState.vue";
import { api } from "@/services/api";
import { normalizeAppError } from "@/services/tauri";
import type { FolderUsagePoint } from "@/types/domain";
import { formatByteChange, formatBytes, formatInteger } from "@/utils/format";
import { plot, usageChart } from "@/utils/usageChart";

const props = defineProps<{ path: string }>();
defineEmits<{ close: [] }>();

const loading = ref(true);
const error = ref("");
const samples = shallowRef<FolderUsagePoint[]>([]);
const chart = computed(() => usageChart(samples.value));
const index = ref(0);
const active = computed(() => chart.value?.points[index.value]);
const gradient = useId();
const dateFormat = new Intl.DateTimeFormat("zh-CN", {
  year: "numeric", month: "2-digit", day: "2-digit",
  hour: "2-digit", minute: "2-digit", second: "2-digit", hourCycle: "h23",
});
const activeDate = computed(() => active.value ? dateFormat.format(Date.parse(active.value.createdAtUtc)) : "");

async function load() {
  loading.value = true;
  error.value = "";
  try {
    samples.value = await api.folderUsageHistory(props.path);
    index.value = Math.max(0, samples.value.length - 1);
  } catch (reason) {
    error.value = normalizeAppError(reason).message;
  } finally {
    loading.value = false;
  }
}
onMounted(load);

function selectNearest(event: PointerEvent) {
  const points = chart.value?.points;
  if (!points || points.length < 2) return;
  const rect = (event.currentTarget as SVGSVGElement).getBoundingClientRect();
  const x = (event.clientX - rect.left) * plot.width / rect.width;
  let left = 0;
  let right = points.length - 1;
  while (left < right) {
    const middle = Math.floor((left + right) / 2);
    if (x < (points[middle]!.x + points[middle + 1]!.x) / 2) right = middle;
    else left = middle + 1;
  }
  index.value = left;
}
</script>

<template>
  <BaseDialog :open="true" title="实际占用曲线" :description="path" width="680px" @close="$emit('close')">
    <div v-if="loading" class="loading" role="status">正在读取扫描记录…</div>
    <EmptyState v-else-if="error" title="无法读取扫描记录" :description="error">
      <BaseButton size="small" @click="load">重试</BaseButton>
    </EmptyState>
    <EmptyState
      v-else-if="!chart || !active"
      title="暂无有效扫描记录"
      description="点击“重新扫描”记录该文件夹的实际占用。完成两次有效扫描后即可查看曲线。"
    />
    <div v-else class="usage-chart">
      <dl class="summary">
        <div><dt>最近占用</dt><dd class="latest">{{ formatBytes(chart.latest) }}</dd></div>
        <div>
          <dt>期间净变化</dt>
          <dd :class="{ growth: (chart.change ?? 0) > 0, reduction: (chart.change ?? 0) < 0 }">
            {{ formatByteChange(chart.change) }}
          </dd>
        </div>
        <div><dt>最高占用</dt><dd>{{ formatBytes(chart.peak) }}</dd></div>
        <div><dt>有效扫描</dt><dd>{{ formatInteger(samples.length) }} 次</dd></div>
      </dl>
      <svg
        :viewBox="`0 0 ${plot.width} ${plot.height}`"
        role="slider"
        tabindex="0"
        aria-label="按扫描时间查看实际占用"
        aria-valuemin="1"
        :aria-valuemax="samples.length"
        :aria-valuenow="index + 1"
        :aria-valuetext="activeDate + '，' + formatBytes(active.allocatedBytes)"
        @pointermove="selectNearest"
        @pointerdown="selectNearest"
        @keydown.left.prevent="index = Math.max(0, index - 1)"
        @keydown.right.prevent="index = Math.min(samples.length - 1, index + 1)"
        @keydown.home.prevent="index = 0"
        @keydown.end.prevent="index = samples.length - 1"
      >
        <defs>
          <linearGradient :id="gradient" x2="0" y2="1">
            <stop stop-color="var(--accent)" stop-opacity=".18" />
            <stop offset="1" stop-color="var(--accent)" stop-opacity=".02" />
          </linearGradient>
        </defs>
        <g v-for="tick in chart.ticks" :key="tick.y">
          <line :x1="plot.left" :x2="plot.right" :y1="tick.y" :y2="tick.y" stroke="var(--border-subtle)" />
          <text :x="plot.left - 12" :y="tick.y + 4" text-anchor="end">{{ tick.label }}</text>
        </g>
        <text v-for="tick in chart.times" :key="tick.x" :x="tick.x" :y="plot.bottom + 23" :text-anchor="tick.anchor">
          {{ tick.label }}
        </text>
        <template v-if="samples.length > 1">
          <path :d="`${chart.line} V${plot.bottom} H${plot.left} Z`" :fill="`url(#${gradient})`" />
          <path :d="chart.line" fill="none" stroke="var(--accent)" stroke-width="2.5" stroke-linejoin="round" />
          <g v-if="samples.length <= 40" fill="var(--accent)">
            <circle v-for="(point, i) in chart.points" :key="i" :cx="point.x" :cy="point.y" r="3" />
          </g>
        </template>
        <line :x1="active.x" :x2="active.x" :y1="plot.top" :y2="plot.bottom" stroke="var(--accent)" stroke-dasharray="4 4" opacity=".6" />
        <circle :cx="active.x" :cy="active.y" r="9" fill="var(--accent)" fill-opacity=".16" />
        <circle :cx="active.x" :cy="active.y" r="5" fill="var(--accent)" stroke="var(--surface-primary)" stroke-width="2" />
      </svg>
      <div class="reading">
        <time :datetime="active.createdAtUtc">{{ activeDate }}</time>
        <strong>{{ formatBytes(active.allocatedBytes) }}</strong>
        <span>{{ formatInteger(active.allocatedBytes) }} 字节</span>
        <div v-if="samples.length > 1" class="navigation">
          <button type="button" aria-label="上一次扫描" :disabled="index === 0" @click="index--">‹</button>
          {{ index + 1 }} / {{ samples.length }}
          <button type="button" aria-label="下一次扫描" :disabled="index === samples.length - 1" @click="index++">›</button>
        </div>
      </div>
      <p v-if="samples.length === 1">目前只有一次有效记录。再次点击“重新扫描”后即可查看变化。</p>
    </div>
  </BaseDialog>
</template>

<style scoped>
.loading {
  display: grid;
  min-height: 220px;
  place-items: center;
  color: var(--text-secondary);
}

.usage-chart {
  font-variant-numeric: tabular-nums;
  color: var(--text-secondary);
  font-size: var(--font-size-small);
}

.summary {
  display: grid;
  grid-template-columns: repeat(3, 1fr) 0.8fr;
  margin: 0 0 var(--space-5);
}

.summary div {
  padding-inline: var(--space-4);
  border-left: 1px solid var(--border-subtle);
}

.summary div:first-child {
  padding-left: var(--space-2);
  border: none;
}

.summary dd {
  margin: var(--space-1) 0 0;
  color: var(--text-primary);
  font-size: var(--font-size-title);
  font-weight: 600;
}

.summary .latest { color: var(--accent); }
.summary .growth { color: var(--danger); }
.summary .reduction { color: var(--success); }

svg {
  display: block;
  width: 100%;
  cursor: crosshair;
  touch-action: pan-y;
  user-select: none;
}

text { fill: var(--text-secondary); }

.reading, .navigation {
  display: flex;
  align-items: center;
  gap: var(--space-3);
}

.reading {
  margin-top: var(--space-2);
  padding: var(--space-2) var(--space-3);
  min-height: 44px;
  background: var(--surface-secondary);
  border-radius: var(--radius-medium);
  flex-wrap: wrap;
}

.reading strong {
  color: var(--text-primary);
  font-size: var(--font-size-body);
}

.navigation {
  margin-left: auto;
  gap: var(--space-2);
}

.navigation button {
  width: var(--control-height-small);
  height: var(--control-height-small);
  color: var(--text-primary);
  border: 1px solid var(--border-strong);
  border-radius: var(--radius-small);
  background: var(--surface-primary);
  font-size: 20px;
  line-height: 1;
}

.navigation button:hover:enabled { background: var(--surface-hover); }
.navigation button:disabled { color: var(--text-disabled); }
p { margin-top: var(--space-3); text-align: center; }
</style>
