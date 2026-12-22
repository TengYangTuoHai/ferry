// Unsaved editor state: clicking the already-open file must not reload it,
// and leaving the workspace must ask before dropping edits.
import { expect, open, test } from "nsh/test";

test("keeps unsaved edits and confirms before leaving", async () => {
  const id = `${Date.now()}-${Math.floor(Math.random() * 1000)}`;
  const folder = `ferry-dirty-${id}`;
  const file = "notes.txt";

  const app = await open("./App.tsx", { width: 1280, height: 800, platform: "macos" });
  await app.press("id:open-local");
  await app.waitFor("id:file-newdir");
  await app.press("id:file-newdir");
  await app.type("id:file-newdir-name", folder);
  await app.press("id:file-newdir-create");
  await app.waitFor(`id:file-entry-${folder}`);
  await app.press(`id:file-entry-${folder}`);
  await app.waitUntil(() => app.texts().some((text) => text.endsWith(`/${folder}`)), { timeout: 5000 });

  await app.press("id:file-newfile");
  await app.type("id:file-newfile-name", file);
  await app.press("id:file-newfile-create");
  await app.waitFor("id:editor-area");
  await app.type("id:editor-area", "keep these edits");
  expect(app.texts().join("\n")).toContain("keep these edits");

  // Opening the same file again must keep the buffer instead of reloading it.
  await app.press(`id:file-entry-${file}`);
  await app.waitFor("id:editor-area");
  expect(app.texts().join("\n")).toContain("keep these edits");

  // Leaving with unsaved changes asks first; cancelling stays put.
  await app.press("id:workspace-back");
  await app.waitFor("text:有未保存的修改");
  await app.press("id:discard-cancel");
  await app.waitUntil(() => !app.shows("text:有未保存的修改"), { timeout: 5000 });
  expect(app.shows("id:workspace-back")).toBe(true);

  // Confirming goes back to the host list and drops the edits.
  await app.press("id:workspace-back");
  await app.waitFor("text:有未保存的修改");
  await app.press("id:discard-confirm");
  await app.waitFor("id:new-host-top", { timeout: 5000 });

  // Reopen to clean up the temporary folder; the editor restores the file
  // from disk (edits were discarded) and deleting it closes the editor.
  await app.press("id:open-local");
  await app.waitFor(`id:file-entry-${folder}`, { timeout: 8000 });
  await app.press(`id:file-entry-${folder}`);
  await app.waitFor(`id:file-entry-${file}`);
  await app.press(`id:file-actions-${file}`);
  await app.press("id:file-action-delete");
  await app.press("id:file-delete-confirm");
  await app.waitUntil(() => !app.texts().includes(file), { timeout: 5000 });
  await app.press("id:file-up");
  await app.waitFor(`id:file-entry-${folder}`);
  await app.press(`id:file-actions-${folder}`);
  await app.press("id:file-action-delete");
  await app.press("id:file-delete-confirm");
  await app.waitUntil(() => !app.texts().includes(folder), { timeout: 5000 });

  await app.press("id:workspace-back");
  await app.waitFor("id:new-host-top");
});
