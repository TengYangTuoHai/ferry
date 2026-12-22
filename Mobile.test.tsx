// Phone-width layout: host list wraps, the SSH file panel is a full-width
// sheet, and split controls are hidden.
import { expect, open, test } from "nsh/test";

test("uses a compact phone layout", async () => {
  const app = await open("./App.tsx", { width: 390, height: 844, platform: "macos" });
  await app.waitFor("id:new-host-top");
  const button = app.layout("id:new-host-top");
  if (button) expect(button.x + button.width).toBeLessThanOrEqual(390);

  await app.press("id:open-local");
  await app.waitFor("id:terminal-view", { timeout: 8000 });
  expect(app.shows("id:add-pane")).toBe(false);
  expect(app.shows("id:file-panel")).toBe(false);

  await app.press("id:toggle-files");
  await app.waitFor("id:file-panel");
  const panel = app.layout("id:file-panel");
  if (panel) expect(panel.width).toBeGreaterThan(300);

  await app.press("id:toggle-files");
  await app.waitUntil(() => !app.shows("id:file-panel"), { timeout: 5000 });
});
