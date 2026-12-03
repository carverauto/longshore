# The cache on Kubernetes: scaling and rolling updates under load

Measured 2026-12-02 with `deploy/cache/` on OrbStack's Kubernetes (v1.36,
one arm64 node, Linux 7.2), `longshore-cached` on `io_uring`, built from
the branch `add-s3-cache`. Tasks 5.6 and 5.8.

## Set-up

- The cache: a StatefulSet of three pods of two cores each, found by each
  other through the headless service's name (`cached.cluster_every = 2s`,
  `cached.cluster_round = 1s`), each relaying a key another core of the pod
  owns over its Unix-domain socket and one another pod owns over TCP;
  256 chunks of memory and 2,048 on a volume per pod, the log and
  `store.save` on, `cached.leave_wait = 8s`, a grace period of 40 s.
- The origin: one RustFS. The bucket and 200 objects of 300 KB were
  written through the cache.
- The load (`load.yaml`): four readers of random objects through the
  service's shared port, each counting a second at a time the answers that
  were a 200 with the whole body, the other answers, and the failed
  connections.

## Scaled up and down (`scale.sh`)

Three pods, then five, then two, then three, 30 to 60 s apart:

| | whole 200s | other answers | failed connections |
|---|---|---|---|
| 181 s under load | 191,381 | 0 | 0 |

## Two rolling updates (`roll.sh`)

The cluster warmed for 40 s, rolled, ran 40 s, and rolled again:

| | whole 200s | other answers | failed connections |
|---|---|---|---|
| 152 s under load | 159,246 | 0 | 0 |

Each pod, each update, from its own log:

| | |
|---|---|
| stop, from the signal to the end of the save | 8.19 to 8.23 s: the leave of 8 s, then every answer under way sent and the memory tier saved in under 230 ms |
| blocks saved a core | 94 to 114 |
| start, to serving | 35 to 70 ms, the disk tier's log taken back first |
| after the restart | every saved block restored; nothing fetched from the origin again; no relay failed |

## What the runs found, fixed before these

- A refresher sent every node's request as one host of its HTTP client,
  whose pool reuses an idle connection by host: a pod added was asked over
  a connection kept to another, and saw only the pods there before it.
  Each node is now a host of its own.
- A pod scaled away stayed in the service's records while it stopped
  (`publishNotReadyAddresses`), and readers that resolved it then were
  refused: the service no longer publishes pods that are not ready, and
  the leave (8 s) is above the records' lifetime (5 s).
- On `io_uring` a read relayed between the two cores of a pod came back
  as a head with no body: the owner sent the body in place, which Linux
  does not do on a Unix-domain socket. A connection from another core is
  sent to with an ordinary send, and the simulator now refuses an in-place
  send on a Unix-domain socket as Linux does. The readers count a 200 only
  with its whole body since.
