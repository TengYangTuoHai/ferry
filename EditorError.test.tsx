// A failed editor open must be visible even when the file sidebar is hidden.
import { expect, open, test } from "nsh/test";

test("shows editor load errors with the sidebar closed", async () => {
  const missing = `/tmp/ferry-missing-${Date.now()}-${Math.floor(Math.random() * 1000)}.txt`;
  const state = {
    tabs: 1,
    activeTab: "editor",
    editorPath: missing,
    sidebarOpen: false,
  };
  const app = await open("./App.tsx", {
    width: 1280,
    height: 800,
    platform: "macos",
    storage: { "ferry.workspace.__local__": JSON.stringify(state) },
  });
  await app.press("id:open-local");
  await app.waitFor("id:editor-error", { timeout: 8000 });
  expect(app.texts().join("\n")).toContain("读取文件信息失败");
  expect(app.shows("id:file-panel")).toBe(false);

  await app.press("text:关闭提示");
  await app.waitUntil(() => !app.shows("id:editor-error"), { timeout: 5000 });
  await app.press("id:workspace-back");
  await app.waitFor("id:new-host-top");
});
