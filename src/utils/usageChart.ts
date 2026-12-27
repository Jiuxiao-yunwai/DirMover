import type { FolderUsagePoint } from "@/types/domain";
import { formatBytes } from "./format";

export const plot = { width: 640, height: 228, left: 82, right: 626, top: 12, bottom: 194 };

function timeLabels(start: number, end: number) {
  const span = end - start;
  const sameDay = new Date(start).toDateString() === new Date(end).toDateString();
  const day = 86_400_000;
  const options: Intl.DateTimeFormatOptions = {};
  if (!sameDay) {
    if (new Date(start).getFullYear() !== new Date(end).getFullYear()) options.year = "numeric";
    options.month = "2-digit";
    options.day = "2-digit";
  }
  if (span < 4 * day) {
    options.hour = "2-digit";
    options.minute = "2-digit";
    options.hourCycle = "h23";
    if (span < 240_000) options.second = "2-digit";
    if (span < 4_000) options.fractionalSecondDigits = 3;
  }
  const format = new Intl.DateTimeFormat("zh-CN", options);
  const divisions = span === 0 ? 0 : sameDay || span >= 4 * day ? 4 : 2;
  return Array.from({ length: divisions + 1 }, (_, index) => {
    const fraction = divisions ? index / divisions : 0.5;
    return {
      x: plot.left + fraction * (plot.right - plot.left),
      label: format.format(start + span * fraction),
      anchor: fraction === 0 ? "start" : fraction === 1 ? "end" : "middle",
    };
  });
}

// The history command returns actual measurements in chronological order.
export function usageChart(samples: readonly FolderUsagePoint[]) {
  const first = samples[0];
  const last = samples.at(-1);
  if (!first || !last) return null;
  let low = first.allocatedBytes;
  let peak = low;
  for (const { allocatedBytes } of samples) {
    low = Math.min(low, allocatedBytes);
    peak = Math.max(peak, allocatedBytes);
  }
  // Binary steps keep ticks aligned to storage units. Leave a usable scale
  // even when every reading is identical or the entire folder is empty.
  const step = 2 ** Math.ceil(Math.log2(Math.max(1, (peak - low) / 4, peak / 80)));
  const floor = Math.floor(low / step);
  const intervals = Math.ceil(peak / step) - floor;
  const rows = Math.max(4, intervals);
  const bottom = Math.max(0, floor - Math.floor((rows - intervals) / 2)) * step;
  const y = (bytes: number) => plot.bottom - (bytes - bottom) / (step * rows) * (plot.bottom - plot.top);
  const ticks = Array.from({ length: rows + 1 }, (_, index) => {
    const bytes = bottom + index * step;
    return { y: y(bytes), label: formatBytes(bytes) };
  });

  const start = Date.parse(first.createdAtUtc);
  const end = Date.parse(last.createdAtUtc);
  const points = samples.map((sample, index) => {
    const fraction = end > start
      ? (Date.parse(sample.createdAtUtc) - start) / (end - start)
      : samples.length === 1 ? 0.5 : index / (samples.length - 1);
    return {
      ...sample,
      x: plot.left + fraction * (plot.right - plot.left),
      y: y(sample.allocatedBytes),
    };
  });

  return {
    points, ticks, peak, latest: last.allocatedBytes,
    change: samples.length > 1 ? last.allocatedBytes - first.allocatedBytes : null,
    times: timeLabels(start, end),
    line: "M" + points.map(point => point.x + "," + point.y).join(" L"),
  };
}
