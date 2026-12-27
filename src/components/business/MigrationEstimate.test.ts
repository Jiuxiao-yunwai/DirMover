// @vitest-environment jsdom
import { flushPromises, mount } from "@vue/test-utils";
import { expect, it, vi } from "vitest";
import { api } from "@/services/api";
import MigrationEstimate from "./MigrationEstimate.vue";

vi.mock("@/services/api", () => ({ api: { estimateMigration: vi.fn(), detectFileUsage: vi.fn() } }));

it("aggregates both sides of a batch without counting drive free space twice", async () => {
  const drive = { fileSystem: "NTFS", fixed: true, ready: true, totalBytes: 1000 };
  vi.mocked(api.estimateMigration).mockResolvedValue({
    source: { ...drive, root: "C:", freeBytes: 100 },
    target: { ...drive, root: "D:", freeBytes: 900 },
    releasedBytes: 50,
    requiredBytes: 80,
    reserveBytes: 64,
  });
  const plans = ["a", "b"].map((name) => ({
    source: "C:/" + name, destination: "D:/" + name, available: true,
    managedRoot: null, categoryKey: "other", categoryLabel: "其他", reason: null,
  }));
  const wrapper = mount(MigrationEstimate, { props: { plans } });
  await flushPromises();
  expect(wrapper.text()).toContain("预计释放 100 B");
  expect(wrapper.text()).toContain("100 B → 200 B");
  expect(wrapper.text()).toContain("900 B → 740 B");
  expect(wrapper.emitted("ready")?.at(-1)).toEqual([true]);
  wrapper.unmount();
});

it("blocks an overcommitted batch including the reserve, then accepts a fresh check", async () => {
  const drive = { fileSystem: "NTFS", fixed: true, ready: true, totalBytes: 1000 };
  const estimate = {
    source: { ...drive, root: "C:", freeBytes: 100 },
    target: { ...drive, root: "E:", freeBytes: 200 },
    releasedBytes: 50, requiredBytes: 80, reserveBytes: 64,
  };
  vi.mocked(api.estimateMigration).mockResolvedValue(estimate);
  const plans = ["a", "b"].map(name => ({ source: "C:/" + name, destination: "E:/" + name }));
  const wrapper = mount(MigrationEstimate, { props: { plans } });
  await flushPromises();
  expect(wrapper.text()).toContain("合计还差 24 B");
  expect(wrapper.emitted("ready")?.at(-1)).toEqual([false]);
  estimate.target.freeBytes = 224;
  await wrapper.findAll("button")[0]!.trigger("click");
  await flushPromises();
  expect(wrapper.emitted("ready")?.at(-1)).toEqual([true]);
  wrapper.unmount();
});

it("reports read failures, inspects the current data path and clears stale PIDs on recheck", async () => {
  const plan = { source: "D:/current", destination: "E:/new" };
  vi.mocked(api.estimateMigration).mockRejectedValueOnce(new Error("拒绝访问"));
  vi.mocked(api.detectFileUsage)
    .mockResolvedValueOnce({ processes: [{ pid: 42, name: "CacheApp" }], files: 3, skipped: 1 })
    .mockResolvedValueOnce({ processes: [], files: 4, skipped: 0 })
    .mockRejectedValueOnce(new Error("检测服务不可用"));
  const wrapper = mount(MigrationEstimate, { props: { plans: [plan], recordId: "record" } });
  await flushPromises();
  expect(api.estimateMigration).toHaveBeenCalledWith(plan, "record");
  expect(wrapper.text()).toContain("拒绝访问");
  const detect = async () => {
    await wrapper.findAll("button")[1]!.trigger("click");
    await flushPromises();
  };
  await detect();
  expect(api.detectFileUsage).toHaveBeenCalledWith("D:/current");
  expect(wrapper.text()).toContain("CacheApp · PID 42");
  expect(wrapper.text()).toContain("跳过 1");
  await detect();
  expect(wrapper.text()).not.toContain("PID 42");
  expect(wrapper.text()).toContain("未检测到占用进程");
  await detect();
  expect(wrapper.text()).toContain("检测服务不可用");
  expect(wrapper.text()).not.toContain("未检测到占用进程");
  expect(wrapper.emitted("ready")?.at(-1)).toEqual([false]);
  wrapper.unmount();
});
