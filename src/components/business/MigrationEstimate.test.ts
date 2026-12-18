// @vitest-environment jsdom
import { flushPromises, mount } from "@vue/test-utils";
import { expect, it, vi } from "vitest";
import { api } from "@/services/api";
import MigrationEstimate from "./MigrationEstimate.vue";

vi.mock("@/services/api", () => ({ api: { estimateMigration: vi.fn() } }));

it("aggregates both sides of a batch without counting drive free space twice", async () => {
  const drive = { fileSystem: "NTFS", fixed: true, ready: true, totalBytes: 1000 };
  vi.mocked(api.estimateMigration).mockResolvedValue({
    source: { ...drive, root: "C:", freeBytes: 100 },
    target: { ...drive, root: "D:", freeBytes: 900 },
    releasedBytes: 50,
    requiredBytes: 80,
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
  wrapper.unmount();
});
