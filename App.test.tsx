// Headless smoke tests: host list, add-host dialog and SQLite persistence.
// The test removes the host it creates so local test data stays clean.
import { expect, open, test } from "nsh/test";

test("opens the host list and creates a host", async () => {
  const app = await open("./App.tsx", { width: 1280, height: 800 });
  await app.waitFor("text:Ferry");
  expect(app.texts()).toContain("主机");

  const addButton = app.shows("id:new-host-empty") ? "id:new-host-empty" : "id:new-host-top";
  await app.press(addButton);

  await app.type("id:host-name", "Ferry Test Box");
  await app.type("id:host-address", "127.0.0.1");
  await app.type("id:host-username", "tester");
  await app.type("id:host-password", "secret");
  await app.press("id:host-save");

  await app.waitFor("text:Ferry Test Box");
  expect(app.texts()).toContain("tester@127.0.0.1:22");

  // Clean up: edit the host and confirm deletion (two presses).
  await app.press("id:edit-host-Ferry Test Box");
  await app.press("id:host-delete");
  await app.press("id:host-delete");
  await app.waitUntil(() => !app.texts().includes("Ferry Test Box"));
});
