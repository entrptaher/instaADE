import test from "node:test";
import assert from "node:assert/strict";
import {
  mkdtempSync,
  rmSync,
  symlinkSync,
  writeFileSync,
  readFileSync,
} from "node:fs";
import { tmpdir } from "node:os";
import { join } from "node:path";
import { randomBytes } from "node:crypto";
import { once } from "node:events";
import { WebSocket } from "ws";
import { create } from "./server.mjs";

const worker = process.env.TEST_WORKER;
if (worker) assert.match(worker, /^http:\/\/127\.0\.0\.1:18437$/);
const key = worker ? process.env.OWNER_KEY : randomBytes(32).toString("hex");
const root = mkdtempSync(join(tmpdir(), "nest-test-"));
const runner = worker ? null : create(root, ":memory:", key, 0);
if (runner) await once(runner.server, "listening");
const url = worker || "http://127.0.0.1:" + runner.server.address().port;
const prefix = "sample" + randomBytes(4).toString("hex");
const authorization = "Bearer " + key;
const path = prefix + "/note";
async function call(
  route,
  method = "GET",
  body,
  code = 200,
  auth = authorization,
  extra = {},
) {
  const res = await fetch(url + route, {
    method,
    headers: { authorization: auth, ...extra },
    body:
      body === undefined
        ? undefined
        : typeof body === "string" || body instanceof Uint8Array
          ? body
          : JSON.stringify(body),
  });
  if (res.status !== code)
    assert.fail(
      route +
        " expected " +
        code +
        " received " +
        res.status +
        " " +
        (await res.text()).slice(0, 100),
    );
  return method === "GET" && route.startsWith("/file?") && code === 200
    ? res.text()
    : res.json();
}
test.after(() => {
  runner?.server.close();
  rmSync(root, { recursive: true, force: true });
});

test("owner auth, device approval, refresh rotation and revocation", async () => {
  await call("/list", "GET", undefined, 401, "invalid");
  const d = await call("/auth/device/start", "POST", {});
  assert.ok(
    (await call("/auth/device/poll", "POST", { secret: d.secret })).pending,
  );
  await call("/auth/device/approve", "POST", { code: d.code });
  const s = await call("/auth/device/poll", "POST", { secret: d.secret });
  await call("/auth/device/poll", "POST", { secret: d.secret }, 401);
  await call("/audit", "GET", undefined, 403, "Bearer " + s.access);
  const next = await call("/auth/refresh", "POST", { refresh: s.refresh });
  await call("/auth/refresh", "POST", { refresh: s.refresh }, 401);
  await call("/usage", "GET", undefined, 401, "Bearer " + s.access);
  await call("/usage", "GET", undefined, 200, "Bearer " + next.access);
  await call("/auth/revoke", "POST", { id: s.id });
  await call("/usage", "GET", undefined, 401, "Bearer " + next.access);
});
test("create, list, update, version pinning, stale writers, restore, rename and delete", async () => {
  await call("/mkdir?path=" + prefix, "POST", {});
  const a = await call("/file?path=" + path, "PUT", "first");
  const b = await call(
    "/file?path=" + path,
    "PUT",
    "second",
    200,
    authorization,
    { "If-Match": '"' + a.id + '"' },
  );
  await call("/file?path=" + path, "PUT", "stale", 412, authorization, {
    "If-Match": String(a.id),
  });
  assert.equal((await call("/list?path=" + prefix))[0].id, b.id);
  assert.equal(await call("/file?path=" + path + "&version=" + a.id), "first");
  assert.equal((await call("/versions?path=" + path)).length, 2);
  const restored = await call(
    "/restore?path=" + path + "&version=" + a.id,
    "POST",
    {},
  );
  assert.ok(restored.id > b.id);
  assert.equal(await call("/file?path=" + path), "first");
  if (!worker) assert.equal(readFileSync(join(root, path), "utf8"), "first");
  await call("/rename?path=" + path, "POST", { to: path + "2" });
  await call("/file?path=" + path, "GET", undefined, 404);
  await call("/file?path=" + path + "2", "DELETE");
  await call("/restore?path=" + path + "&version=" + b.id, "POST", {});
  assert.equal(await call("/file?path=" + path), "second");
  assert.ok((await call("/audit")).some((r) => r.path === path));
});
test(
  "stream delivery, reconnect via cursor, WebSocket push",
  { timeout: 8000 },
  async () => {
    const after = (await call("/usage")).cursor;
    const ctrl = new AbortController();
    const stream = await fetch(url + "/sync/stream?after=" + after, {
      headers: { authorization },
      signal: ctrl.signal,
    });
    const reader = stream.body.getReader();
    const ws = new WebSocket(
      url.replace("http:", "ws:") + "/sync/ws?after=" + after,
      { headers: { authorization } },
    );
    try {
      await once(ws, "open");
      const event = once(ws, "message");
      const row = await call("/file?path=" + path, "PUT", "push");
      assert.equal(JSON.parse((await event)[0]).id, row.id);
      let response = "";
      while (!response.includes("data: "))
        response += new TextDecoder().decode((await reader.read()).value);
      assert.equal(
        JSON.parse(response.split("data: ")[1].split("\n")[0]).id,
        row.id,
      );
      assert.equal((await call("/sync/pull?after=" + after))[0].id, row.id);
    } finally {
      ctrl.abort();
      ws.close();
    }
  },
);
test("limit paths, preserve history after edits and deny symlinks", async () => {
  for (const p of [
    "../bad",
    "/abs",
    ".config",
    "child/../bad",
    "x//y",
    ".trash/x",
  ])
    await call("/file?path=" + encodeURIComponent(p), "PUT", "no", 400);
  if (worker) return;
  symlinkSync(tmpdir(), join(root, "external"));
  await call("/file?path=external/unlinked", "PUT", "no", 409);
  writeFileSync(join(root, path), "native");
  await call("/internal/change?path=" + path, "POST", {});
  assert.equal(await call("/file?path=" + path), "native");
  assert.equal((await call("/versions?path=" + path))[0].actor, "mount");
});
test("multichunk, quota enforcement and pruning", async () => {
  const data = "x".repeat(700000);
  const k = path + "-large";
  await call("/file?path=" + k, "PUT", data);
  assert.equal((await call("/file?path=" + k)).length, data.length);
  if (!worker) {
    runner.store.quota = runner.store.used();
    await call("/file?path=" + k, "PUT", "excess", 507);
    assert.equal((await call("/file?path=" + k)).length, data.length);
    runner.store.quota = 2000000;
  }
  await call("/file?path=" + k, "PUT", "other");
  await call("/retention", "POST", { keep: 1 });
  assert.equal((await call("/versions?path=" + k)).length, 1);
});

test(
  "native reconciliation, native deletion and nested directory move",
  { skip: !!worker },
  async () => {
    const { mkdirSync, renameSync } = await import("node:fs");
    const d = prefix + "/native";
    mkdirSync(join(root, d));
    writeFileSync(join(root, d, "inside"), "item");
    await call("/internal/reconcile", "POST", {});
    const old = (await call("/usage")).cursor;
    renameSync(join(root, d), join(root, d + "2"));
    await call("/internal/reconcile", "POST", {});
    const delta = await call("/sync/pull?after=" + old);
    assert.ok(
      delta.some((e) => e.path === d + "/inside" && e.kind === "delete"),
    );
    assert.ok(
      delta.some((e) => e.path === d + "2/inside" && e.kind === "file"),
    );
  },
);
test(
  "persisted revision content survives restart",
  { skip: !!worker },
  async () => {
    const fresh = mkdtempSync(join(tmpdir(), "nestdb-"));
    try {
      const file = join(fresh, "history.sqlite");
      const one = create(root, file, key, 0);
      await once(one.server, "listening");
      const v = one.store.mutate("persist", "put", "owner", {
        data: Buffer.from("earlier"),
      });
      one.store.mutate("persist", "put", "owner", { data: Buffer.from("now") });
      one.server.close();
      await once(one.server, "close");
      const next = create(root, file, key, 0);
      await once(next.server, "listening");
      assert.equal(
        next.store.content(next.store.version("persist", v.id)).toString(),
        "earlier",
      );
      next.server.close();
    } finally {
      rmSync(fresh, { recursive: true, force: true });
    }
  },
);

test("resumable binary upload with gaps and replacement parts", async () => {
  const target = prefix + "/multi";
  const u = await call("/upload/init", "POST", { path: target, size: 524290 });
  const key = "?id=" + u.id;
  await call("/upload/part" + key + "&index=1", "PUT", "hi");
  await call("/upload/commit" + key, "POST", {}, 409);
  await call("/upload/part" + key + "&index=1", "PUT", "ok");
  await call("/upload/part" + key + "&index=0", "PUT", "s".repeat(u.partSize));
  await call("/upload/commit" + key, "POST", {});
  assert.equal(
    await call("/file?path=" + target),
    "s".repeat(u.partSize) + "ok",
  );
  await call("/upload/commit" + key, "POST", {}, 404);
});
