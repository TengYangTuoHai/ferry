// Encrypted .ferryvault export and import, with passphrase and recovery key.
import { expect, open, test } from "nsh/test";
import { Ferry } from "ferry-native";

test("exports and imports an encrypted vault", async () => {
  const name = "Vault Box";
  const stamp = `${Date.now()}-${Math.floor(Math.random() * 1000)}`;
  const uiPath = `/tmp/ferry-vault-test-${stamp}.ferryvault`;
  const isoPath = `/tmp/ferry-vault-iso-${stamp}.ferryvault`;
  const passphrase = "ferry-vault-pass";
  const app = await open("./App.tsx", {
    width: 1280,
    height: 800,
    platform: "macos",
    modules: { "nsh/desktop": { pickSavePath: () => uiPath } },
  });

  await app.waitFor("id:new-host-top");
  await app.press("id:new-host-top");
  await app.type("id:host-name", name);
  await app.type("id:host-address", "127.0.0.1");
  await app.type("id:host-username", "tester");
  await app.type("id:host-password", "secret");
  await app.type("id:host-group", "Backup");
  await app.type("id:host-tags", "gold, ssh");
  await app.press("id:host-favorite");
  await app.press("id:host-save");
  await app.waitFor(`id:edit-host-${name}`);

  // The UI export shows the path, statistics and a recovery key.
  await app.press("id:open-vault");
  await app.type("id:vault-passphrase", passphrase);
  await app.type("id:vault-passphrase-confirm", passphrase);
  await app.press("id:vault-export");
  await app.waitFor("id:vault-export-result", { timeout: 10000 });
  expect(app.texts().join("\n")).toContain("已导出");
  const shownRecovery = app.texts().find((t) =>
    /^[A-Za-z0-9_-]{4}(-[A-Za-z0-9_-]{4}){7}$/.test(t),
  );
  expect(shownRecovery).toBeTruthy();
  await app.press("text:关闭");

  // Build an isolated vault containing only this host, so the import test
  // cannot touch hosts other tests created concurrently.
  const hosts = JSON.parse(await Ferry.listHosts()) as { id: string; name: string }[];
  const id = hosts.find((h) => h.name === name)?.id;
  if (!id) throw new Error("host not found");
  const iso = JSON.parse(
    await Ferry.vaultExport(
      JSON.stringify({ path: isoPath, passphrase, hostIds: [id] }),
    ),
  ) as { recoveryKey: string; hosts: number };
  expect(iso.hosts).toBe(1);

  const deleteHost = async () => {
    await app.press("id:filter-all");
    await app.press(`id:edit-host-${name}`);
    await app.press("id:host-delete");
    await app.press("id:host-delete");
    await app.waitUntil(() => !app.texts().includes(name), { timeout: 5000 });
  };
  const importWith = async (secret: string) => {
    await app.press("id:open-vault");
    await app.press("id:vault-tab-import");
    await app.clear("id:vault-import-path");
    await app.type("id:vault-import-path", isoPath);
    await app.type("id:vault-import-secret", secret);
    await app.press("id:vault-overwrite");
    await app.press("id:vault-import");
    await app.waitFor("id:vault-import-result", { timeout: 10000 });
    expect(app.texts().join("\n")).toContain("已导入 1 台主机");
    await app.press("text:关闭");
    await app.waitFor(`id:edit-host-${name}`);
    expect(app.texts().join("\n")).toContain("#Backup");
  };

  await deleteHost();
  await importWith(passphrase);
  await deleteHost();
  await importWith(iso.recoveryKey);
  await deleteHost();

  for (const path of [uiPath, isoPath]) {
    try {
      await Ferry.localDelete(path);
    } catch {
      // The temporary vault may already be gone.
    }
  }
});
