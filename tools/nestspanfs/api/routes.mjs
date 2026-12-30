import { Buffer } from "node:buffer";
import { Failure, MAX, check, validPath } from "./store.mjs";

const json = (value, status = 200) =>
  Response.json(value, { status, headers: { "Cache-Control": "no-store" } });

export function authorize(store, req) {
  const auth = req.headers.get("authorization");
  const actor = store.identify(auth);
  store.rate(actor, actor === "owner" ? 6000 : 600);
  return { actor, auth };
}

export function cursor(req) {
  const n = Number(
    req.headers.get("Last-Event-ID") ??
      new URL(req.url).searchParams.get("after") ??
      0,
  );
  check(Number.isSafeInteger(n) && n >= 0, "invalid cursor");
  return n;
}

function stream(store, auth, after) {
  const enc = new TextEncoder();
  let unsubscribe;
  const source = new ReadableStream({
    start(c) {
      c.enqueue(enc.encode(": ready\n\n"));
      unsubscribe = store.subscribe(
        auth,
        after,
        (r) => {
          if (c.desiredSize < -1024) throw new Error("slow client");
          c.enqueue(
            enc.encode(
              r
                ? "id: " + r.id + "\ndata: " + JSON.stringify(r) + "\n\n"
                : ": heartbeat\n\n",
            ),
          );
        },
        () => c.close(),
      );
    },
    cancel() {
      unsubscribe?.();
    },
  });
  return new Response(source, {
    headers: {
      "Content-Type": "text/event-stream",
      "Cache-Control": "no-store",
    },
  });
}

export async function handle(store, req) {
  try {
    const u = new URL(req.url),
      route = req.method + " " + u.pathname;
    const p = u.searchParams.get("path") ?? "";
    const authAction = u.pathname.slice(6);
    const open = [
      "POST /auth/device/start",
      "POST /auth/device/poll",
      "POST /auth/refresh",
    ].includes(route);
    if (open) store.rate("pairing", 120);
    const { actor, auth } = open ? {} : authorize(store, req);
    check(
      Number(req.headers.get("content-length") || 0) <= MAX,
      "request too large",
      413,
    );
    if (route.startsWith("POST /auth/")) {
      const body = await req.json();
      check(body && typeof body === "object");
      return json(store.auth(authAction, body, actor));
    }
    const upload = {
      "POST /upload/init": "init",
      "PUT /upload/part": "part",
      "POST /upload/commit": "commit",
      "DELETE /upload": "abort",
    }[route];
    if (upload) {
      const body =
        upload === "init"
          ? await req.json()
          : upload === "part"
            ? Buffer.from(await req.arrayBuffer())
            : null;
      if (upload === "init") check(body && typeof body === "object");
      if (!open) store.identify(auth);
      const index = u.searchParams.get("index");
      return json(
        store.upload(
          upload,
          actor,
          u.searchParams.get("id"),
          index === null ? NaN : Number(index),
          body,
          req.headers.get("If-Match")?.replace(/^"|"$/g, ""),
        ),
      );
    }
    if (route === "GET /sync/pull") return json(store.pull(cursor(req)));
    if (route === "GET /sync/stream") return stream(store, auth, cursor(req));
    if (route === "POST /internal/reconcile") {
      check(actor === "owner" && store.disk, "owner only", 403);
      store.disk.scan(store, "", true);
      return json({ ok: true });
    }
    if (route === "GET /usage")
      return json({
        cursor: store.sql("SELECT COALESCE(MAX(id),0) AS id FROM event")[0].id,
        used: store.used(),
        quota: store.quota,
        maxFile: MAX,
      });
    if (route === "GET /audit") {
      check(actor === "owner", "owner only", 403);
      return json(store.sql("SELECT * FROM audit ORDER BY id DESC LIMIT 100"));
    }
    if (route === "POST /retention") {
      check(actor === "owner", "owner only", 403);
      return json(store.prune((await req.json()).keep));
    }
    if (route === "POST /internal/change") {
      check(actor === "owner" && store.disk, "owner only", 403);
      return json(store.observe(p) || {});
    }
    if (route === "GET /list") {
      validPath(p, true);
      if (store.disk) store.disk.scan(store, p, false);
      return json(store.list(p));
    }
    validPath(p);
    const id = u.searchParams.get("version");
    if (id !== null) check(/^[1-9][0-9]*$/.test(id), "bad version");
    if (route === "GET /versions") {
      store.observe(p);
      return json(
        store.sql("SELECT * FROM event WHERE path=? ORDER BY id DESC", p),
      );
    }
    if (route === "GET /file" || route === "GET /meta") {
      if (!id) store.observe(p);
      const row = store.version(p, id);
      if (route === "GET /meta") return json(row);
      const data = store.content(row);
      store.audit(actor, "download", p);
      return new Response(data, {
        headers: {
          "Content-Type": "application/octet-stream",
          ETag: '"' + row.id + '"',
          "Cache-Control": "no-store",
        },
      });
    }
    const op = {
      "PUT /file": "put",
      "DELETE /file": "delete",
      "POST /mkdir": "mkdir",
      "POST /rename": "rename",
      "POST /restore": "restore",
    }[route];
    check(op, "unknown endpoint", 404);
    const opts = { match: req.headers.get("If-Match")?.replace(/^"|"$/g, "") };
    if (op === "put") {
      opts.data = Buffer.from(await req.arrayBuffer());
      check(opts.data.length <= MAX, "request too large", 413);
    }
    if (op === "rename") opts.to = validPath((await req.json()).to);
    if (op === "restore") opts.id = Number(id);
    return json(store.mutate(p, op, actor, opts));
  } catch (e) {
    if (e instanceof Failure) return json({ error: e.message }, e.status);
    if (e instanceof SyntaxError) return json({ error: "invalid JSON" }, 400);
    if (e.code === "ENOENT") return json({ error: "missing path" }, 404);
    if (["ENOTDIR", "ELOOP", "EISDIR", "EEXIST", "ENOTEMPTY"].includes(e.code))
      return json({ error: "path conflict" }, 409);
    return json({ error: "storage error" }, 500);
  }
}
