// Imports fixtures under testdata/ssh (no known_hosts, so the test leaves no
// host-key database entries) and removes the hosts it created.
import { expect, open, test } from "nsh/test";

test("imports OpenSSH config hosts and forwards", async () => {
  const app = await open("./App.tsx", { width: 1280, height: 800, platform: "macos" });
  await app.waitFor("id:open-ssh-import");
  await app.press("id:open-ssh-import");
  await app.waitFor("id:ssh-import-apply", { timeout: 10000 });
  await app.clear("id:ssh-import-config-path");
  await app.type("id:ssh-import-config-path", "testdata/ssh/config");
  await app.press("id:ssh-import-toggle-known");
  await app.press("id:ssh-import-preview");
  await app.waitUntil(() => app.texts().some((t) => t.includes("3 台主机")), { timeout: 8000 });
  expect(app.texts().join("\n")).toContain("test-import-alpha");
  expect(app.texts().join("\n")).toContain("跳板 1");
  await app.press("id:ssh-import-apply");
  await app.waitFor("id:ssh-import-result", { timeout: 10000 });
  expect(app.texts().join("\n")).toContain("已导入 3 台主机");
  expect(app.texts().join("\n")).toContain("1 个转发");
  await app.press("text:完成");
  for (const name of ["test-import-alpha", "test-import-via", "test-import-jump"]) {
    await app.waitFor(`id:edit-host-${name}`);
    await app.press(`id:edit-host-${name}`);
    await app.press("id:host-delete");
    await app.press("id:host-delete");
    await app.waitUntil(() => !app.texts().includes(name), { timeout: 5000 });
  }
});
