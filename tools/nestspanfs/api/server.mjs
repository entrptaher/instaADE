import fs from "node:fs";
import { fileURLToPath } from "node:url";
import http from "node:http";
import { once } from "node:events";
import { DatabaseSync } from "node:sqlite";
import { WebSocketServer } from "ws";
import { Store, MAX } from "./store.mjs";
import { Disk } from "./disk.mjs";
import { authorize, cursor, handle } from "./routes.mjs";

export function create(root, file, token, port) {
  const db = new DatabaseSync(file);
  db.exec(
    "PRAGMA foreign_keys=ON; PRAGMA journal_mode=WAL; PRAGMA synchronous=FULL; PRAGMA busy_timeout=3000",
  );
  const storage = {
    sql: (q, ...params) => db.prepare(q).all(...params),
    tx(fn) {
      db.exec("BEGIN IMMEDIATE");
      try {
        const r = fn();
        db.exec("COMMIT");
        return r;
      } catch (e) {
        db.exec("ROLLBACK");
        throw e;
      }
    },
  };
  const disk = new Disk(root),
    store = new Store(storage, token, disk);
  const server = http.createServer(async (req, res) => {
    try {
      let size = 0;
      const parts = [];
      for await (const chunk of req) {
        size += chunk.length;
        if (size > MAX) {
          res.writeHead(413);
          res.end();
          return;
        }
        parts.push(chunk);
      }
      const request = new Request("http://localhost" + req.url, {
        method: req.method,
        headers: req.headers,
        body: size ? Buffer.concat(parts) : undefined,
      });
      const response = await handle(store, request);
      res.writeHead(response.status, Object.fromEntries(response.headers));
      if (response.body) {
        const reader = response.body.getReader();
        res.on("close", () => reader.cancel().catch(() => {}));
        while (!res.destroyed) {
          const { done, value } = await reader.read();
          if (done) break;
          if (!res.write(value)) await once(res, "drain");
        }
      }
      res.end();
    } catch {
      if (!res.headersSent) res.writeHead(400);
      res.end();
    }
  });
  const ws = new WebSocketServer({ noServer: true, maxPayload: 1024 });
  server.on("upgrade", (req, socket, head) => {
    try {
      const request = new Request("http://localhost" + req.url, {
        headers: req.headers,
      });
      if (new URL(request.url).pathname !== "/sync/ws") return socket.destroy();
      const { auth } = authorize(store, request);
      const after = cursor(request);
      ws.handleUpgrade(req, socket, head, (client) => {
        const stop = store.subscribe(
          auth,
          after,
          (event) => {
            if (client.bufferedAmount > 1024 * 1024)
              throw new Error("slow client");
            if (event) client.send(JSON.stringify(event));
            else client.ping();
          },
          () => client.close(),
        );
        client.on("close", stop);
        client.on("error", stop);
      });
    } catch {
      socket.destroy();
    }
  });
  server.on("close", () => {
    db.close();
    fs.closeSync(disk.fd);
  });
  server.listen(port, "127.0.0.1");
  return { store, server };
}

if (process.argv[1] === fileURLToPath(import.meta.url)) {
  const [root, base] = process.argv.slice(2);
  const { store } = create(
    root,
    base + "/history.sqlite",
    fs.readFileSync(base + "/api-token", "utf8").trim(),
    27346,
  );
  store.disk.scan(store, "", true);
}
