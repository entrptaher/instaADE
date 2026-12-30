# NestspanFS

A shared Linux directory for two trusted InstaBox sandboxes. Save a file in
`~/shared` on either machine and read it under the same name on the other.
The operator laptop can disconnect after setup. This is a standalone CLI
experiment. It does not modify the InstaADE desktop app or any agent's home.

[Watch the two-box demo](evidence/demo-narrated.mp4) · [Watch a benchmark](evidence/bench-narrated.mp4) · [Measurements](evidence/README.md)

The recordings use the original working name, MeshFS. Use `nestspanfs` for
the commands shown there. [meshfs/meshfs](https://github.com/meshfs/meshfs)
is a separate project.

## Try it

With both machines online, run on the peer

```sh
nestspanfs status
nestspanfs watch ~/shared
```

On the host, write a file

```sh
printf 'hello from the other machine\n' > ~/shared/message.txt
```

On the peer, open a second terminal and run `cat ~/shared/message.txt`.
You can also edit files from the peer. NestspanFS now pushes changes from
both machines through an authenticated event stream. Ordinary Linux inotify
watchers still see only local events. Use `nestspanfs watch --poll` for the
original polling fallback.

## History and recovery

```sh
nestspanfs history message.txt
nestspanfs events --once
nestspanfs usage
```

Use `nestspanfs restore message.txt VERSION` with a numeric ID from history.
The host stores deduplicated content in a separate history database. Versioning
applies to regular files up to 16 MiB, with a 256 MiB workspace payload quota.
Every API save creates a version. Direct edits are captured on a best-effort basis.
Use [the API guide](api/README.md) for the REST endpoints, one-way mirrors,
device login, push subscriptions, quota management and optional Cloudflare deployment.

For an already paired NestspanFS installation, copy this directory to each
machine and run `bash update-api.sh` on the host and then each peer. It
briefly reconnects the private tunnel on first activation, installs the local
API dependency and enables the new services. It leaves the mount in place.
The API starts indexing existing files in the shared directory.

## Install on fresh machines

Use two SSH aliases for **your own** Debian 13 amd64 boxes in the same trusted
workspace. Choose the more available machine as host. Both need Python 3,
Node 22.13+ with built-in SQLite, npm, curl, a running systemd user manager with lingering, FUSE support and a writable
`/insta_volume`. The installer uses Debian's package indexes. It installs fuse3
with passwordless sudo if missing and extracts other tools under the user's
home. Reserve loopback ports 27341–27346. Start with no `~/shared` directory.

From this folder on an operator machine with Bash, SSH and tar, run

```sh
./deploy.sh box-a box-b
```

It installs checksum-pinned JuiceFS and Tailcat releases and Debian's rclone and
Valkey. It initializes a dedicated block directory and pipes the private invite
directly to the peer over SSH. Do not log or publish the invite. The client is
installed as `~/.local/bin/nestspanfs`. The script is for first installation only.
The recorded deployment ran the constituent steps individually. For another
peer, install the files with `bash install.sh` on the new machine and use
the pairing pipeline in [deploy.sh](deploy.sh). Inviting a new peer restarts
the tunnel and can briefly interrupt existing clients.

## Upgrade the original prototype

For the two machines already paired by this project, copy this folder to
each machine and run `bash upgrade.sh` there. Do not initialize a second
volume. This updates the user command and systemd launcher in place.
It leaves the live mount, block directory, database, keys and checkpoints
where they are. The original `meshfs@*` user units and private state path
remain on these machines. For their logs use `journalctl --user -u meshfs@mount`.
New deployments use the NestspanFS namespace throughout.

After upgrading both clients, run `bash update-api.sh` as described above.
The upgrade backs up the old command outside PATH and only replaces a
recognized prototype. It does not import data from the unrelated MeshFS project.

## Storage and failure behavior

- The host runs Valkey for metadata with an append-only log and
  `appendfsync always`. Each box runs JuiceFS with a 48 MiB block cache and
  attribute, file entry and directory entry caches disabled.
- Files become blocks in a dedicated directory on the existing volume.
  Both clients normally use the host's authenticated loopback WebDAV service.
  Tailcat carries the peer's traffic, with a client key allowlist. The
  encrypted tunnel can use a relay. SSH is for setup and test control.
- On a new connection the peer probes the primary gateway. If unavailable,
  it routes to a local standby gateway backed by the same volume. New
  connections can use the primary again after recovery. Existing connections
  may fail or stay on the standby. The router never replays writes. Pending
  blocks may be temporarily invisible on the other gateway.
- **The host is still required for live metadata.** A peer cannot take over
  the database. If the host sleeps, live operations may block or fail.
  The read-only recovery command below can work without the host.
- **Keep independent backups.** Visibility does not prove remote durability.
  A host loss before upload completes can lose data. Checkpoints contain
  metadata only. They do not pin blocks against trash collection. Deleting
  the host without preserving the database can orphan the stored blocks.
- Only pair mutually trusted machines. Each peer has full filesystem access
  and credentials for the dedicated database. The volume is workspace-wide.
  Keep keys, login databases and sensitive files outside this experiment.
  A fork may inherit credentials. The client checks the machine ID and
  hostname as a precaution, which cannot guarantee clone detection.

## Operations

`nestspanfs status` lists local systemd units, mount status and the last peer route.
`nestspanfs stop` unmounts and disables the user services without removing files.
Close working directories and stop peers before the host. Use `nestspanfs start`
on the host first, then the peers. Services restart automatically after setup.
Check `journalctl --user -u nestspanfs@mount` locally if startup stalls. Keep logs
private. While unmounted, avoid writing into the mountpoint. A nonempty
directory blocks the next mount.

### Recovery drill

1. Stop writers, wait for outstanding volume changes to drain on both boxes
   and run `nestspanfs checkpoint` on a live mount. Save the printed name and
   digest in a trusted location. The command records the receipt locally.
2. On a paired peer with access to the underlying volume, run
   `nestspanfs recover CHECKPOINT_NAME DIGEST`. On the machine that made or
   successfully opened it, `nestspanfs recover` reuses the last local receipt.
   Check the files under `~/shared-recovery` against known good values.
3. Leave the recovery directory and run `nestspanfs close-recovery`.

This loads a local SQLite copy with a read-only JuiceFS mount over the stored
blocks. It never restores over the live database. Checkpoints are manual.
Discard obsolete dumps judiciously. An old receipt is useless without its blocks.

The linked timing videos and observations predate the history service. They
do not measure the cost of capturing versions.

## Tests and repeatable timing

```sh
python3 -B -m unittest -v
(cd api && npm ci --ignore-scripts && node --test test.mjs)
python3 results.py
./compare.sh box-a box-b new-run
```

The comparison creates unique synthetic files in both paths. Two remote
processes use a separate Valkey database for messages and time each save on
the writing machine. The operator collects logs after the measurements.
Success removes the synthetic trial directories. Measurement JSONL files
remain private on each machine and in the requested local directory.
