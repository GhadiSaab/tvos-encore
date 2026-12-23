// Tests the relay as the phone and the TV use it, through docs/relay.js:
//
//   npx wrangler dev -c relay/wrangler.toml --port 8787
//   node --test relay/test.mjs                    (or RELAY=https://… for another)

import assert from "node:assert/strict";
import { randomBytes, webcrypto } from "node:crypto";
import { readFile } from "node:fs/promises";
import { test } from "node:test";
import vm from "node:vm";

const RELAY = process.env.RELAY || "http://127.0.0.1:8787";
const topic = () => `encore-${randomBytes(16).toString("hex")}`;
const call = (method, path, body) => fetch(`${RELAY}/${path}`, { method, body });
const waiting = async t => (await (await call("GET", t)).json()).messages;

test("a message waits until the TV takes it", async () => {
  const t = topic();
  assert.deepEqual(await waiting(t), []);
  const sent = await call("POST", t, "c2VhbGVk");
  assert.equal(sent.status, 201);
  assert.equal(sent.headers.get("access-control-allow-origin"), "https://ghadisaab.github.io");
  const { id } = await sent.json();
  assert.deepEqual(await waiting(t), [{ id, message: "c2VhbGVk" }]);
  assert.deepEqual(await waiting(topic()), [], "another TV sees nothing");
  assert.deepEqual(await (await call("GET", `${t}/${id}`)).json(), { waiting: true });
  assert.equal((await call("DELETE", `${t}/${id}`)).status, 204);
  assert.deepEqual(await (await call("GET", `${t}/${id}`)).json(), { waiting: false });
  assert.deepEqual(await waiting(t), []);
});

test("only sealed messages of a pairing's size, on a pairing's topic", async () => {
  assert.equal((await call("POST", "something-else", "AAAA")).status, 404);
  assert.equal((await call("POST", topic(), "not sealed!")).status, 400);
  assert.equal((await call("POST", topic(), "")).status, 400);
  assert.equal((await call("POST", topic(), "A".repeat(4097))).status, 413);
  assert.equal((await call("PUT", topic(), "AAAA")).status, 405);
});

test("a topic holds eight messages, in order", async () => {
  const t = topic();
  for (let i = 0; i < 8; i++) assert.equal((await call("POST", t, `m${i}`)).status, 201);
  assert.equal((await call("POST", t, "m8")).status, 429);
  assert.deepEqual((await waiting(t)).map(m => m.message), [0, 1, 2, 3, 4, 5, 6, 7].map(i => `m${i}`));
});

test("the phone's page seals, sends, and waits for the TV", async () => {
  const source = (await readFile(new URL("../docs/relay.js", import.meta.url), "utf8")).replace("https://encore-relay.gsaab.dev", RELAY);
  const page = vm.createContext({ fetch, crypto: webcrypto, atob, btoa, TextEncoder, setTimeout, localStorage: { setItem() { throw new Error("blocked"); } } });
  vm.runInContext(source, page);
  assert.equal(page.savePairing({}), false, "blocked site data is said, not thrown");

  const k = randomBytes(32);
  const t = topic();
  let done = false;
  const sending = page.sendToTv({ t, k: k.toString("base64url") }, { key: "spak_abc123" }).then(() => { done = true; });
  let messages = [];
  while (!messages.length) messages = await waiting(t);
  await new Promise(r => setTimeout(r, 1500));
  assert.equal(done, false, "the relay having it isn't the TV having it");
  const b = Buffer.from(messages[0].message, "base64url");
  const key = await webcrypto.subtle.importKey("raw", k, "AES-GCM", false, ["decrypt"]);
  const plain = await webcrypto.subtle.decrypt({ name: "AES-GCM", iv: b.subarray(0, 12) }, key, b.subarray(12));
  assert.deepEqual(JSON.parse(Buffer.from(plain)), { key: "spak_abc123" });
  await call("DELETE", `${t}/${messages[0].id}`);
  await sending;
});
