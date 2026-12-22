// End-to-end transfer smoke test on the local backend: create a folder and a
// file through the file panel, drop that file onto the same folder (which
// exercises the queue with a rename conflict), and clean up through the UI.
import { expect, open, test } from "nsh/test";

test("uploads a dropped file through the transfer queue", async () => {
  const id = `${Date.now()}-${Math.floor(Math.random() * 1000)}`;
  const folder = `ferry-transfer-${id}`;

  const app = await open("./App.tsx", { width: 1280, height: 800, platform: "macos" });
  await app.press("id:open-local");
  await app.waitFor("id:file-newdir");

  await app.press("id:file-newdir");
  await app.type("id:file-newdir-name", folder);
  await app.press("id:file-newdir-create");
  await app.waitFor(`id:file-entry-${folder}`);
  await app.press(`id:file-entry-${folder}`);
  await app.waitUntil(() => app.texts().some((text) => text.endsWith(`/${folder}`)), { timeout: 5000 });

  const folderPath = app.texts().find((text) => text.endsWith(`/${folder}`));
  if (!folderPath) throw new Error("file panel did not show the new folder path");

  // Create the source file through the panel and save some text in the editor.
  await app.press("id:file-newfile");
  await app.type("id:file-newfile-name", "source.txt");
  await app.press("id:file-newfile-create");
  await app.waitFor("id:editor-area");
  await app.type("id:editor-area", "hello transfer");
  await app.press("id:editor-save");
  await app.waitFor("text:已保存");
  await app.press("id:editor-close");

  // Drop the file onto its own folder: the queue renames the target.
  await app.dropFiles("id:file-panel", [`file://${folderPath}/source.txt`]);
  await app.waitFor("id:transfer-pill", { timeout: 8000 });
  await app.press("id:transfer-pill");
  await app.waitFor("text:已完成", { timeout: 15000 });
  await app.press("text:关闭");

  await app.waitFor("id:file-refresh");
  await app.press("id:file-refresh");
  await app.waitFor("id:file-entry-source (1).txt");

  // The copied file opens with the same content.
  await app.press("id:file-entry-source (1).txt");
  await app.waitFor("id:editor-area");
  expect(app.texts().join("\n")).toContain("hello transfer");
  await app.press("id:editor-close");

  // Clean up: delete both files, then the folder.
  for (const name of ["source (1).txt", "source.txt"]) {
    await app.press(`id:file-actions-${name}`);
    await app.press("id:file-action-delete");
    await app.press("id:file-delete-confirm");
    await app.waitUntil(() => !app.texts().includes(name), { timeout: 5000 });
  }
  await app.press("id:file-up");
  await app.waitFor(`id:file-entry-${folder}`);
  await app.press(`id:file-actions-${folder}`);
  await app.press("id:file-action-delete");
  await app.press("id:file-delete-confirm");
  await app.waitUntil(() => !app.texts().includes(folder), { timeout: 5000 });
});

test("renames, chmods and drops a file onto the terminal", async () => {
  const id = `${Date.now()}-${Math.floor(Math.random() * 1000)}`;
  const folder = `ferry-wsdrop-${id}`;
  const source = `ws-source-${id}.txt`;
  const renamed = `ws-renamed-${id}.txt`;

  const app = await open("./App.tsx", { width: 1280, height: 800, platform: "macos" });
  await app.press("id:open-local");
  await app.waitFor("id:file-newdir");
  await app.press("id:file-newdir");
  await app.type("id:file-newdir-name", folder);
  await app.press("id:file-newdir-create");
  await app.waitFor(`id:file-entry-${folder}`);
  await app.press(`id:file-entry-${folder}`);
  await app.waitUntil(() => app.texts().some((text) => text.endsWith(`/${folder}`)), { timeout: 5000 });
  const folderPath = app.texts().find((text) => text.endsWith(`/${folder}`));
  if (!folderPath) throw new Error("file panel did not show the new folder path");

  await app.press("id:file-newfile");
  await app.type("id:file-newfile-name", source);
  await app.press("id:file-newfile-create");
  await app.waitFor("id:editor-area");
  await app.type("id:editor-area", "workspace drop");
  await app.press("id:editor-save");
  await app.waitFor("text:已保存");
  await app.press("id:editor-close");

  // chmod 600 and verify the action dialog reports it.
  await app.press(`id:file-actions-${source}`);
  await app.press("id:file-action-chmod");
  await app.clear("id:file-chmod-input");
  await app.type("id:file-chmod-input", "600");
  await app.press("id:file-chmod-confirm");
  await app.press("id:file-refresh");
  await app.waitUntil(() => app.texts().includes("14 B"), { timeout: 5000 });
  await app.press(`id:file-actions-${source}`);
  await app.waitUntil(() => app.texts().some((text) => text.includes("当前 600")), { timeout: 5000 });

  // Rename through the same action menu.
  await app.press("id:file-action-rename");
  await app.clear("id:file-rename-input");
  await app.type("id:file-rename-input", renamed);
  await app.press("id:file-rename-confirm");
  await app.waitFor(`id:file-entry-${renamed}`);

  // Drop it on the terminal area: it uploads to the terminal's cwd (home).
  await app.dropFiles("id:workspace-drop", [`file://${folderPath}/${renamed}`]);
  await app.waitFor("id:transfer-pill", { timeout: 8000 });
  await app.press("id:transfer-pill");
  await app.waitFor("text:已完成", { timeout: 15000 });
  await app.press("text:关闭");

  await app.press("id:file-up");
  await app.press("id:file-refresh");
  await app.waitFor(`id:file-entry-${renamed}`, { timeout: 8000 });
  await app.press(`id:file-entry-${renamed}`);
  await app.waitFor("id:editor-area");
  expect(app.texts().join("\n")).toContain("workspace drop");
  await app.press("id:editor-close");

  await app.press(`id:file-actions-${renamed}`);
  await app.press("id:file-action-delete");
  await app.press("id:file-delete-confirm");
  await app.waitUntil(() => !app.texts().includes(renamed), { timeout: 5000 });

  await app.press(`id:file-entry-${folder}`);
  await app.press(`id:file-actions-${renamed}`);
  await app.press("id:file-action-delete");
  await app.press("id:file-delete-confirm");
  await app.waitUntil(() => !app.texts().includes(renamed), { timeout: 5000 });
  await app.press("id:file-up");
  await app.waitFor(`id:file-entry-${folder}`);
  await app.press(`id:file-actions-${folder}`);
  await app.press("id:file-action-delete");
  await app.press("id:file-delete-confirm");
  await app.waitUntil(() => !app.texts().includes(folder), { timeout: 5000 });
});
