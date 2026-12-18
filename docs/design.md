# How it works

A store runs on one thread, driven by `io_uring` completions. There are no
locks and no async runtime on that thread. Sockets and buffers are registered with the
kernel once.

Buffers, connection slots and operation slots are sized from the
configuration and allocated when the client is built. Nothing is allocated
after that, and the tests run under an allocator that aborts if something
is. The TLS handshake is the exception, because `rustls` allocates.

The client makes no copy of an upload's body. By default it reads the body
once, from the caller's registered buffer, to compute the checksum that goes
with the upload; `checksums(false)` on the builder turns that pass off. Over plain HTTP the
body is then sent from that buffer. Over HTTPS sealing reads the body once
more and writes the records into the connection's send buffer, and those
records are what is sent. Whether a send is zero-copy is decided for each
send, not for the body. A send of 64 KiB or more is submitted with `SEND_ZC`,
and a smaller one is an ordinary send that the kernel copies. When a send
completes short, the rest is sent again. Over plain HTTP that remainder is a
zero-copy send only if it is still 64 KiB or more. Over HTTPS the remainder
is always an ordinary send that the kernel copies, however large it is.
Requests are signed over the head only, so a body is never run through a
cryptographic hash.

DNS, HTTP, the TLS record layer and the store's retry logic are written
against an `Io` trait and do no I/O themselves. The same code runs on the
real kernel and in `longshore_sim`, a simulator with virtual sockets, files and
time. The simulator is seeded, so a failing run replays exactly, and it can
inject resets, short writes, partial reads, flipped bits and delays.

Timers fire at intervals the client chooses. It refreshes DNS, retires
connections and rereads credentials on its own schedule, whatever a server
suggests.

## Layout


The library is eleven crates in `crates/`, and a twelfth that gathers ten of
them: `longshore_s3_cache` is not in it, nor published, until it is done.
Two more crates serve the tests and are never published: `longshore_sim`,
the simulator, and `longshore_explore`, the explorer.

| Crate | Contents | Uses |
|---|---|---|
| `longshore_common` | `io`: the `Io` trait, `Engine<W>`, the `io_uring` backend on raw system calls, the portable POSIX (`kqueue`/`epoll`) backend, and the allocation guard. `digest`: the digest of a state, for tests and model checkers | Nothing outside the standard library |
| `longshore_dns` | Resolver for A and AAAA records over UDP | `longshore_common` |
| `longshore_crc` | CRC-64/NVME, CRC-32C, base64, with their own kernels for x86-64 and AArch64 | Nothing outside the standard library |
| `longshore_tls` | TLS 1.3 record layer and the `rustls` handshake wrapper (optional, behind the default-on `tls` feature) | `longshore_common`, `aws-lc-sys`, `rustls`, `webpki-roots` |
| `longshore_stream` | Plain-or-TLS byte stream (`Stream`) over `Io` | `longshore_common`, optional `longshore_tls` |
| `longshore_http_client` | HTTP/1.1 client with a connection pool and chunked decoding, and a server used by the tests | `longshore_common`, `longshore_stream`, optional `longshore_tls` |
| `longshore_mailbox` | Bounded lock-free `Copy` MPSC mailboxes, `Io` wake/drain, generic `Pool`/waiters, and `CallFuture`/`block_on` | `longshore_common` |
| `longshore_s3` | The store: operations, SigV4 and Azure Shared Key signing, retries, listing, credentials. `client`: a handle any thread can share, over one or more I/O threads that each run a store, with lent buffers. `crypto`: SHA-256 and HMAC-SHA256 | The seven above (optional `longshore_tls`), `ring` |
| `longshore_tcp` | `Net`: a fixed set of TCP and Unix-domain connections and listeners with framing, frames lent in place, counted frame memory and optional TLS; `KernelTransport` over `Io`; the checks every backend runs | `longshore_common`, `longshore_stream`, optional `longshore_tls` |
| `longshore_file` | `Files`: a fixed set of files and operations over `Io`, with handles that cannot reach a reused slot, whole transfers, ordered sequences, buffers lent without copies, direct I/O checked before submission and one error type; file I/O only; the checks every backend runs | `longshore_common` |
| `longshore_s3_cache` | `Cache`: a cache for S3, a set planned and driven like `Net` and `Files`, one a core on the backend its disk tier's files and its origin's store share: a memory and a disk tier, fills raced against a slow origin, consistency modes, request verification, writes relayed, and a cluster of shards; its program `longshore-cached`. Documented in `crates/longshore_s3_cache/docs/`; not in the facade, nor published, until `openspec/changes/verify-s3-cache` is done | `longshore_common`, `longshore_crc`, `longshore_file`, `longshore_http_client`, `longshore_s3`, `longshore_stream`, `longshore_tls` (with TLS), `longshore_mailbox`, `longshore_dns` |
| `longshore` | No code. It re-exports the others as `longshore::io`, `dns`, `checksum`, `stream`, `tls` (feature `tls`), `http`, `tcp`, `file`, `mailbox`, `store`, `client` and `crypto` | The eleven above |

| `longshore_sim` | `SimIo`: the engine over a virtual world of sockets, files, a disk, packets and time, every decision drawn from one seed or a scripted chooser; the disk and the chooser are UltraState's `ultrastate_sim`, which it adapts to `Io`. Not published; tests name it as a development dependency | `longshore_common`, `ultrastate_sim` |
| `longshore_explore` | The explorer: every list of answers to the simulator's decisions within a scenario's bounds, on stateright. Not published | `longshore_common`, `longshore_sim`, `stateright` |

A protocol crate does no I/O of its own. It submits operations to an `Io`
and is fed their completions, so each one runs the same on the kernel and
in the simulator. Every outside dependency is named once, in the workspace
`Cargo.toml`.

`crates/longshore-bench` has the benchmarks and the programs that check the
real kernel path. It is not published.

`deploy/seccomp/` has a seccomp profile that allows `io_uring` in a
container.

`fuzz/` has a fuzz target for every reader of bytes from outside the
process: the HTTP, DNS, TLS and S3 parsers, the in-tree S3 server's
requests, the cache's requests, files and program, the CRC kernels, TLS handshakes, and the TCP
connection set (its framing, and its model test driven by the fuzzer).
CI fuzzes every target `cargo fuzz list` names. `bench/results/` has every
measurement with the conditions it was taken under, and `bench/README.md`
explains how to run the benchmarks and summarise repeated runs.
