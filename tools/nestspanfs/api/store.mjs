// Shared by Node's SQLite adapter and the Cloudflare Durable Object.
import { createHash, randomBytes, timingSafeEqual } from "node:crypto";
import { Buffer } from "node:buffer";

export const MAX = 16 * 1024 * 1024;
const part = 512 * 1024;
const token = () => randomBytes(32).toString("hex");
const hash = (b) => createHash("sha256").update(b).digest("hex");
export class Failure extends Error {
  constructor(status, message) {
    super(message);
    this.status = status;
  }
}
export function check(ok, message = "bad request", status = 400) {
  if (!ok) throw new Failure(status, message);
}
export function validPath(p, allowRoot = false) {
  if (allowRoot && p === "") return p;
  check(
    typeof p === "string" &&
      Buffer.byteLength(p) <= 2048 &&
      !/[\\\x00-\x1f\x7f]/.test(p) &&
      p
        .split("/")
        .every(
          (c) =>
            c &&
            c !== "." &&
            c !== ".." &&
            Buffer.byteLength(c) <= 255 &&
            ![
              ".config",
              ".control",
              ".accesslog",
              ".stats",
              ".trash",
              ".jfs",
              "._jfs",
            ].includes(c) &&
            !c.startsWith(".nestspan-tmp-"),
        ),
    "unsafe or reserved path",
  );
  return p;
}
const schema = [
  "CREATE TABLE IF NOT EXISTS upload(id TEXT PRIMARY KEY,actor TEXT,path TEXT,size INTEGER,expires INTEGER)",
  "CREATE TABLE IF NOT EXISTS piece(upload TEXT,idx INTEGER,data BLOB,PRIMARY KEY(upload,idx),FOREIGN KEY(upload) REFERENCES upload(id) ON DELETE CASCADE)",
  "CREATE TABLE IF NOT EXISTS event(id INTEGER PRIMARY KEY AUTOINCREMENT,path TEXT,kind TEXT,digest TEXT,size INTEGER,at INTEGER,actor TEXT)",
  "CREATE INDEX IF NOT EXISTS bypath ON event(path,id)",
  "CREATE TABLE IF NOT EXISTS head(path TEXT PRIMARY KEY,id INTEGER REFERENCES event(id))",
  "CREATE TABLE IF NOT EXISTS chunk(digest TEXT,idx INTEGER,data BLOB,PRIMARY KEY(digest,idx))",
  "CREATE TABLE IF NOT EXISTS device(code TEXT PRIMARY KEY,poll TEXT UNIQUE,until INTEGER,approved INTEGER)",
  "CREATE TABLE IF NOT EXISTS session(id TEXT PRIMARY KEY,access TEXT UNIQUE,refresh TEXT UNIQUE,until INTEGER,expires INTEGER)",
  "CREATE TABLE IF NOT EXISTS audit(id INTEGER PRIMARY KEY,at INTEGER,actor TEXT,action TEXT,path TEXT)",
];

export class Store {
  constructor(db, key, disk = null, quota = 256 * 1024 * 1024) {
    check(key?.length >= 32, "missing API credential", 503);
    this.master = Buffer.from(hash(key));
    this.db = db;
    this.sql = db.sql;
    this.disk = disk;
    this.quota = quota;
    this.subs = new Set();
    this.limits = new Map();
    for (const statement of schema) this.sql(statement);
  }
  upload(op, actor, id, idx, body, match) {
    // Temporary reservations are separate from the retained history budget.
    const now = Date.now();
    this.sql("DELETE FROM upload WHERE expires<=?", now);
    if (op === "init") {
      const { path, size } = body;
      validPath(path);
      check(
        Number.isSafeInteger(size) && size > 0 && size <= MAX,
        "invalid upload size",
      );
      const slots = this.sql(
        "SELECT count(*) AS n,coalesce(sum(size),0) AS bytes FROM upload",
      )[0];
      check(
        slots.n < 64 && slots.bytes + size <= MAX * 2,
        "upload staging full",
        507,
      );
      const key = token();
      this.sql(
        "INSERT INTO upload VALUES(?,?,?,?,?)",
        key,
        actor,
        path,
        size,
        now + 900000,
      );
      return { id: key, partSize: part, expires_in: 900 };
    }
    const upload = this.sql(
      "SELECT * FROM upload WHERE id=? AND actor=?",
      id,
      actor,
    )[0];
    check(upload, "unknown upload", 404);
    const count = Math.ceil(upload.size / part);
    if (op === "part") {
      check(Number.isInteger(idx) && idx >= 0 && idx < count, "invalid part");
      check(
        body.length === Math.min(part, upload.size - idx * part),
        "wrong part size",
      );
      this.sql("INSERT OR REPLACE INTO piece VALUES(?,?,?)", id, idx, body);
      return { index: idx };
    }
    if (op === "abort") {
      this.sql("DELETE FROM upload WHERE id=?", id);
      return { removed: true };
    }
    const pieces = this.sql(
      "SELECT data FROM piece WHERE upload=? ORDER BY idx",
      id,
    );
    check(pieces.length === count, "missing parts", 409);
    const data = Buffer.concat(pieces.map((p) => Buffer.from(p.data)));
    const result = this.mutate(upload.path, "put", actor, { data, match });
    this.sql("DELETE FROM upload WHERE id=?", id);
    return result;
  }

  audit(actor, action, path = "") {
    this.sql(
      "INSERT INTO audit(at,actor,action,path) VALUES(?,?,?,?)",
      Date.now(),
      actor,
      action,
      path,
    );
    this.sql("DELETE FROM audit WHERE id <= (SELECT MAX(id) FROM audit)-5000");
  }
  rate(bucket, limit) {
    const minute = Math.floor(Date.now() / 60000);
    if (this.minute !== minute) {
      this.limits.clear();
      this.minute = minute;
    }
    const n = (this.limits.get(bucket) || 0) + 1;
    this.limits.set(bucket, n);
    check(n <= limit, "rate limit", 429);
  }
  identify(bearer) {
    check(/^Bearer [a-f0-9]{64}$/.test(bearer || ""), "unauthorized", 401);
    const digest = hash(bearer.slice(7));
    if (timingSafeEqual(Buffer.from(digest), this.master)) return "owner";
    const row = this.sql(
      "SELECT id FROM session WHERE access=? AND until>?",
      digest,
      Date.now(),
    )[0];
    check(row, "unauthorized", 401);
    return row.id;
  }
  auth(action, body, actor) {
    const now = Date.now();
    return this.db.tx(() => {
      this.sql("DELETE FROM device WHERE until<=?", now);
      this.sql("DELETE FROM session WHERE expires<=?", now);
      if (action === "device/start") {
        const code = randomBytes(5).toString("hex"),
          secret = token();
        this.sql(
          "INSERT INTO device VALUES(?,?,?,0)",
          code,
          hash(secret),
          now + 300000,
        );
        return { code, secret, expires_in: 300 };
      }
      if (action === "device/approve") {
        check(actor === "owner", "owner only", 403);
        const item = this.sql(
          "UPDATE device SET approved=1 WHERE code=? RETURNING code",
          String(body.code),
        )[0];
        check(item, "unknown or expired code", 404);
        this.audit(actor, "approve");
        return { approved: true };
      }
      if (action === "logout" || action === "revoke") {
        const id = action === "logout" ? actor : body.id;
        check(id && (actor === "owner" || actor === id), "forbidden", 403);
        this.sql("DELETE FROM session WHERE id=?", String(id));
        this.audit(actor, "revoke", String(id));
        return { revoked: true };
      }
      let id;
      if (action === "device/poll") {
        const secret = hash(String(body.secret));
        const pending = this.sql(
          "SELECT approved FROM device WHERE poll=?",
          secret,
        )[0];
        check(pending, "invalid device secret", 401);
        if (!pending.approved) return { pending: true };
        this.sql("DELETE FROM device WHERE poll=?", secret);
        id = randomBytes(12).toString("hex");
      } else {
        check(action === "refresh", "unknown route", 404);
        const previous = this.sql(
          "DELETE FROM session WHERE refresh=? RETURNING id",
          hash(String(body.refresh)),
        )[0];
        check(previous, "invalid refresh token", 401);
        id = previous.id;
      }
      const access = token(),
        refresh = token();
      this.sql(
        "INSERT INTO session VALUES(?,?,?,?,?)",
        id,
        hash(access),
        hash(refresh),
        now + 900000,
        now + 2592000000,
      );
      this.audit(id, action);
      return { id, access, refresh, expires_in: 900 };
    });
  }
  current(p) {
    return this.sql(
      "SELECT e.* FROM head h JOIN event e ON h.id=e.id WHERE h.path=?",
      p,
    )[0];
  }
  version(p, id) {
    const v = id
      ? this.sql("SELECT * FROM event WHERE path=? AND id=?", p, id)[0]
      : this.current(p);
    check(v && v.kind !== "delete", "missing version", 404);
    return v;
  }
  content(v) {
    check(v.kind === "file", "not a regular file", 409);
    const data = Buffer.concat(
      this.sql(
        "SELECT data FROM chunk WHERE digest=? ORDER BY idx",
        v.digest,
      ).map((c) => Buffer.from(c.data)),
    );
    check(hash(data) === v.digest, "version unavailable", 503);
    return data;
  }
  used() {
    return this.sql(
      "SELECT COALESCE(SUM(length(data)),0) AS bytes FROM chunk",
    )[0].bytes;
  }
  record(p, kind, data, actor, force = false) {
    const digest = kind === "file" ? hash(data) : null;
    const before = this.current(p);
    if (
      !force &&
      ((before?.kind === kind && before.digest === digest) ||
        (!before && kind === "delete"))
    )
      return;
    if (
      digest &&
      !this.sql("SELECT 1 FROM chunk WHERE digest=? LIMIT 1", digest).length
    ) {
      check(data.length <= MAX, "version too large", 413);
      check(
        this.used() + data.length <= this.quota,
        "version quota reached",
        507,
      );
      for (let i = 0; i < data.length; i += part)
        this.sql(
          "INSERT INTO chunk VALUES(?,?,?)",
          digest,
          i,
          data.subarray(i, i + part),
        );
    }
    const row = this.sql(
      "INSERT INTO event(path,kind,digest,size,at,actor) VALUES(?,?,?,?,?,?) RETURNING *",
      p,
      kind,
      digest,
      data?.length || 0,
      Date.now(),
      actor,
    )[0];
    this.sql("INSERT OR REPLACE INTO head VALUES(?,?)", p, row.id);
    this.audit(actor, kind, p);
    return row;
  }
  commit(fn) {
    const result = this.db.tx(fn);
    if (result) for (const notify of [...this.subs]) notify();
    return result;
  }
  observe(p) {
    validPath(p);
    if (!this.disk) return;
    const { kind, data } = this.disk.read(p);
    return this.commit(() => {
      if (kind === "delete" && this.current(p)?.kind === "dir") {
        const children = this.sql(
          "SELECT e.path FROM head h JOIN event e ON h.id=e.id WHERE instr(e.path,?)=1 AND e.kind!='delete' ORDER BY length(e.path) DESC",
          p + "/",
        );
        for (const child of children)
          this.record(child.path, "delete", null, "mount");
      }
      return this.record(p, kind, data, "mount");
    });
  }
  list(p = "") {
    validPath(p, true);
    const prefix = p ? p + "/" : "";
    return this.sql(
      `SELECT e.* FROM head h JOIN event e ON h.id=e.id WHERE e.kind!='delete'
      AND instr(e.path,?)=1 AND instr(substr(e.path,length(?)+1),'/')=0 ORDER BY e.path`,
      prefix,
      prefix,
    );
  }
  mutate(p, op, actor, { data, to, id, match } = {}) {
    validPath(p);
    if (op === "rename") {
      validPath(to);
      check(p !== to, "same path");
    }
    this.observe(p);
    if (op === "rename") this.observe(to);
    const cur = this.current(p);
    if (match !== undefined)
      check(String(cur?.id || 0) === String(match), "stale version", 412);
    const parent = (path) =>
      path.includes("/") ? path.slice(0, path.lastIndexOf("/")) : "";
    const dir = parent(op === "rename" ? to : p);
    if (dir) {
      this.observe(dir);
      check(this.current(dir)?.kind === "dir", "parent directory missing", 409);
    }
    if (op === "restore") {
      check(Number.isSafeInteger(id) && id > 0, "invalid version");
      data = this.content(this.version(p, id));
    }
    return this.commit(() => {
      let row;
      if (op === "delete") {
        this.version(p);
        if (cur.kind === "dir")
          check(!this.list(p).length, "nonempty directory", 409);
        row = this.record(p, "delete", null, actor);
      } else if (op === "mkdir") {
        check(!cur || cur.kind === "delete", "already exists", 409);
        row = this.record(p, "dir", null, actor);
      } else if (op === "rename") {
        data = this.content(this.version(p));
        check(
          this.current(to)?.kind !== "dir",
          "destination is directory",
          409,
        );
        this.record(p, "delete", null, actor);
        row = this.record(to, "file", data, actor, true);
      } else {
        check(cur?.kind !== "dir", "is directory", 409);
        row = this.record(p, "file", data, actor, true);
      }
      this.disk?.apply(p, op, data, to, cur?.kind);
      return row;
    });
  }
  pull(after) {
    check(Number.isSafeInteger(after) && after >= 0, "invalid cursor");
    return this.sql(
      "SELECT * FROM event WHERE id>? ORDER BY id LIMIT 100",
      after,
    );
  }
  subscribe(auth, after, send, close) {
    let timer;
    const stop = () => {
      clearInterval(timer);
      this.subs.delete(flush);
    };
    const flush = () => {
      try {
        this.identify(auth);
        let rows;
        do {
          rows = this.pull(after);
          for (const row of rows) {
            send(row);
            after = row.id;
          }
        } while (rows.length === 100);
      } catch {
        stop();
        close();
      }
    };
    this.subs.add(flush);
    timer = setInterval(() => {
      try {
        this.identify(auth);
        send(null);
      } catch {
        stop();
        close();
      }
    }, 15000);
    flush();
    return stop;
  }
  prune(keep) {
    check(
      Number.isInteger(keep) && keep >= 1 && keep <= 10000,
      "invalid retention",
    );
    return this.db.tx(() => {
      this.sql(
        `DELETE FROM event WHERE id IN (SELECT id FROM
       (SELECT id, row_number() OVER (PARTITION BY path ORDER BY id DESC) AS n FROM event) WHERE n>?)`,
        keep,
      );
      this.sql(
        "DELETE FROM chunk WHERE NOT EXISTS (SELECT 1 FROM event WHERE event.digest=chunk.digest)",
      );
      this.audit("owner", "prune");
      return { used: this.used() };
    });
  }
}
