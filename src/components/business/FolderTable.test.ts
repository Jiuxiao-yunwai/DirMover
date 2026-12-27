// @vitest-environment jsdom

import { nextTick } from "vue";
import { shallowMount } from "@vue/test-utils";
import { describe, expect, it } from "vitest";
import FolderTable from "./FolderTable.vue";
import type { FolderRow } from "@/types/domain";

const row = (name: string): FolderRow => ({
  name,
  fullPath: `C:\\Root\\${name}`,
  bytes: 100,
  allocatedBytes: 128,
  fileCount: 1,
  linkCount: 0,
  errorCount: 0,
  isLink: false,
  linkTarget: null,
  note: "",
  measured: true,
});

const rows = [row("One"), row("Two")];

describe("FolderTable multi-selection", () => {
  it("toggles an individual row without replacing the other selections", async () => {
    const wrapper = shallowMount(FolderTable, {
      props: {
        rows,
        selectedPaths: [rows[0].fullPath],
        sortField: "name",
        sortDirection: "ascending",
        totalAllocatedBytes: 256,
      },
    });

    const checkboxes = wrapper.findAll<HTMLInputElement>("tbody input[type='checkbox']");
    expect(checkboxes[0].element.checked).toBe(true);
    expect(checkboxes[1].element.checked).toBe(false);

    await wrapper.findAll("tbody tr")[1].trigger("click");
    expect(wrapper.emitted("toggle")?.[0]).toEqual([rows[1]]);
  });

  it("reports select-all and exposes the mixed selection state", async () => {
    const wrapper = shallowMount(FolderTable, {
      props: {
        rows,
        selectedPaths: [rows[0].fullPath],
        sortField: "name",
        sortDirection: "ascending",
        totalAllocatedBytes: 256,
      },
    });

    const selectAll = wrapper.find<HTMLInputElement>("thead input[type='checkbox']");
    expect(selectAll.element.indeterminate).toBe(true);
    await selectAll.trigger("change");
    expect(wrapper.emitted("toggleAll")).toHaveLength(1);
  });

  it("resizes every column from its keyboard-accessible separator", async () => {
    const wrapper = shallowMount(FolderTable, {
      props: {
        rows,
        selectedPaths: [],
        sortField: "name",
        sortDirection: "ascending",
        totalAllocatedBytes: 256,
      },
    });

    const handles = wrapper.findAll(".resize-handle");
    expect(handles).toHaveLength(7);
    const headerWidths = [42, 420, 140, 140, 140, 120, 160];
    wrapper.findAll("thead th").forEach((header, index) => {
      header.element.getBoundingClientRect = () => ({
        width: headerWidths[index],
      }) as DOMRect;
    });
    await handles[1].trigger("keydown", { key: "ArrowRight" });

    const folderPercentage = Number.parseFloat(
      wrapper.findAll<HTMLTableColElement>("col")[1].element.style.width,
    );
    expect(folderPercentage).toBeCloseTo((432 / 1162) * 100);
    expect(wrapper.find("table").attributes("style")).toBeUndefined();
  });

  it("drags narrow columns without sorting and resets them on double-click", async () => {
    const wrapper = shallowMount(FolderTable, {
      props: {
        rows, selectedPaths: [], sortField: "name", sortDirection: "ascending", totalAllocatedBytes: 256,
      },
    });
    const widths = [42, 170, 102, 138, 102, 78, 106];
    wrapper.findAll("th").forEach((header, i) => {
      header.element.getBoundingClientRect = () => ({ width: widths[i] }) as DOMRect;
    });
    const handle = wrapper.get('[aria-label="调整文件夹列宽度"]');
    const column = wrapper.findAll<HTMLTableColElement>("col")[1].element;
    handle.element.dispatchEvent(new MouseEvent("pointerdown", { clientX: 212 }));
    window.dispatchEvent(new MouseEvent("pointermove", { clientX: 236 }));
    window.dispatchEvent(new MouseEvent("pointerup"));
    window.dispatchEvent(new MouseEvent("pointermove", { clientX: 220 }));
    await nextTick();
    expect(Number.parseFloat(column.style.width)).toBeCloseTo((194 / 738) * 100);
    await handle.trigger("dblclick");
    expect(column.style.width).toBe("");
    expect(wrapper.emitted("sort")).toBeUndefined();
    wrapper.unmount();
  });

  it("shows and sorts logical and local allocated sizes independently", async () => {
    const wrapper = shallowMount(FolderTable, {
      props: {
        rows: [{ ...row("Moved"), isLink: true, note: "已迁移", allocatedBytes: 0, changeBytes: -128 }],
        selectedPaths: [], sortField: "bytes", sortDirection: "descending", totalAllocatedBytes: 0,
      },
    });
    const headers = wrapper.findAll("th");
    expect(headers.slice(2, 4).map((header) => header.text())).toEqual(["逻辑占用", "实际占用"]);
    expect(wrapper.findAll("td").slice(2, 4).map((cell) => cell.text())).toEqual(["100 B", "0 B"]);
    expect(wrapper.findAll("td")[4].text()).toBe("−128 B");
    expect(wrapper.get(".status").text()).toBe("已迁移");
    await headers[2].get("button").trigger("click");
    await headers[3].get("button").trigger("click");
    expect(wrapper.emitted("sort")).toEqual([["bytes"], ["allocatedBytes"]]);
  });
});
