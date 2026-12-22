// File panel filtering and name validation (path separators are rejected so
// a name cannot escape the directory being shown).
import { expect, open, test } from "nsh/test";

test("filters entries and rejects path-like names", async () => {
  const id = `${Date.now()}-${Math.floor(Math.random() * 1000)}`;
  const folder = `ferry-filter-${id}`;
  const alpha = `alpha-${id}.txt`;
  const beta = `beta-${id}.txt`;

  const app = await open("./App.tsx", { width: 1280, height: 800, platform: "macos" });
  await app.press("id:open-local");
  await app.waitFor("id:file-newdir");
  await app.press("id:file-newdir");
  await app.type("id:file-newdir-name", folder);
  await app.press("id:file-newdir-create");
  await app.waitFor(`id:file-entry-${folder}`);
  await app.press(`id:file-entry-${folder}`);
  await app.waitUntil(() => app.texts().some((text) => text.endsWith(`/${folder}`)), { timeout: 5000 });

  // A name with a path separator must not create anything.
  await app.press("id:file-newfile");
  await app.type("id:file-newfile-name", "../escape.txt");
  await app.press("id:file-newfile-create");
  await app.waitFor("text:名称不能包含 / 或 \\");
  expect(app.shows("id:editor-area")).toBe(false);

  await app.clear("id:file-newfile-name");
  await app.type("id:file-newfile-name", alpha);
  await app.press("id:file-newfile-create");
  await app.waitFor("id:editor-area");
  await app.press("id:editor-close");
  await app.waitFor(`id:file-entry-${alpha}`);

  await app.press("id:file-newfile");
  await app.type("id:file-newfile-name", beta);
  await app.press("id:file-newfile-create");
  await app.waitFor("id:editor-area");
  await app.press("id:editor-close");
  await app.waitFor(`id:file-entry-${beta}`);

  await app.type("id:file-search", "alpha");
  await app.waitUntil(() => app.shows(`id:file-entry-${alpha}`) && !app.shows(`id:file-entry-${beta}`), {
    timeout: 5000,
  });
  await app.type("id:file-search", "no-such-entry");
  await app.waitUntil(() => !app.shows(`id:file-entry-${alpha}`), { timeout: 5000 });
  await app.waitFor("text:没有匹配的文件");
  await app.clear("id:file-search");
  await app.waitFor(`id:file-entry-${alpha}`);
  await app.waitFor(`id:file-entry-${beta}`);

  // Renaming into a subpath is rejected too.
  await app.press(`id:file-actions-${alpha}`);
  await app.press("id:file-action-rename");
  await app.clear("id:file-rename-input");
  await app.type("id:file-rename-input", "../renamed.txt");
  await app.press("id:file-rename-confirm");
  await app.waitFor("text:名称不能包含 / 或 \\");
  await app.press("text:取消");

  for (const name of [alpha, beta]) {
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
