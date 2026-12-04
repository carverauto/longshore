# The cache's hits on a DGX Spark pair: memory and disk, plain, TLS and IPsec

Measured 2026-12-03 for task 6.2 of `add-s3-cache`, on the two DGX Sparks
(Linux 7.0.0-1019-nvidia, AArch64), over the second 200 GbE interface
(`enP2p1s0f0np0`, 10.100.33.0/24, MTU 9000): plain HTTP, TLS 1.3 served
by the cache, and plain HTTP over IPsec with packet offload on both cards.

## Set-up

- **The cache** on roberto: `longshore-cached` on `io_uring`, one shard
  (`cached.cores = 1`) pinned to a Cortex-X925 core (`cached.pin = 5`), its
  disk tier on the home NVMe (ext4, direct I/O), blocks of 64 KiB.
- **The origin** on donbot: `s3_serve`, the in-tree S3 server as a program,
  on the portable backend.
- **The load** on donbot: `http_uring get`, one `io_uring` thread pinned to
  CPU 7, 16 connections kept open, each asking for the next key as soon as
  its answer is whole, through keys `0 .. keys-1` of a set in turn. Each
  request's time, from its start to its whole answer, goes into a
  histogram (within 3%).
- Each run: the set read through the cache once to warm it, then 10 s
  measured. The cache core's busy share is from `/proc/stat` over the
  middle 6 s. Where each hit came from is the cache's own count, which it
  prints as it stops.

## Hits from memory

4,096 chunks of memory: every set (200 objects of 4 KiB, 200 of 64 KiB,
180 of 1 MiB) fits. 1,607,332 hits from memory, 0 from disk, and 580
fetches, which are the objects of the three sets read once each.

| size | hits/s | GB/s | cache core busy | core-s per GB | p50 | p90 | p99 | p99.9 |
|---|---|---|---|---|---|---|---|---|
| 4 KiB | 92,728 | 0.38 | 96% | 2.53 | 168 µs | 262 µs | 352 µs | 442 µs |
| 64 KiB | 50,136 | 3.29 | 80% | 0.24 | 295 µs | 451 µs | 705 µs | 1.03 ms |
| 1 MiB | 5,293 | 5.55 | 25% | 0.045 | 2.88 ms | 3.67 ms | 4.98 ms | 5.51 ms |

At 1 MiB the cache core is a quarter busy: the one load thread, which
receives 5.55 GB/s, is the limit there, not the cache.

## Hits from disk

384 chunks of memory (24 MiB, more than 16 answers of 1 MiB in flight
need), 16,384 on disk, `store.disk_writes = 32`; sets larger than memory:
2,000 objects of 4 KiB, 2,000 of 64 KiB, 900 of 1 MiB.

| size | hits/s | GB/s | cache core busy | p50 | p90 | p99 | p99.9 | from disk | from memory | fetched |
|---|---|---|---|---|---|---|---|---|---|---|
| 4 KiB | 48,292 | 0.20 | 80% | 311 µs | 467 µs | 754 µs | 1.05 ms | 488,624 | 53,491 | 2,208 |
| 64 KiB | 31,943 | 2.09 | 76% | 492 µs | 623 µs | 803 µs | 1.47 ms | 359,629 | 4,555 | 2,350 |
| 1 MiB | 4,548 | 4.77 | 56% | 3.15 ms | 4.85 ms | 6.42 ms | 8.65 ms | 42,081 | 12,282 | 2,443 |

## Plain, TLS and IPsec, the same sets

The memory cache again (4,096 chunks), each mode on the same sets (2,000
objects of 4 KiB, 2,000 of 64 KiB, 200 of 1 MiB), all hits from memory.

- **TLS**: TLS 1.3 served by the cache (`serve.tls`), AWS-LC sealing, a
  P-256 certificate; the load thread opens records with longshore's own
  record layer.
- **IPsec**: ESP in transport mode, AES-GCM-128, one SA each way with
  packet offload on both SAs and both policies (iproute2 6.19, as in
  `docs/DGX-Spark-IPSEC-OFFLOAD.md`), covering only 10.100.33.1 and .2. The
  cards did the work: roberto's encrypted 94.2 GB and donbot's decrypted
  93.8 GB over the runs, with no drops. Removed after the runs; both hosts
  were left with no SA and no policy.

| mode | size | hits/s | GB/s | cache core busy | load thread | p50 | p90 | p99 | p99.9 |
|---|---|---|---|---|---|---|---|---|---|
| plain | 4 KiB | 94,271 | 0.39 | 95% | 77% | 164 µs | 250 µs | 385 µs | 606 µs |
| tls | 4 KiB | 89,256 | 0.37 | 99% | 80% | 176 µs | 270 µs | 369 µs | 459 µs |
| ipsec | 4 KiB | 40,001 | 0.16 | 54% | 39% | 336 µs | 672 µs | 1.18 ms | 1.57 ms |
| plain | 64 KiB | 56,221 | 3.68 | 90% | 95% | 270 µs | 385 µs | 508 µs | 639 µs |
| tls | 64 KiB | 36,313 | 2.38 | 91% | 93% | 401 µs | 606 µs | 819 µs | 1.05 ms |
| ipsec | 64 KiB | 29,939 | 1.96 | 50% | 56% | 492 µs | 803 µs | 1.31 ms | 1.84 ms |
| plain | 1 MiB | 5,270 | 5.53 | 25% | 97% | 2.88 ms | 3.67 ms | 4.98 ms | 5.77 ms |
| tls | 1 MiB | 3,056 | 3.20 | 71% | 96% | 5.11 ms | 5.51 ms | 6.16 ms | 8.39 ms |
| ipsec | 1 MiB | 5,192 | 5.44 | 31% | 91% | 3.01 ms | 3.87 ms | 4.98 ms | 7.47 ms |

4 KiB with more requests in flight:

| mode | connections | hits/s | load thread | p50 | p99 |
|---|---|---|---|---|---|
| plain | 16 | 97,594 | 75% | 160 µs | 352 µs |
| plain | 64 | 141,539 | 100% | 434 µs | 754 µs |
| ipsec | 16 | 36,397 | 37% | 360 µs | 1.25 ms |
| ipsec | 64 | 83,555 | 68% | 721 µs | 1.51 ms |

- **IPsec** with packet offload costs the cache no CPU of its own, the
  card doing the encryption: its core is less busy than with plain TCP at
  4 KiB and 64 KiB (54% and 50% against 95% and 90%, serving fewer hits)
  and about as busy at 1 MiB (31% against 25%, for the same bytes). At 1 MiB it serves what plain does (5.44 against 5.53
  GB/s). At small sizes the encryption on the card dominates each round
  trip, a known cost of the path: the round trip about doubles (p50 164 to
  336 µs at 4 KiB) while neither end's CPU is busy, so a closed loop of 16
  requests in flight gets less than half the hits. More in flight win
  most of it back (83,555 at 64), with the latency as it is.
- **TLS** at 4 KiB costs almost nothing against plain: the cache's core
  is the limit either way. At 64 KiB and 1 MiB the cache seals every byte
  (its core 91% and 71% busy) and the load thread opens them; at 1 MiB the
  load thread is the limit.
- **Plain** at 1 MiB is limited by the one load thread receiving 5.5 GB/s,
  the cache core a quarter busy; at 4 KiB with 64 connections the load
  thread is again the limit at 141,539 hits a second.

## Eight sizes, four load threads (2026-12-04)

The runs above have one load thread, which at 1 MiB receives 5.5 GB/s and
is the limit itself. Here four `http_uring` processes on donbot, pinned to
CPUs 5 to 8 (Cortex-X925), 16 connections each, 64 in flight in all,
against the same one cache core; plain HTTP, all hits from memory (64
objects of each size, 4,096 chunks; 7,794,785 hits from memory, 0 from
disk, 512 fetches: each object once). 10 s a size. Hits a second and GB/s
are the four threads' sum; p50 and p90 the mean of the four, p99 and p99.9
the worst of the four.

| size | hits/s | GB/s | cache core busy | load threads (mean) | p50 | p90 | p99 | p99.9 |
|---|---|---|---|---|---|---|---|---|
| 4 KiB | 146,894 | 0.60 | 100% | 36% | 412 µs | 569 µs | 803 µs | 983 µs |
| 16 KiB | 146,180 | 2.39 | 100% | 42% | 424 µs | 545 µs | 704 µs | 836 µs |
| 32 KiB | 148,693 | 4.87 | 100% | 56% | 418 µs | 532 µs | 688 µs | 836 µs |
| 64 KiB | 110,845 | 7.26 | 100% | 64% | 557 µs | 717 µs | 901 µs | 1.05 ms |
| 128 KiB | 87,539 | 11.48 | 100% | 80% | 717 µs | 909 µs | 1.11 ms | 1.28 ms |
| 256 KiB | 50,461 | 13.23 | 91% | 86% | 1.26 ms | 1.57 ms | 1.97 ms | 2.23 ms |
| 512 KiB | 24,886 | 13.05 | 70% | 88% | 2.49 ms | 3.18 ms | 4.19 ms | 5.24 ms |
| 1 MiB | 12,795 | 13.41 | 62% | 88% | 4.92 ms | 5.41 ms | 6.95 ms | 8.00 ms |

- **Up to 128 KiB the cache core is the limit**, 100% busy: about 147,000
  hits a second at 4 to 32 KiB, and from 64 KiB on the bytes it sends
  take their share (7.3 GB/s at 64 KiB, 11.5 at 128 KiB).
- **From 256 KiB the link is the limit**: 13.2 to 13.4 GB/s, about 106
  Gb/s, what one of the port's two 200 GbE interfaces carries (about 110
  Gb/s measured by itself on 2026-11-26). The cache core has room left:
  62% busy at 1 MiB, sending zero-copy. One core of the cache fills one
  interface from 256 KiB up.
- The latencies are those of 64 requests in flight against one core: at
  4 KiB each waits behind the others for its turn (412 µs p50 at 147,000
  a second), not for the network.

## What the runs found

- **Nagle's algorithm.** The first runs answered a 4 KiB hit in about 40
  ms: the cache sent an answer's head and its body as two writes, the
  kernel held the second back until the first was acknowledged, and the
  client delayed its acknowledgment. With `TCP_NODELAY` 4 KiB hits on 8
  connections went from about 125 a second to about 23,000. It is now on
  by default in the program (`cached.no_delay`) and in the shareable
  client (`Builder::no_delay`), and on in `s3_serve` and `http_uring`.
- **A first configuration too small for its load** (64 chunks of memory
  for 16 readers of 1 MiB, 256 chunks in flight) dropped blocks instead
  of moving them to disk, and 4% to 15% of reads went back to the origin.
  The table above is with memory above what is in flight.
- **An origin given by an address as its host.** With
  `cached.origin.0.host = 10.100.33.1` and no `cached.origin.0.address`,
  the program asked DNS for the literal, which systemd-resolved never
  answered with an address: every miss waited for one until the origin's
  store gave up, 125 s in a reproduction, then a 503. A host that is an
  address is now used as the address (and a `resolv.conf` with three
  nameservers, which glibc allows, no longer stops every core: the
  resolver takes two). A client that hung up while its request waited
  was not noticed until the answer was due, so its connection stayed in
  CLOSE-WAIT until then.
