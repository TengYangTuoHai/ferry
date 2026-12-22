// Download smoke test: the save dialog is stubbed to a path inside the folder
// the file panel shows, so the copied bytes are checked through the editor.
import { expect, open, test } from "nsh/test";

test("downloads a file through the transfer queue", async () => {
  const id = `${Date.now()}-${Math.floor(Math.random() * 1000)}`;
  const folder = `ferry-download-${id}`;
  let downloadTarget = "";

  const app = await open("./App.tsx", {
    width: 1280,
    height: 800,
    platform: "macos",
    modules: {
      "nsh/desktop": { pickSavePath: () => downloadTarget },
    },
  });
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
  downloadTarget = `${folderPath}/downloaded.txt`;

  await app.press("id:file-newfile");
  await app.type("id:file-newfile-name", "source.txt");
  await app.press("id:file-newfile-create");
  await app.waitFor("id:editor-area");
  await app.type("id:editor-area", "download me");
  await app.press("id:editor-save");
  await app.waitFor("text:已保存");
  await app.press("id:editor-close");

  await app.press("id:file-actions-source.txt");
  await app.press("id:file-action-download");
  await app.waitFor("id:transfer-pill", { timeout: 8000 });
  await app.press("id:transfer-pill");
  await app.waitFor("text:已完成", { timeout: 15000 });
  await app.press("text:关闭");

  await app.press("id:file-refresh");
  await app.waitFor("id:file-entry-downloaded.txt");
  await app.press("id:file-entry-downloaded.txt");
  await app.waitFor("id:editor-area");
  expect(app.texts().join("\n")).toContain("download me");
  await app.press("id:editor-close");

  for (const name of ["downloaded.txt", "source.txt"]) {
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
