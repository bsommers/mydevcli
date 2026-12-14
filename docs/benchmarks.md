# Benchmarks

## Hook latency at the daemon (plan 05, 2026-12-13)

Machine: AMD Ryzen 9 7950X (32 threads), 183 GiB, Linux 7.0.0-44, rustc 1.100.1.

Method: `cargo test --release -p mcli-agent --test telemetry_latency -- --nocapture`. One
client sends `file_write` hook requests in sequence over the Unix socket to an in-process
server with no rules, a new connection each time; 1000 requests with telemetry and 1000
without, alternated. Times are client side. Ranges are over three runs.

| File size | Telemetry | p50 | p95 | p99 |
|---|---|---|---|---|
| 1 KiB | off | 51-55 us | 66-85 us | 90-117 us |
| 1 KiB | on | 52-55 us | 67-86 us | 90-123 us |
| 200 KiB | off | 471-490 us | 625-657 us | 727-865 us |
| 200 KiB | on | 558-585 us | 714-788 us | 888-902 us |

Telemetry adds about 0.1 ms at p95 for a 200 KiB file, mostly the SHA-256 of the content.

**Not measured:** shim process start, rules (there are none yet), concurrent load, macOS. G2
covers shim start to exit; plan 04 measured that separately (p95 2.6 ms git, 3.6 ms assistant
with 200 KiB, [as built](../plans/04-shims-bootstrap.md#as-built-2026-12-13)). The targets are
unchanged.
