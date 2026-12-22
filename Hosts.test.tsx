// Host grouping, tags, favorites and recent filtering.
import { expect, open, test } from "nsh/test";
import { Ferry } from "ferry-native";

test("groups, tags, favorites and recent hosts", async () => {
  const name = "Grouped Box";
  const app = await open("./App.tsx", { width: 1280, height: 800, platform: "macos" });
  await app.waitFor("id:new-host-top");
  await app.press("id:new-host-top");
  await app.type("id:host-name", name);
  await app.type("id:host-address", "127.0.0.1");
  await app.type("id:host-username", "tester");
  await app.type("id:host-password", "secret");
  await app.type("id:host-group", "Prod");
  await app.type("id:host-tags", "web, db");
  await app.press("id:host-favorite");
  await app.press("id:host-save");
  await app.waitFor(`id:connect-host-${name}`);
  expect(app.texts().join("\n")).toContain("#Prod");
  expect(app.texts().join("\n")).toContain("#web");

  await app.press("id:filter-favorite");
  await app.waitFor(`id:connect-host-${name}`);
  await app.press("id:filter-all");
  await app.press("id:group-filter-Prod");
  await app.waitFor(`id:connect-host-${name}`);
  await app.press("id:group-filter-Prod");
  await app.press("id:tag-filter-web");
  await app.waitFor(`id:connect-host-${name}`);
  await app.press("id:tag-filter-web");

  await app.press(`id:favorite-host-${name}`);
  await app.waitFor(`id:connect-host-${name}`);
  await app.press("id:filter-favorite");
  await app.waitUntil(() => !app.shows(`id:connect-host-${name}`), { timeout: 5000 });

  await app.press("id:filter-all");
  const list = JSON.parse(await Ferry.listHosts()) as { id: string; name: string }[];
  const id = list.find((h) => h.name === name)?.id;
  if (!id) throw new Error("host not found");
  await Ferry.touchHost(id);
  await app.press(`id:favorite-host-${name}`);
  await app.press("id:filter-recent");
  await app.waitFor(`id:connect-host-${name}`);

  await app.press("id:filter-all");
  await app.press(`id:edit-host-${name}`);
  await app.press("id:host-delete");
  await app.press("id:host-delete");
  await app.waitUntil(() => !app.texts().includes(name), { timeout: 5000 });
});
