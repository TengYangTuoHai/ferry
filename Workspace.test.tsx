// Restores tabs, split and the open editor from Storage.
import { expect, open, test } from "nsh/test";

test("restores workspace tabs and split", async () => {
  const state = {
    tabs: 2,
    titles: { "term-1": "alpha", "term-2": "beta" },
    activeTab: "term-2",
    splitWith: "term-1",
    sidebarOpen: true,
    editorPath: "testdata/ssh/config",
  };
  const app = await open("./App.tsx", {
    width: 1280,
    height: 800,
    platform: "macos",
    storage: { "ferry.workspace.__local__": JSON.stringify(state) },
  });
  await app.press("id:open-local");
  await app.waitFor("id:tab-term-2", { timeout: 8000 });
  await app.waitFor("id:collapse-panes", { timeout: 5000 });
  await app.waitFor("id:tab-editor", { timeout: 5000 });

  const saved = () => JSON.parse(app.storage()["ferry.workspace.__local__"]) as Record<string, unknown>;
  await app.waitUntil(() => saved().tabs === 2 && saved().activeTab === "term-2", { timeout: 5000 });
  expect(String(saved().editorPath)).toContain("testdata/ssh/config");
  expect((saved().panes as string[]).length).toBe(2);
  const beforeRatio = (saved().paneRatios as number[])[0];
  await app.drag("id:split-divider-0", { x: 120, y: 0 });
  await app.waitUntil(
    () => (saved().paneRatios as number[])[0] > beforeRatio + 0.03,
    { timeout: 5000 },
  );

  await app.press("id:toggle-files");
  await app.waitUntil(() => saved().sidebarOpen === false, { timeout: 5000 });
  expect(app.shows("id:file-panel")).toBe(false);

  await app.press("id:new-session");
  await app.waitUntil(() => saved().tabs === 3, { timeout: 5000 });
  expect((saved().panes as string[]).length).toBe(1);
});

test("restores the open editor", async () => {
  const state = {
    tabs: 1,
    activeTab: "editor",
    splitWith: null,
    sidebarOpen: true,
    editorPath: "testdata/ssh/config",
  };
  const app = await open("./App.tsx", {
    width: 1280,
    height: 800,
    platform: "macos",
    storage: { "ferry.workspace.__local__": JSON.stringify(state) },
  });
  await app.press("id:open-local");
  await app.waitFor("id:editor-area", { timeout: 8000 });
  expect(app.texts().join("\n")).toContain("test-import-alpha");
  const saved = () => JSON.parse(app.storage()["ferry.workspace.__local__"]) as Record<string, unknown>;
  await app.waitUntil(() => saved().activeTab === "editor", { timeout: 5000 });
});


test("adds and collapses up to four panes", async () => {
  const app = await open("./App.tsx", { width: 1280, height: 800, platform: "macos" });
  await app.press("id:open-local");
  await app.waitFor("id:terminal-view", { timeout: 8000 });
  const saved = () => JSON.parse(app.storage()["ferry.workspace.__local__"]) as Record<string, unknown>;
  await app.waitFor("id:add-pane");
  await app.press("id:add-pane");
  await app.waitFor("id:add-pane");
  await app.press("id:add-pane");
  await app.waitFor("id:add-pane");
  await app.press("id:add-pane");
  await app.waitUntil(() => (saved().panes as string[]).length === 4, { timeout: 5000 });
  await app.waitFor("id:split-divider-2", { timeout: 5000 });
  expect(app.shows("id:add-pane")).toBe(false);
  await app.press("id:collapse-panes");
  await app.waitUntil(() => (saved().panes as string[]).length === 1, { timeout: 5000 });
  expect(app.shows("id:collapse-panes")).toBe(false);
});
