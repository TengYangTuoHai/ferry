// Port forward dialog: strict port validation and two-step delete confirmation.
import { expect, open, test } from "nsh/test";
import { Ferry } from "ferry-native";

interface SavedHost {
  id: string;
}

interface SavedForward {
  id: string;
  bindPort: number;
  targetPort: number;
}

test("validates port numbers and requires two-step delete", async () => {
  const host = JSON.parse(
    await Ferry.saveHost(
      JSON.stringify({
        name: "PF Test Host",
        host: "127.0.0.1",
        port: 22,
        username: "u",
        protocol: "ssh",
        authMethod: "password",
        password: "secret",
      }),
    ),
  ) as SavedHost;

  const app = await open("./App.tsx", { width: 1280, height: 800, platform: "macos" });
  await app.waitFor("id:connect-host-PF Test Host");
  await app.press("id:connect-host-PF Test Host");
  await app.waitFor("id:open-forwards", { timeout: 8000 });
  await app.press("id:open-forwards");
  await app.waitFor("id:pf-save");

  // Strict integer check rejects trailing junk like "8080abc".
  await app.type("id:pf-bind-port", "8080abc");
  await app.type("id:pf-target-port", "80");
  await app.press("id:pf-save");
  await app.waitFor("text:监听端口必须是 1–65535 的整数");

  // Fix bind port, save valid local forward.
  await app.clear("id:pf-bind-port");
  await app.type("id:pf-bind-port", "18080");
  await app.press("id:pf-save");
  await app.waitUntil(
    () => app.texts().some((t) => t.includes("127.0.0.1:18080")),
    { timeout: 5000 },
  );

  const list = JSON.parse(await Ferry.listPortForwards(host.id)) as SavedForward[];
  expect(list.length).toBe(1);
  expect(list[0].bindPort).toBe(18080);
  const pfId = list[0].id;

  // First click arms delete without removing the row.
  await app.press(`id:pf-delete-${pfId}`);
  await app.waitFor("text:确认删除");
  expect((JSON.parse(await Ferry.listPortForwards(host.id)) as SavedForward[]).length).toBe(1);

  // Second click removes it.
  await app.press(`id:pf-delete-${pfId}`);
  await app.waitUntil(
    () => !app.shows(`id:pf-delete-${pfId}`),
    { timeout: 5000 },
  );
  expect((JSON.parse(await Ferry.listPortForwards(host.id)) as SavedForward[]).length).toBe(0);

  await app.press("id:pf-close");
  await Ferry.deleteHost(host.id);
});
