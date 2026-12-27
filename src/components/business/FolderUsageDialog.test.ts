// @vitest-environment jsdom

import { flushPromises, mount } from "@vue/test-utils";
import { describe, expect, it, vi } from "vitest";
import { api } from "@/services/api";
import { plot, usageChart } from "@/utils/usageChart";
import FolderUsageDialog from "./FolderUsageDialog.vue";

vi.mock("@/services/api", () => ({ api: { folderUsageHistory: vi.fn() } }));

const point = (day: number, allocatedBytes: number) => ({
  createdAtUtc: new Date(Date.UTC(2026, 11, day)).toISOString(),
  allocatedBytes,
});
const open = () => mount(FolderUsageDialog, {
  props: { path: "C:\\Root\\Folder" },
  global: { stubs: { teleport: true } },
});

describe("FolderUsageDialog", () => {
  it("distinguishes a failed read, no history, and a single zero-byte measurement", async () => {
    vi.mocked(api.folderUsageHistory)
      .mockRejectedValueOnce(new Error("历史文件读取失败"))
      .mockResolvedValueOnce([])
      .mockResolvedValueOnce([point(1, 0)]);
    const wrapper = open();
    expect(wrapper.text()).toContain("正在读取");
    await flushPromises();
    expect(wrapper.text()).toContain("历史文件读取失败");
    await wrapper.get(".empty-state button").trigger("click");
    await flushPromises();
    expect(wrapper.text()).toContain("暂无有效扫描记录");
    expect(wrapper.find('[role="slider"]').exists()).toBe(false);
    wrapper.unmount();

    const single = open();
    await flushPromises();
    expect(single.text()).toContain("只有一次有效记录");
    expect(single.text()).toContain("0 B");
    expect(single.get("time").attributes("datetime")).toBe(point(1, 0).createdAtUtc);
    expect(single.find('[role="slider"] path').exists()).toBe(false);
    single.unmount();
  });

  it("uses elapsed time and selects the nearest measurement without losing the peak", async () => {
    const points = [point(1, 100), point(2, 150), point(11, 70)];
    const chart = usageChart(points)!;
    expect(chart.peak).toBe(150);
    expect(chart.change).toBe(-30);
    expect(chart.points[1]!.x).toBeCloseTo(plot.left + (plot.right - plot.left) / 10);
    vi.mocked(api.folderUsageHistory).mockResolvedValueOnce(points);
    const wrapper = open();
    await flushPromises();
    const svg = wrapper.get('[role="slider"]');
    vi.spyOn(svg.element, "getBoundingClientRect").mockReturnValue(new DOMRect(10, 0, plot.width, plot.height));
    await svg.trigger("pointermove", { clientX: 10 + chart.points[1]!.x });
    expect(wrapper.get("time").attributes("datetime")).toBe(points[1]!.createdAtUtc);
    expect(wrapper.get(".reading").text()).toContain("150 B");
    expect(wrapper.text()).toContain("−30 B");
    wrapper.unmount();
  });

  it("keeps equal times and flat usage on finite axes", () => {
    const chart = usageChart([point(1, 0), point(1, 0)])!;
    expect(chart.times).toHaveLength(1);
    expect(chart.line).not.toMatch(/NaN|Infinity/);
    expect(chart.points[0]!.y).toBe(chart.points[1]!.y);
    expect(chart.change).toBe(0);
  });
});
