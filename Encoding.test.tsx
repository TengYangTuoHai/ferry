// Editor encoding / BOM / line-ending round trip on the local backend.
import { expect, open, test } from "nsh/test";
import { Ferry } from "ferry-native";

test("saves GBK, CRLF and UTF-16 with BOM", async () => {
  const id = `${Date.now()}-${Math.floor(Math.random() * 1000)}`;
  const folder = `ferry-enc-${id}`;
  const file = "encoded.txt";
  const app = await open("./App.tsx", { width: 1280, height: 800, platform: "macos" });
  await app.press("id:open-local");
  await app.waitFor("id:file-newdir");
  await app.press("id:file-newdir");
  await app.type("id:file-newdir-name", folder);
  await app.press("id:file-newdir-create");
  await app.waitFor(`id:file-entry-${folder}`);
  await app.press(`id:file-entry-${folder}`);
  await app.waitUntil(() => app.texts().some((t) => t.endsWith(`/${folder}`)), { timeout: 5000 });
  const folderPath = app.texts().find((t) => t.endsWith(`/${folder}`));
  if (!folderPath) throw new Error("no folder path");

  await app.press("id:file-newfile");
  await app.type("id:file-newfile-name", file);
  await app.press("id:file-newfile-create");
  await app.waitFor("id:editor-area");
  await app.type("id:editor-area", "hello 你好\nsecond line");

  await app.press("id:editor-encoding");
  await app.press("id:encoding-gbk");
  await app.press("id:eol-crlf");
  await app.press("id:encoding-apply");
  await app.press("id:editor-save");
  await app.waitFor("text:已保存");

  const read = async () => JSON.parse(await Ferry.localRead(`${folderPath}/${file}`));
  let saved = await read();
  expect(saved.encoding).toBe("gbk");
  expect(saved.lineEnding).toBe("crlf");
  expect(saved.bom).toBe(false);
  expect(saved.content).toBe("hello 你好\nsecond line");

  await app.press("id:editor-close");
  await app.press(`id:file-entry-${file}`);
  await app.waitFor("id:editor-area");
  await app.waitUntil(() => app.texts().some((t) => t.includes("GBK") && t.includes("CRLF")), { timeout: 5000 });

  await app.press("id:editor-encoding");
  await app.press("id:encoding-utf-16le");
  await app.press("id:encoding-bom");
  await app.press("id:encoding-apply");
  await app.press("id:editor-save");
  await app.waitFor("text:已保存");
  saved = await read();
  expect(saved.encoding).toBe("utf-16le");
  expect(saved.bom).toBe(true);
  expect(saved.lineEnding).toBe("crlf");
  expect(saved.content).toBe("hello 你好\nsecond line");
  await app.press("id:editor-close");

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
});
