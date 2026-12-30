# Two live sandboxes · 30 December 2026

[Working demo](demo-narrated.mp4) · [Recorded benchmark](bench-narrated.mp4) · [CLI guide](../README.md)

These are the original benchmark artifacts for **NestspanFS**, recorded
under its former name MeshFS. The commands, narration and raw labels are
preserved as recorded. The `mesh` workload measures this prototype.
It does not measure [meshfs/meshfs](https://github.com/meshfs/meshfs).

The narrated videos use English voiceover generated with OpenAI Sound, timed to the on-screen highlights.
For silent playback with the same highlights, use the [guided demo](demo-guided.mp4) and [guided benchmark](bench-guided.mp4).
The original recordings are available with optional subtitle files.

- [Original demo](demo.mp4) · [Demo subtitles](demo.srt)
- [Original benchmark](bench.mp4) · [Benchmark subtitles](bench.srt)

All editions replay real SSH output at the recorded pace. The panels label the
host A and peer B. Command prompts and captions are supplied by the demo
driver. [Demo events](demo.json) and [benchmark events](bench.json) record
arrival time in seconds, panel and line. Output buffering means the two
panels can appear slightly out of order. **The benchmark measures elapsed
time on the writer**, independent of the video clock and the operator’s network.

## Results

Median time in milliseconds from starting a 4 KiB write until the other machine
confirmed an exact match. The video shows the first run. Each run includes
eight trials from each writer per path. The combined row pools all samples.

| Run | Saves per path | Raw volume | NestspanFS | Ratio of medians |
|---|---:|---:|---:|---:|
| [1 · recorded](timings.json) | 16 | 1032.28 | 62.75 | 16.45× |
| [2](repeat2.json) | 16 | 1031.87 | 83.47 | 12.36× |
| [3](repeat3.json) | 16 | 1029.97 | 81.22 | 12.68× |
| Combined | 48 | 1030.47 | 78.70 | 13.09× |

All 96 saves eventually matched. NestspanFS returned the expected contents on
the first application read 48 times. The raw mount did so zero times.
The slowest NestspanFS save took 1420.49 ms, compared with 1683.83 ms on the
raw mount. Two NestspanFS saves exceeded one second. A slow first read may
include retries inside JuiceFS.

Run `python3 results.py` from the parent directory to recompute the table.
The writer alternated between creating a file and overwriting it. The raw
path was tested first for creates, NestspanFS first for overwrites. The reader
retried 40 ms after a failed check. Each trace entry contains start and end
milliseconds since the first read attempt, then the status. The signal and
acknowledgment passed through Valkey. Its persistence cost is included in
both paths. The traces followed the acknowledgment. We did not control
cache warmth, network load, machine placement or order effects.

The numbers describe visibility of small files for this pair of machines.
They do not measure large-file throughput or prove that an upload survived a
crash. This was a fresh test of the shipped architecture, separate from the
earlier disposable benchmark. The CLI used JuiceFS Community 1.4.2, Tailcat
0.8.0, rclone 1.60.1 and Valkey 8.1.1 with append-only logging enabled.

## Operational checks

These are observations from the deployment session, separate from the timing files.

- The first watcher iteration surfaced a newly created empty file. The recorded
  demo used two matching observations before reporting changes. A read verified
  the contents, B replied and both names for a hard link had the same inode.
  A nonblocking lock attempt failed while A held the lock and a blocking
  attempt succeeded after release.
- With only the primary WebDAV service stopped, B wrote via the standby.
  After restart A read that file and B used the primary again. The metadata
  service stayed online. No request was deliberately interrupted in flight.
- The first restore lost SQLite journal state when moving only the main file.
  The fixed version moves the database directory together. With both sets of
  live services stopped, B opened a checkpoint, read four expected payloads,
  verified the link and rejected a write. Both mounts came back after restart.
  This was a graceful stop, not abrupt loss of the VM or its disk.
- Both machines subsequently created and verified a fresh checkpoint.
  No automatic metadata takeover, unconfirmed upload loss or third peer was tested.
