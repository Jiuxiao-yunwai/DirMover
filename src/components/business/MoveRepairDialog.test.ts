// @vitest-environment jsdom
import { flushPromises, mount, type VueWrapper } from "@vue/test-utils";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import type { MoveRow, RepairPreview } from "@/types/domain";
import MoveRepairDialog from "./MoveRepairDialog.vue";

const mocks = vi.hoisted(() => ({ inspectMove: vi.fn(), chooseDirectory: vi.fn() }));
vi.mock("@/services/api", () => ({ api: mocks }));

const row: MoveRow = {
  id: "lost", source: "C:\\Data", destination: "D:\\Data", createdAtUtc: "2026-12-25T12:00:00Z",
  stage: "Active", status: "原链接丢失", recoveryAvailable: false, repairLabel: "修复异常",
};
const preview: RepairPreview = {
  check: { source: row.source, destination: row.destination, original: "missing",
    target: { directory: "a-ff" }, candidate: null, differentVolume: false, preserved: null },
  status: row.status, actions: ["relink", "archive"], originalInfo: null,
  targetInfo: { bytes: 4096, files: 16, modified: row.createdAtUtc, marker: "标记匹配", skipped: 0 },
};
let dialog: VueWrapper;
beforeEach(() => vi.resetAllMocks());
afterEach(() => dialog.unmount());
async function show() {
  dialog = mount(MoveRepairDialog, {
    props: { row, busy: false },
    global: { stubs: { teleport: true, transition: false } },
  });
  await flushPromises();
}
function button(label: string) {
  const match = dialog.findAll("button").find(item => item.text() === label);
  expect(match).toBeDefined();
  return match!;
}

describe("MoveRepairDialog", () => {
  it("requires a conscious choice and passes the exact inspected snapshot", async () => {
    mocks.inspectMove.mockResolvedValue(preview);
    await show();
    expect(dialog.text()).toContain("16 个文件");
    expect(button("确认处理").attributes("disabled")).toBeDefined();
    await dialog.get('input[value="restore"]').setValue();
    expect(dialog.emitted("submit")).toBeUndefined();
    await button("确认移回原位置").trigger("click");
    expect(dialog.emitted("submit")?.[0]).toEqual([
      { recordId: row.id, action: "relink", expected: preview.check, confirmVolume: false }, true,
    ]);
  });

  it("does not offer any write operation if checking failed", async () => {
    mocks.inspectMove.mockRejectedValue(new Error("磁盘不可用"));
    await show();
    expect(dialog.get('[role="alert"]').text()).toContain("磁盘不可用");
    expect(dialog.findAll("input")).toHaveLength(0);
    expect(dialog.emitted("submit")).toBeUndefined();
  });

  it("requires an extra confirmation after selecting a verified directory on a different volume", async () => {
    const moved = { ...preview.check, candidate: "E:\\Data", differentVolume: true };
    mocks.inspectMove.mockResolvedValueOnce({ ...preview, check: { ...preview.check, target: "missing" },
      actions: ["locate", "archive"], targetInfo: null })
      .mockResolvedValueOnce({ ...preview, check: moved, actions: ["locate"] });
    mocks.chooseDirectory.mockResolvedValue(moved.candidate);
    await show();
    await dialog.get('input[value="locate"]').setValue();
    expect(button("确认重新定位目标").attributes("disabled")).toBeDefined();
    await button("选择数据目录").trigger("click");
    await flushPromises();
    expect(mocks.inspectMove).toHaveBeenLastCalledWith(row.id, moved.candidate);
    expect(button("确认重新定位目标").attributes("disabled")).toBeDefined();
    await dialog.get('input[type="checkbox"]').setValue(true);
    await button("确认重新定位目标").trigger("click");
    expect(dialog.emitted("submit")?.[0]).toEqual([
      { recordId: row.id, action: "locate", expected: moved, confirmVolume: true }, false,
    ]);
  });

  it("shows both directories and the preserved path before accepting a conflict", async () => {
    mocks.inspectMove.mockResolvedValue({ ...preview, actions: ["keepDestination", "archive"],
      originalInfo: { ...preview.targetInfo, files: 18, skipped: 1 }, check: { ...preview.check, preserved: "C:\\Data.backup" } });
    await show();
    expect(dialog.text()).toContain("18 个文件");
    expect(dialog.text()).toContain("统计不完整");
    await dialog.get('input[value="keepDestination"]').setValue();
    expect(dialog.text()).toContain("C:\\Data.backup");
    await button("确认继续使用目标目录").trigger("click");
    expect(dialog.emitted("submit")?.[0]?.[0]).toMatchObject({ action: "keepDestination" });
  });
});
