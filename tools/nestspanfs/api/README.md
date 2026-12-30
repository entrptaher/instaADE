# NestspanFS file API

Every paired sandbox can reach the same workspace at `http://127.0.0.1:27346`.
The peer forwards the port through Tailcat. The default server listens on loopback.
All paired machines are trusted owners. Keep the port private.

## History, events and local copies

Paths are relative to the root of the shared mount. Use a new filename for this example.

```sh
printf 'first draft\n' | nestspanfs put notes.txt
printf 'second draft\n' | nestspanfs put notes.txt
nestspanfs history notes.txt
```

Use the earlier file record's numeric ID in place of VERSION.

```sh
nestspanfs get notes.txt --version VERSION
nestspanfs restore notes.txt VERSION
nestspanfs get notes.txt
nestspanfs ls
nestspanfs events --after 0 --once
nestspanfs audit
nestspanfs usage
```

Restore creates a new revision. Deleting a file leaves its previous versions in history.
Recreate missing parents before restoring. A rename records deletion of the old path
and a revision at the destination. Use the old path to inspect its earlier history.

- `nestspanfs events` subscribes to new changes throughout the tree. Save the last
  received ID and pass `--after ID` to resume. The CLI reconnects from its in-memory
  cursor after transient disconnects.
- `nestspanfs watch ~/shared/subdir` filters the push stream to direct children of
  that directory. Use `--once` for one change or `--poll` for the old fallback.
- `nestspanfs mirror NEW_DIRECTORY --once` materializes a one-way copy of current
  files. Omit `--once` to keep following changes, including deletes. Pick an empty
  directory outside the mount, dedicated to this command. Local changes can be lost.
  No mirror runs automatically. A mirror consumes additional disk space and does
  not preserve link identity, modes or ownership.

## What is recorded

The API serializes updates on the host. Each successful API save makes a revision,
including repeated identical writes. Blobs are deduplicated by SHA-256 in the
host's private SQLite database under the service's state folder. This uses
additional persistent space. Regular files in the mount are also indexed at
startup. Both Linux clients relay local close-write, rename and delete notifications
to the host, which reads the current contents. New directory events refresh
the recursive watch set. On watcher restart, a scan reconciles current state.

Native capture is best effort. Rapid intermediate saves, edits during outages,
and changes through hard-link aliases can be missed. Repeated equal contents
coalesce. Use the API when every revision matters. API PUT and restore replace
a path atomically with a new private file. Other hard links retain the old inode.
The local mount and the SQLite journal cannot commit in one atomic transaction.
A crash between operations can require reconciliation.

The API accepts regular files up to 16 MiB and keeps at most 256 MiB of unique
file payloads per workspace. SQLite indexes, audit, staging and WAL space are
additional. Native edits outside these limits remain usable on the mount but
can be absent or stale in the API and mirrors. Symlinks, special files, and
reserved JuiceFS names are excluded. API writes over quota return 507.
`nestspanfs prune --keep N` permanently removes older revisions, keeping N
records **per path**, including tombstones. A prune can invalidate old cursors.
Rebuild mirrors after pruning. Audit retains up to 5,000 entries. A checkpoint
covers JuiceFS metadata only. Back up the host's history database separately.

## REST and synchronization

Send `Authorization: Bearer <token>` over the private connection or HTTPS.
The CLI reads its owner token from the local state folder. Keep it out of
arguments, logs and source control. For scripts, prefer an approved device session.
URL-encode the relative path as `?path=...`. Responses are JSON except file bytes
and streams. Unknown or missing authorization returns 401.

| Method and path | Behavior |
|---|---|
| GET /list | Direct children, with optional path |
| GET /meta, GET /file | Current metadata or bytes. Add `&version=ID` for a retained revision |
| PUT /file | Send raw bytes. Optional `If-Match: "ID"` rejects stale updates with 412 |
| DELETE /file | Delete a regular file or empty directory |
| POST /mkdir | Create one directory |
| POST /rename | Move a regular file, with JSON `{"to":"other.txt"}` |
| GET /versions | Newest first for the supplied path |
| POST /restore | Supply path and version in the query |
| GET /sync/pull?after=ID | Up to 100 changes after the cursor, oldest first |
| GET /sync/stream?after=ID | Server-sent events. Last-Event-ID overrides the query |
| GET /sync/ws?after=ID | WebSocket upgrade, one JSON event per message |
| GET /usage | Cursor, unique payload bytes, quota and maximum file size |
| GET /audit | Latest 100 audit records, owner only |
| POST /retention | Owner only. JSON `{"keep":10}` applies an immediate prune |

For resumable writes, POST `/upload/init` with JSON `{"path":"file","size":123}`.
Use the returned ID and part size for PUT `/upload/part?id=ID&index=0` with
binary bytes. Indexes start at zero. A retry replaces that part. POST
`/upload/commit?id=ID` checks completeness before applying one file update.
DELETE `/upload?id=ID` aborts. Uploads belong to the session, expire after
15 minutes and share a 32 MiB staging budget. The file size limit still applies.

## Optional Cloudflare workspace

The same HTTP API can run independently on a Worker with one SQLite Durable
Object. It starts empty and stays accessible when the sandboxes sleep. It does
**not** replicate the local mount automatically, mount cloud data via FUSE,
or take over the live JuiceFS metadata service. Use `put`, `get`, or a one-way
mirror for transfers. No deployment occurs during local setup or tests.

With Wrangler 4.177.0 on PATH and your own Cloudflare account, review the
Worker name in `wrangler.jsonc`. Choose a new private key path outside Git.
The script creates a new key if absent. Keep the same file for future deployments.
The second command publishes a network service and may incur cloud usage.

```sh
./deploy-worker.sh --dry-run "$HOME/.nestspan-cloud-owner"
./deploy-worker.sh "$HOME/.nestspan-cloud-owner"
export NESTSPAN_URL=https://YOUR-WORKER
export NESTSPAN_TOKEN_FILE="$HOME/.nestspan-cloud-owner"
python3 client.py usage
```

On a separate device set only NESTSPAN_URL, then run `python3 client.py login`.
Verify the displayed code privately and approve it with
`python3 client.py approve CODE` from the owner shell. Credentials are stored
locally per origin. Use `python3 client.py logout` on that device or
`python3 client.py revoke ID` from the owner shell. The installed CLI accepts
the same commands. A configured token file takes precedence for file operations.

The device flow uses POST `/auth/device/start` with `{}`, owner approval at
`/auth/device/approve` with `code`, then `/auth/device/poll` with `secret`.
The request expires in five minutes. POST `/auth/refresh` with `refresh` rotates
both credentials. Access lasts 15 minutes and refresh lasts 30 days. POST
`/auth/logout` ends the current session. POST `/auth/revoke` takes an ID.
Approved devices can modify every shared file, including deleting or replacing
data. Owner-only operations include approval, auditing and history pruning.
In-memory request limits reset each minute or on process restart. One workspace
supports 600 requests per device, 6,000 owner requests and 120 public auth
requests per minute. Use external rate controls for public deployments.

## Disposable tests

Run `npm ci --ignore-scripts`, then `node --test test.mjs` for the local server
and `./worker-test.sh` for the local Worker emulator. The latter needs Wrangler
on PATH or an absolute executable path in WRANGLER. It creates a temporary
credential and a local store. The tests include destructive retention checks.
Never point them at a real workspace.
