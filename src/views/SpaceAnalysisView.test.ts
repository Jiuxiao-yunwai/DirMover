// @vitest-environment jsdom

import { flushPromises, mount, shallowMount, type VueWrapper } from "@vue/test-utils";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import SpaceAnalysisView from "./SpaceAnalysisView.vue";
import FolderTable from "@/components/business/FolderTable.vue";
import MigrationDestinationDialog from "@/components/business/MigrationDestinationDialog.vue";
import MigrationEstimate from "@/components/business/MigrationEstimate.vue";
import type { BootstrapData, FolderRow, ScanPage, ScanQuery, TaskDescriptor, TaskEvent } from "@/types/domain";

const mocks = vi.hoisted(() => ({
  preview: vi.fn(), scanPage: vi.fn(), startScan: vi.fn(), planMigration: vi.fn(),
  startMigrations: vi.fn(), folderUsageHistory: vi.fn(),
}));
vi.mock("@/services/api", () => ({ api: mocks }));
vi.mock("@tauri-apps/api/window", () => ({ getCurrentWindow: () => ({ close: vi.fn() }) }));

const root = "C:\\Data";
const bootstrap: BootstrapData = {
  version: "test", settings: { managedRoot: null, categoryRoots: {} }, managedLocations: [],
  drives: [], moves: [], links: [], isAdministrator: true, defaultScanRoot: root,
  scanPresets: [], startupScanRoot: root, automaticManagedRoot: null, dataDirectory: "C:\\state",
};
const task: TaskDescriptor = {
  id: "task", kind: "scan", state: "running", canCancel: true, cancelRequested: false, percentage: null, phase: "scan", message: "scan",
  resultId: null, startedAtUtc: "2026-11-08T00:00:00Z", runningAtUtc: "2026-11-08T00:00:00Z", finishedAtUtc: null,
};
const allRows: FolderRow[] = Array.from({ length: 1101 }, (_, index) => ({
  name: `Folder-${index}`, fullPath: `${root}\\Folder-${index}`, bytes: index,
  allocatedBytes: index, fileCount: 1, linkCount: 0, errorCount: 0, isLink: false,
  linkTarget: null, note: "", measured: true,
}));
let scanEvent: (event: TaskEvent) => void;
let mounted: VueWrapper | undefined;

const page = (number: number, items?: FolderRow[]): ScanPage => ({
  resultId: "result", root, engine: "test", createdAtUtc: "2026-11-08T00:00:00Z",
  items: items ?? allRows.slice((number - 1) * 500, number * 500), totalItems: allRows.length,
  page: number, pageSize: 500, totalBytes: 10000, totalAllocatedBytes: 10000, totalFiles: 1101,
});

beforeEach(() => {
  vi.resetAllMocks();
  mocks.preview.mockResolvedValue(allRows);
  mocks.startScan.mockImplementation((_root: string, _force: boolean, callback: typeof scanEvent) => {
    scanEvent = callback;
    return Promise.resolve(task);
  });
  mocks.scanPage.mockImplementation((_id: string, query: ScanQuery) => Promise.resolve(page(query.page)));
  mocks.planMigration.mockImplementation((source: string) => Promise.resolve({
    source, categoryKey: "other", categoryLabel: "其他", managedRoot: "D:\\Moved",
    destination: `D:\\Moved\\${source.split("\\").at(-1)}`, available: true, reason: null,
  }));
});
afterEach(() => { mounted?.unmount(); mounted = undefined; });

async function mountView(scan = true) {
  const wrapper = shallowMount(SpaceAnalysisView, {
    props: { bootstrap: { ...bootstrap, startupScanRoot: scan ? root : null } },
    global: { stubs: { BaseButton: false } },
  });
  mounted = wrapper;
  await flushPromises();
  if (scan) {
    scanEvent({ type: "completed", task: { ...task, state: "completed", resultId: "result" }, summary: "done" });
    await flushPromises();
  }
  return wrapper;
}

async function clickPage(wrapper: VueWrapper, label: string) {
  const button = wrapper.get("nav[aria-label='目录分页']").findAll("button").find((item) => item.text() === label);
  expect(button).toBeDefined();
  await button!.trigger("click");
  await flushPromises();
}

it("shows current-directory history from the summary and path menu even with no child rows", async () => {
  mocks.preview.mockResolvedValue([]);
  mocks.folderUsageHistory.mockResolvedValue([
    { createdAtUtc: "2026-12-01T12:00:00Z", allocatedBytes: 1024 },
    { createdAtUtc: "2026-12-02T12:00:00Z", allocatedBytes: 3072 },
  ]);
  const wrapper = mount(SpaceAnalysisView, {
    props: { bootstrap: { ...bootstrap, startupScanRoot: null, isAdministrator: false } },
    global: { stubs: { teleport: true } },
  });
  mounted = wrapper;
  await flushPromises();
  await wrapper.get('button[aria-label="查看当前目录占用曲线"]').trigger("click");
  await flushPromises();
  expect(mocks.folderUsageHistory).toHaveBeenCalledWith(root);
  expect(wrapper.get('[role="dialog"]').text()).toContain(root);
  expect(wrapper.get('[role="dialog"]').text()).toContain("+2.00 KB");
  await wrapper.get('button[aria-label="关闭"]').trigger("click");
  await wrapper.get('input[aria-label="当前分析目录"]').trigger("contextmenu");
  await wrapper.get('[role="menuitem"]').trigger("click");
  await flushPromises();
  expect(wrapper.find('[role="menu"]').exists()).toBe(false);
  expect(mocks.folderUsageHistory.mock.calls).toEqual([[root], [root]]);
  expect(mocks.startScan).not.toHaveBeenCalled();
});

it("opens the right-clicked folder's curve without scanning or changing migration selections", async () => {
  mocks.preview.mockResolvedValue(allRows.slice(0, 2).map(row => ({ ...row, measured: false })));
  mocks.folderUsageHistory.mockResolvedValue([
    { createdAtUtc: "2026-12-01T00:00:00Z", allocatedBytes: 1024 },
    { createdAtUtc: "2026-12-03T00:00:00Z", allocatedBytes: 1536 },
  ]);
  const wrapper = mount(SpaceAnalysisView, {
    props: { bootstrap: { ...bootstrap, startupScanRoot: null, isAdministrator: false } },
    global: { stubs: { teleport: true } },
  });
  mounted = wrapper;
  await flushPromises();
  const rows = wrapper.findAll("tbody tr");
  await rows[0]!.trigger("click");
  expect(wrapper.get(".selection").text()).toBe("已选 1 项");
  await rows[1]!.trigger("contextmenu", { clientX: 100, clientY: window.innerHeight - 1 });
  const item = wrapper.findAll('[role="menuitem"]').find(item => item.text() === "查看占用曲线");
  expect(item).toBeDefined();
  await item!.trigger("click");
  await flushPromises();
  expect(wrapper.find('[role="menu"]').exists()).toBe(false);
  expect(mocks.folderUsageHistory).toHaveBeenCalledWith(allRows[1].fullPath);
  expect(mocks.startScan).not.toHaveBeenCalled();
  expect(wrapper.getComponent(FolderTable).props("selectedPaths")).toEqual([allRows[0].fullPath]);
  const dialog = wrapper.get('[role="dialog"]');
  expect(dialog.text()).toContain(allRows[1].fullPath);
  expect(dialog.text()).toContain("+512 B");
  expect(dialog.get("time").attributes("datetime")).toBe("2026-12-03T00:00:00Z");
  await dialog.get('[role="slider"]').trigger("keydown", { key: "ArrowLeft" });
  expect(dialog.get("time").attributes("datetime")).toBe("2026-12-01T00:00:00Z");
  await dialog.get('button[aria-label="下一次扫描"]').trigger("click");
  expect(dialog.get("time").attributes("datetime")).toBe("2026-12-03T00:00:00Z");
  await dialog.get('button[aria-label="关闭"]').trigger("click");
  expect(wrapper.find('[role="dialog"]').exists()).toBe(false);
});

describe("SpaceAnalysisView pagination", () => {
  it("copies the selected failure with an agent prompt and offers manual copy on failure", async () => {
    const wrapper = shallowMount(SpaceAnalysisView, {
      props: { bootstrap: { ...bootstrap, startupScanRoot: null } },
      global: { stubs: {
        BaseButton: false,
        BaseDialog: { props: ["open"], template: '<section v-if="open"><slot/><slot name="footer"/></section>' },
      } },
    });
    mounted = wrapper;
    await flushPromises();
    const failed = { ...task, kind: "migration", state: "failed", phase: "cutover", message: "拒绝访问。 (os error 5)\n请检查权限。" } as const;
    mocks.startMigrations.mockImplementation((_requests, callback) => {
      callback({ type: "failed", task: failed, message: failed.message, code: "io_error", recoverable: true });
      return Promise.resolve([failed]);
    });
    wrapper.getComponent(MigrationDestinationDialog).vm.$emit("confirm", [await mocks.planMigration(allRows[0].fullPath)]);
    await flushPromises();
    const click = async (label: string) => {
      await wrapper.findAll("button").find((button) => button.text().includes(label))!.trigger("click");
      await flushPromises();
    };
    expect(wrapper.findAll("button").find(button => button.text().includes("加入后台队列"))?.attributes("disabled")).toBeDefined();
    wrapper.getComponent(MigrationEstimate).vm.$emit("ready", true);
    await flushPromises();
    await click("加入后台队列");
    await click("错误详情");
    const writeText = vi.fn().mockResolvedValueOnce(undefined).mockRejectedValueOnce(new Error("denied"));
    vi.stubGlobal("navigator", { clipboard: { writeText } });
    try {
      await click("Agent 提示词");
      const prompt = writeText.mock.calls[0][0];
      for (const value of [failed.message, "只读检查", "cutover", "io_error", allRows[0].fullPath, "D:\\Moved\\Folder-0", "C:\\state\\logs\\diagnostics.jsonl"]) {
        expect(prompt).toContain(value);
      }
      await click("Agent 提示词");
      expect(wrapper.get<HTMLTextAreaElement>("textarea").element.value).toBe(prompt);
    } finally {
      vi.unstubAllGlobals();
    }
  });

  it("blocks repeated scan submissions until the command resolves and resets after failure", async () => {
    const wrapper = await mountView(false);
    let rejectStart!: (error: Error) => void;
    mocks.startScan.mockImplementationOnce(() => new Promise<TaskDescriptor>((_resolve, reject) => { rejectStart = reject; }));
    const scan = wrapper.findAllComponents({ name: "BaseButton" }).find((button) => button.text() === "扫描")!;
    scan.vm.$emit("click");
    scan.vm.$emit("click");
    await flushPromises();
    expect(mocks.startScan).toHaveBeenCalledTimes(1);
    expect(scan.attributes("disabled")).toBeDefined();
    rejectStart(new Error("start failed"));
    await flushPromises();
    expect(scan.attributes("disabled")).toBeUndefined();
    scan.vm.$emit("click");
    await flushPromises();
    expect(mocks.startScan).toHaveBeenCalledTimes(2);
  });
  it("keeps measured rows until a fresh scan replaces the invalidated result", async () => {
    const wrapper = await mountView();
    const table = wrapper.getComponent(FolderTable);
    let finishOldPage!: (value: ScanPage) => void;
    mocks.scanPage.mockImplementationOnce(() => new Promise<ScanPage>((resolve) => { finishOldPage = resolve; }));
    table.vm.$emit("sort", "bytes");
    await wrapper.setProps({ dataRevision: 1 });
    await flushPromises();
    expect(mocks.startScan).toHaveBeenLastCalledWith(root, true, expect.any(Function));
    expect(mocks.preview).toHaveBeenCalledTimes(1);
    finishOldPage(page(1, [allRows[88]]));
    await flushPromises();
    expect(table.props("rows")).toEqual(allRows.slice(0, 500));

    const refreshed = { ...page(1, [allRows[9]]), resultId: "new-result", totalItems: 1, totalAllocatedBytes: 9 };
    let finishRefreshedPage!: (value: ScanPage) => void;
    mocks.scanPage.mockImplementationOnce(() => new Promise<ScanPage>((resolve) => { finishRefreshedPage = resolve; }));
    scanEvent({ type: "completed", task: { ...task, id: "rescan", state: "completed", resultId: refreshed.resultId }, summary: "done" });
    table.vm.$emit("sort", "fileCount");
    expect(mocks.scanPage).toHaveBeenLastCalledWith(refreshed.resultId, expect.objectContaining({ sortField: "bytes" }));
    finishRefreshedPage(refreshed);
    await flushPromises();
    expect(table.props("rows")).toEqual(refreshed.items);
    expect(table.props("totalAllocatedBytes")).toBe(9);
    expect(wrapper.find("nav[aria-label='目录分页']").exists()).toBe(false);
  });
  it("loads every scan page and keeps selected rows available for migration across pages", async () => {
    const wrapper = await mountView();
    const table = wrapper.getComponent(FolderTable);
    expect(table.props("rows")).toHaveLength(500);
    table.vm.$emit("toggle", allRows[0]);
    await clickPage(wrapper, "下一页");
    expect(mocks.scanPage).toHaveBeenLastCalledWith("result", expect.objectContaining({ page: 2 }));
    expect(table.props("rows")[0].fullPath).toBe(allRows[500].fullPath);
    table.vm.$emit("toggle", allRows[500]);
    await clickPage(wrapper, "末页");
    expect(table.props("rows")).toHaveLength(101);
    expect(table.props("selectedPaths")).toEqual([allRows[0].fullPath, allRows[500].fullPath]);
    const migrate = wrapper.findAll("button").find((button) => button.text().includes("迁移选中项"))!;
    expect(wrapper.get(".selection").text()).toBe("已选 2 项 · 实际占用 500 B");
    expect(migrate.text()).toContain("2");
    await migrate.trigger("click");
    await flushPromises();
    expect(mocks.planMigration.mock.calls.map((call) => call[0])).toEqual([allRows[0].fullPath, allRows[500].fullPath]);
  });

  it("searches all preview pages without losing hidden selections", async () => {
    const wrapper = await mountView(false);
    const table = wrapper.getComponent(FolderTable);
    table.vm.$emit("toggle", allRows[0]);
    const input = wrapper.get("input[type=search]");
    await input.setValue("fOLDER-1100");
    expect(table.props("rows")).toEqual([allRows[1100]]);
    await input.setValue("");
    expect(table.props("selectedPaths")).toEqual([allRows[0].fullPath]);
    expect(table.props("rows")).toHaveLength(500);
  });

  it("paginates previews locally and select-all affects only the visible page", async () => {
    const wrapper = await mountView(false);
    const table = wrapper.getComponent(FolderTable);
    table.vm.$emit("toggleAll");
    await clickPage(wrapper, "下一页");
    table.vm.$emit("toggleAll");
    await flushPromises();
    expect(table.props("selectedPaths")).toHaveLength(1000);
    table.vm.$emit("toggleAll");
    await flushPromises();
    expect(table.props("selectedPaths")).toHaveLength(500);
    await clickPage(wrapper, "末页");
    expect(table.props("rows")).toHaveLength(101);
    expect(mocks.scanPage).not.toHaveBeenCalled();
  });

  it("ignores an older sort response that arrives after the newer response", async () => {
    const wrapper = await mountView();
    let resolveOld!: (value: ScanPage) => void;
    let resolveNew!: (value: ScanPage) => void;
    mocks.scanPage
      .mockImplementationOnce(() => new Promise<ScanPage>((resolve) => { resolveOld = resolve; }))
      .mockImplementationOnce(() => new Promise<ScanPage>((resolve) => { resolveNew = resolve; }));
    const table = wrapper.getComponent(FolderTable);
    table.vm.$emit("sort", "bytes");
    table.vm.$emit("sort", "fileCount");
    resolveNew(page(1, [allRows[77]]));
    await flushPromises();
    resolveOld(page(1, [allRows[88]]));
    await flushPromises();
    expect(table.props("rows")).toEqual([allRows[77]]);
    expect(table.props("sortField")).toBe("fileCount");
  });
});
