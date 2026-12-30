import fs from "node:fs";
import { randomUUID } from "node:crypto";
import { check, MAX, validPath } from "./store.mjs";

const { O_RDONLY, O_DIRECTORY, O_NOFOLLOW, O_NONBLOCK } = fs.constants;
const dirFlags = O_RDONLY | O_DIRECTORY | O_NOFOLLOW;

// Pin the mount. Linux /proc descriptors keep parent lookups inside the
// selected directory even when another writer swaps a symlink concurrently.
export class Disk {
  constructor(root) {
    this.root = root;
    this.scanned = new Map();
    this.fd = fs.openSync(root, dirFlags);
  }
  parent(name, fn) {
    validPath(name);
    const parts = name.split("/"),
      leaf = parts.pop();
    let base = this.root;
    const handles = [];
    const location = (fd) =>
      process.platform === "linux" ? "/proc/self/fd/" + fd : base;
    try {
      base = location(this.fd);
      for (const part of parts) {
        base += "/" + part;
        const fd = fs.openSync(base, dirFlags);
        handles.push(fd);
        base = location(fd);
      }
      return fn(base + "/" + leaf, base);
    } finally {
      for (const fd of handles.reverse()) fs.closeSync(fd);
    }
  }
  read(p) {
    try {
      return this.parent(p, (file) => {
        const stat = fs.lstatSync(file);
        if (stat.isDirectory()) return { kind: "dir" };
        check(stat.isFile(), "unsupported entry", 409);
        const fd = fs.openSync(file, O_RDONLY | O_NOFOLLOW | O_NONBLOCK);
        try {
          const before = fs.fstatSync(fd);
          check(
            before.isFile() && before.size <= MAX,
            "unsupported file or size",
            413,
          );
          const data = Buffer.alloc(before.size);
          let n = 0;
          while (n < data.length) {
            const read = fs.readSync(fd, data, n, data.length - n, null);
            check(read > 0, "concurrent edit", 409);
            n += read;
          }
          const after = fs.fstatSync(fd);
          check(
            before.mtimeMs === after.mtimeMs && before.size === after.size,
            "concurrent edit",
            409,
          );
          return { kind: "file", data };
        } finally {
          fs.closeSync(fd);
        }
      });
    } catch (e) {
      if (e.code === "ENOENT") return { kind: "delete" };
      throw e;
    }
  }
  apply(p, op, data, to, kind) {
    this.parent(p, (file, base) => {
      if (op === "delete")
        return kind === "dir" ? fs.rmdirSync(file) : fs.unlinkSync(file);
      if (op === "mkdir") return fs.mkdirSync(file, { mode: 0o700 });
      if (op === "rename")
        return this.parent(to, (dest) => fs.renameSync(file, dest));
      const temp = base + "/.nestspan-tmp-" + randomUUID();
      const fd = fs.openSync(temp, "wx", 0o600);
      try {
        try {
          fs.writeFileSync(fd, data);
          fs.fsyncSync(fd);
        } finally {
          fs.closeSync(fd);
        }
        fs.renameSync(temp, file);
      } catch (e) {
        fs.rmSync(temp, { force: true });
        throw e;
      }
    });
  }
  scan(store, p, recursive) {
    this.parent(p ? p + "/scan" : "scan", (_, base) => {
      const entries = fs.readdirSync(base, { withFileTypes: true });
      const found = new Set();
      for (const entry of entries) {
        const name = p ? p + "/" + entry.name : entry.name;
        try {
          validPath(name);
        } catch {
          continue;
        }
        if (!entry.isDirectory() && !entry.isFile()) continue;
        found.add(name);
        try {
          const st = fs.lstatSync(base + "/" + entry.name, { bigint: true });
          const signature = [st.ino, st.size, st.mtimeNs, st.ctimeNs].join(":");
          if (this.scanned.get(name) !== signature) {
            store.observe(name);
            this.scanned.set(name, signature);
          }
          if (recursive && entry.isDirectory()) this.scan(store, name, true);
        } catch (e) {
          if (![409, 413, 507].includes(e.status) && e.code !== "ENOENT")
            throw e;
        }
      }
      for (const old of store.list(p))
        if (!found.has(old.path)) {
          this.scanned.delete(old.path);
          store.observe(old.path);
        }
    });
  }
}
