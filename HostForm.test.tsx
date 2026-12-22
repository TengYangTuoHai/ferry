// Host form validation: password required without a stored secret, strict
// port numbers, only SSH hosts can be jumps, and jump chains cannot cycle.
import { expect, open, test } from "nsh/test";
import { Ferry } from "ferry-native";

interface SavedHost {
  id: string;
  name: string;
  jumpIds: string[];
  hasPassword: boolean;
}

test("validates password, port and jump hosts", async () => {
  const host = async (payload: Record<string, unknown>): Promise<SavedHost> =>
    JSON.parse(await Ferry.saveHost(JSON.stringify(payload))) as SavedHost;
  const base = { host: "127.0.0.1", port: 22, username: "u", protocol: "ssh" };
  const noPass = await host({ ...base, name: "No Pass", authMethod: "password" });
  const jumpA = await host({ ...base, name: "Jump A", authMethod: "password", password: "x" });
  const jumpB = await host({ ...base, name: "Jump B", authMethod: "password", password: "x" });
  const ftp = await host({
    name: "FTP Jump",
    host: "127.0.0.1",
    port: 21,
    username: "u",
    protocol: "ftp",
    authMethod: "password",
    password: "x",
  });

  const app = await open("./App.tsx", { width: 1280, height: 800, platform: "macos" });
  await app.waitFor("id:edit-host-No Pass");

  // A host with password auth but no stored password cannot be saved blank.
  await app.press("id:edit-host-No Pass");
  await app.press("id:host-save");
  await app.waitFor("text:请填写密码（该主机尚未保存密码）");
  await app.type("id:host-password", "secret");
  await app.press("id:host-save");
  await app.waitUntil(() => !app.shows("id:host-save"), { timeout: 5000 });
  const updated = (JSON.parse(await Ferry.listHosts()) as SavedHost[]).find((h) => h.id === noPass.id);
  expect(updated?.hasPassword).toBe(true);

  // Non-SSH hosts are offered as jumps but ignored; an SSH jump is saved.
  await app.press("id:edit-host-Jump A");
  await app.press(`id:jump-${ftp.id}`);
  await app.press(`id:jump-${jumpB.id}`);
  await app.press("id:host-save");
  await app.waitUntil(() => !app.shows("id:host-save"), { timeout: 5000 });
  let list = JSON.parse(await Ferry.listHosts()) as SavedHost[];
  expect(list.find((h) => h.id === jumpA.id)?.jumpIds).toEqual([jumpB.id]);

  // B -> A would close the loop A -> B -> A.
  await app.press("id:edit-host-Jump B");
  await app.press(`id:jump-${jumpA.id}`);
  await app.press("id:host-save");
  await app.waitFor("text:跳板机链不能形成循环");
  await app.press("id:host-cancel");

  // Port must be digits only.
  await app.press("id:new-host-top");
  await app.type("id:host-name", "Port Test");
  await app.type("id:host-address", "127.0.0.1");
  await app.type("id:host-username", "u");
  await app.type("id:host-password", "x");
  await app.clear("id:host-port");
  await app.type("id:host-port", "22abc");
  await app.press("id:host-save");
  await app.waitFor("text:端口必须是 1–65535 之间的整数");
  await app.press("id:host-cancel");

  list = JSON.parse(await Ferry.listHosts()) as SavedHost[];
  expect(list.some((h) => h.name === "Port Test")).toBe(false);
  expect(list.find((h) => h.id === jumpB.id)?.jumpIds).toEqual([]);

  for (const id of [noPass.id, jumpA.id, jumpB.id, ftp.id]) {
    await Ferry.deleteHost(id);
  }
});
