// @vitest-environment jsdom
import { flushPromises, mount, shallowMount, type VueWrapper } from "@vue/test-utils";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import MovesView from "./MovesView.vue";
import MoveTable from "@/components/business/MoveTable.vue";
import MoveRepairDialog from "@/components/business/MoveRepairDialog.vue";
import AppLayout from "@/layouts/AppLayout.vue";
import MigrationEstimate from "@/components/business/MigrationEstimate.vue";
import TaskProgress from "@/components/business/TaskProgress.vue";
import type { BootstrapData, MoveRow, TaskDescriptor, TaskEvent } from "@/types/domain";

const mocks = vi.hoisted(() => ({
  listMoves: vi.fn(), startRestore: vi.fn(), recoverMove: vi.fn(), cancelTask: vi.fn(),
  planMigration: vi.fn(), startRelocation: vi.fn(), chooseDirectory: vi.fn(),
  repairMove: vi.fn(), archivedMoves: vi.fn(),
}));
vi.mock("@/services/api", () => ({ api: mocks }));
vi.mock("@tauri-apps/api/window", () => ({ getCurrentWindow: () => ({ close: vi.fn() }) }));
const row: MoveRow = { id: "record", source: "C:\\Data", destination: "D:\\Data", createdAtUtc: "2026-11-08T00:00:00Z", status: "有效", stage: "Active", recoveryAvailable: true, repairLabel: null };
const bootstrap: BootstrapData = {
  version: "test", settings: { managedRoot: null, categoryRoots: {} }, managedLocations: [],
  drives: [], moves: [row], links: [], isAdministrator: true, defaultScanRoot: "C:\\Data",
  scanPresets: [], startupScanRoot: null, automaticManagedRoot: null, dataDirectory: "C:\\state",
};
const task: TaskDescriptor = {
  id: "task", kind: "restore", state: "running", canCancel: true, cancelRequested: false,
  percentage: null, phase: "copy", message: "copy", resultId: null,
  startedAtUtc: "2026-11-08T00:00:00Z", runningAtUtc: "2026-11-08T00:00:00Z", finishedAtUtc: null,
};
let mounted: VueWrapper | undefined;
beforeEach(() => vi.resetAllMocks());
afterEach(() => { mounted?.unmount(); mounted = undefined; });
function deferred<T>() {
  let resolve!: (value: T) => void;
  let reject!: (reason: Error) => void;
  const promise = new Promise<T>((yes, no) => { resolve = yes; reject = no; });
  return { promise, resolve, reject };
}
async function mountView() {
  const wrapper = shallowMount(MovesView, {
    props: { bootstrap },
    global: { stubs: { BaseButton: false, BaseDialog: { props: ["open"], template: '<div v-if="open"><slot /><slot name="footer" /></div>' } } },
  });
  mounted = wrapper;
  wrapper.getComponent(MoveTable).vm.$emit("select", row);
  await flushPromises();
  return wrapper;
}
function button(wrapper: VueWrapper, label: string) {
  const match = wrapper.findAllComponents({ name: "BaseButton" }).find((item) => item.text() === label);
  expect(match).toBeDefined();
  return match!;
}

describe("MovesView task submission", () => {
  it("shows the startup anomaly count and routes a right click to inspection without repairing anything", async () => {
    const lost = { ...row, status: "原链接丢失", recoveryAvailable: false, repairLabel: "修复异常" };
    const data = { ...bootstrap, moves: [lost] };
    const layout = mount(AppLayout, {
      props: { bootstrap: data, activeView: "moves", isAdministrator: true, theme: "system", status: "", busy: false },
      slots: { default: { components: { MovesView }, setup: () => ({ data }), template: '<MovesView :bootstrap="data" />' } },
      global: { stubs: { teleport: true, MoveRepairDialog: true } },
    });
    mounted = layout;
    expect(layout.get('[aria-label="1 条异常"]').text()).toBe("1");
    const original = layout.get('td[title="C:\\\\Data"]');
    expect(original.get("strong").text()).toBe("Data");
    expect(original.get(".parent").text()).toBe("C:\\");
    expect(layout.findComponent(MoveRepairDialog).exists()).toBe(false);
    await layout.get("tbody tr").trigger("contextmenu");
    const item = layout.findAll('[role="menuitem"]').find(el => el.text() === "修复异常");
    await item!.trigger("click");
    expect(layout.getComponent(MoveRepairDialog).props("row")).toEqual(lost);
    expect(mocks.repairMove).not.toHaveBeenCalled();
  });

  it("filters anomalies and only starts a requested restore after successful relinking", async () => {
    const wrapper = await mountView();
    const lost = { ...row, id: "lost", status: "原链接丢失", recoveryAvailable: false, repairLabel: "修复异常" };
    mocks.listMoves.mockResolvedValue([{ ...row, recoveryAvailable: false }, lost]);
    button(wrapper, "重新检查").vm.$emit("click");
    await flushPromises();
    expect(wrapper.emitted("checked")?.length).toBe(1);
    await wrapper.get('input[type="checkbox"]').setValue(true);
    const table = wrapper.getComponent(MoveTable);
    expect(table.props("rows")).toEqual([lost]);
    table.vm.$emit("repair", lost);
    await flushPromises();
    const request = { recordId: lost.id, action: "relink" };
    const pending = deferred<string>();
    mocks.repairMove.mockReturnValue(pending.promise);
    mocks.startRestore.mockResolvedValue(task);
    const dialog = wrapper.getComponent(MoveRepairDialog);
    dialog.vm.$emit("submit", request, true);
    dialog.vm.$emit("submit", request, true);
    expect(mocks.repairMove).toHaveBeenCalledTimes(1);
    expect(mocks.startRestore).not.toHaveBeenCalled();
    pending.resolve("已重建");
    await flushPromises();
    expect(mocks.startRestore).toHaveBeenCalledWith(lost.id, expect.any(Function));
    expect(wrapper.emitted("refreshData")).toHaveLength(1);
  });

  it("restores archived metadata without starting any file transfer", async () => {
    const wrapper = await mountView();
    mocks.archivedMoves.mockResolvedValue([row]);
    mocks.repairMove.mockResolvedValue("已恢复记录");
    button(wrapper, "已归档").vm.$emit("click");
    await flushPromises();
    button(wrapper, "恢复记录").vm.$emit("click");
    await flushPromises();
    expect(mocks.repairMove).toHaveBeenCalledWith({ recordId: row.id, action: "unarchive" });
    expect(mocks.startRestore).not.toHaveBeenCalled();
    expect(wrapper.emitted("refreshData")).toHaveLength(1);
  });

  it("relocates only active data after preflight, keeping the original source separate", async () => {
    const wrapper = await mountView();
    expect(button(wrapper, "二次迁移").attributes("disabled")).toBeDefined();
    const active = { ...row, recoveryAvailable: false };
    await wrapper.setProps({ bootstrap: { ...bootstrap, moves: [active] } });
    mocks.chooseDirectory.mockResolvedValue("E:/Managed");
    mocks.planMigration.mockResolvedValue({ available: true, destination: "E:/Managed/Data" });
    mocks.startRelocation.mockResolvedValue({ ...task, kind: "migration" });
    button(wrapper, "二次迁移").vm.$emit("click");
    await flushPromises();
    expect(mocks.planMigration).toHaveBeenCalledWith(row.source, "E:/Managed");
    const start = button(wrapper, "开始二次迁移");
    expect(start.attributes("disabled")).toBeDefined();
    const check = wrapper.getComponent(MigrationEstimate);
    expect(check.props("recordId")).toBe(row.id);
    check.vm.$emit("ready", true);
    await flushPromises();
    start.vm.$emit("click");
    start.vm.$emit("click");
    await flushPromises();
    expect(mocks.startRelocation).toHaveBeenCalledTimes(1);
    expect(mocks.startRelocation).toHaveBeenCalledWith(row.id,
      { source: row.destination, destination: "E:/Managed/Data" }, expect.any(Function));
    expect(mocks.startRestore).not.toHaveBeenCalled();
  });
  it("guards repeated refreshes and ignores results older than new bootstrap data", async () => {
    const pending = deferred<MoveRow[]>();
    mocks.listMoves.mockReturnValue(pending.promise);
    const wrapper = await mountView();
    const refresh = button(wrapper, "重新检查");
    refresh.vm.$emit("click");
    refresh.vm.$emit("click");
    expect(mocks.listMoves).toHaveBeenCalledTimes(1);
    await wrapper.setProps({ bootstrap: { ...bootstrap, moves: [] } });
    pending.resolve([row]);
    await flushPromises();
    expect(wrapper.getComponent(MoveTable).props("rows")).toEqual([]);
    expect(refresh.attributes("disabled")).toBeUndefined();
  });

  it("guards restore submission and disables cancellation once cutover starts", async () => {
    const pending = deferred<TaskDescriptor>();
    let onEvent!: (event: TaskEvent) => void;
    mocks.startRestore.mockImplementation((_id: string, callback: typeof onEvent) => { onEvent = callback; return pending.promise; });
    const wrapper = await mountView();
    button(wrapper, "还原选中项").vm.$emit("click");
    await flushPromises();
    const restore = button(wrapper, "开始还原");
    restore.vm.$emit("click");
    restore.vm.$emit("click");
    expect(mocks.startRestore).toHaveBeenCalledTimes(1);
    pending.resolve(task);
    await flushPromises();
    onEvent({ type: "progress", task: { ...task, phase: "switch", canCancel: false } });
    await flushPromises();
    const stop = button(wrapper, "安全收尾中");
    expect(stop.attributes("disabled")).toBeDefined();
    stop.vm.$emit("click");
    expect(mocks.cancelTask).not.toHaveBeenCalled();
    onEvent({ type: "progress", task });
    await flushPromises();
    expect(button(wrapper, "安全收尾中").attributes("disabled")).toBeDefined();
    onEvent({ type: "completed", task: { ...task, state: "completed", canCancel: false }, summary: "done" });
    await flushPromises();
    expect(button(wrapper, "重新检查").attributes("disabled")).toBeUndefined();
  });

  it("blocks repeated recovery and releases controls on failure without a fake stop action", async () => {
    const pending = deferred<string>();
    mocks.recoverMove.mockReturnValue(pending.promise);
    const wrapper = await mountView();
    const recover = button(wrapper, "恢复中断操作");
    recover.vm.$emit("click");
    recover.vm.$emit("click");
    await flushPromises();
    expect(mocks.recoverMove).toHaveBeenCalledTimes(1);
    expect(recover.attributes("disabled")).toBeDefined();
    expect(wrapper.findAll("button").some((item) => item.text() === "停止")).toBe(false);
    pending.reject(new Error("recovery failed"));
    await flushPromises();
    expect(recover.attributes("disabled")).toBeUndefined();
    expect(wrapper.emitted("notify")?.at(-1)).toEqual(["recovery failed", "error"]);
  });

  it("does not replace a new restore with an old cancellation response", async () => {
    const pendingCancel = deferred<TaskDescriptor>();
    mocks.cancelTask.mockReturnValue(pendingCancel.promise);
    let onEvent!: (event: TaskEvent) => void;
    mocks.startRestore.mockImplementation((_id: string, callback: typeof onEvent) => { onEvent = callback; return Promise.resolve(task); });
    const wrapper = await mountView();
    button(wrapper, "还原选中项").vm.$emit("click");
    await flushPromises();
    button(wrapper, "开始还原").vm.$emit("click");
    await flushPromises();
    button(wrapper, "停止").vm.$emit("click");
    onEvent({ type: "completed", task: { ...task, state: "completed", canCancel: false }, summary: "done" });
    await flushPromises();
    wrapper.getComponent(MoveTable).vm.$emit("select", row);
    mocks.startRestore.mockResolvedValueOnce({ ...task, id: "next" });
    button(wrapper, "还原选中项").vm.$emit("click");
    await flushPromises();
    button(wrapper, "开始还原").vm.$emit("click");
    await flushPromises();
    pendingCancel.resolve({ ...task, state: "cancelled", canCancel: false, cancelRequested: true });
    await flushPromises();
    expect(wrapper.getComponent(TaskProgress).props("task").id).toBe("next");
  });
});
