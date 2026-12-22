// Trusted host-key manager: seeded from the known_hosts fixture, a key can be
// forgotten (the row disappears) and the next connection performs TOFU again.
import { expect, open, test } from "nsh/test";
import { Ferry } from "ferry-native";

test("lists and forgets trusted host keys", async () => {
  const result = JSON.parse(
    await Ferry.sshImportApply(
      JSON.stringify({
        configPath: "testdata/ssh/config",
        knownHostsPath: "testdata/ssh/known_hosts",
        importHosts: false,
        importKnownHosts: true,
      }),
    ),
  ) as { knownHosts: number };

  const app = await open("./App.tsx", { width: 1280, height: 800, platform: "macos" });
  await app.waitFor("id:open-known-hosts");
  await app.press("id:open-known-hosts");
  await app.waitFor("id:known-host-test-import-alpha-22", { timeout: 8000 });
  expect(app.texts().join("\n")).toContain("SHA256:");

  for (const [host, port] of [
    ["test-import-alpha", 22],
    ["test-import-jump", 2223],
  ] as const) {
    const key = `${host}-${port}`;
    await app.press(`id:known-host-delete-${key}`);
    await app.press(`id:known-host-delete-${key}`);
    await app.waitUntil(() => !app.shows(`id:known-host-${key}`), { timeout: 5000 });
  }
  expect(typeof result.knownHosts).toBe("number");
  await app.press("id:known-hosts-close");
  await app.waitFor("id:new-host-top");
});
