<p align="center">
  <picture>
    <source
      media="(prefers-color-scheme: light)"
      srcset="https://raw.githubusercontent.com/carverauto/longshore/v0.1.0/assets/longshore-logo-light.png"
    />
    <img
      src="https://raw.githubusercontent.com/carverauto/longshore/v0.1.0/assets/longshore-logo.png"
      alt="Longshore"
      width="900"
    />
  </picture>
</p>

<p align="center">
  <strong>The fastest object-storage client on the planet.</strong>
</p>

<p align="center">
  <a href="https://crates.io/crates/longshore"><img src="https://img.shields.io/crates/v/longshore.svg" alt="crates.io" /></a>
  <a href="https://docs.rs/longshore"><img src="https://img.shields.io/docsrs/longshore" alt="docs.rs" /></a>
  <a href="https://github.com/carverauto/longshore/blob/main/LICENSE"><img src="https://img.shields.io/crates/l/longshore.svg" alt="License" /></a>
</p>

# longshore

longshore is a Rust library for moving large amounts of data to and from
object storage with as little CPU as possible. It talks to Amazon S3,
S3-compatible stores and Google Cloud Storage, and it also handles TCP
connections and file I/O for programs that keep their own data on disk.

It is built for Linux `io_uring` and runs the same code on macOS and on
Linux hosts without the ring, so you can develop and test anywhere. The
design follows the TigerBeetle talk
[The Fastest Object Storage Client in the World](https://youtu.be/NJrqmoNpVGg).

> **Status:** longshore is published on crates.io and under active
> development. The API will change between releases. See [Status][status]
> for what works today and [Limits][limits] for what does not yet.

## Features

- **Fast.** One client thread uploads at up to 36.4 GB/s to Amazon S3 over
  plain HTTP, and 16.7 GB/s with a checksum on every body.
- **Light on CPU.** One thread per core, no locks or async runtime on the
  data path, and uploads handed to the kernel without copying their body.
- **Predictable memory.** Everything is allocated at start-up; nothing is
  allocated while data moves.
- **Works with your code.** Every call returns a `Future` that also has a
  blocking `wait`, so it fits any async executor or plain threads.
- **Many stores.** Amazon S3, S3-compatible stores (tested on Linode Object
  Storage, versitygw, Ceph and RustFS), and Google Cloud Storage.
- **Secure by default.** HTTPS through TLS 1.3, with a choice of crypto
  provider: AWS-LC (default), ring or rustls.
- **Checked data.** CRC-64/NVME on S3 and CRC-32C on Google Cloud Storage;
  downloads are verified when the store returns a checksum.
- **Beyond object storage.** TCP connections for your own protocols, and
  file I/O with direct I/O and ordered writes, on the same thread.
- **Tested hard.** A deterministic simulator with network and disk faults,
  model checking, property tests and fuzzing, alongside runs on real
  kernels and real stores.

## Installation

```toml
[dependencies]
longshore = "0.5"
```

You need Rust 1.89 or later and a C compiler (GCC or Clang; on macOS, the
Xcode command-line tools). See [Requirements](#requirements) for supported
platforms.

## Quick start

Store an object and read it back:

```rust,no_run
use longshore::client::Builder;
use longshore::store::creds::Credentials;

let credentials = Credentials::new("ACCESS_KEY", "SECRET_KEY").unwrap();
let client = Builder::new("my-bucket.s3.us-east-1.amazonaws.com", "us-east-1", credentials)
    .tls(true)
    .port(443)
    .threads(4) // four independent I/O threads
    .build()
    .unwrap();

// A body lives in a buffer borrowed from the client, so the client never
// copies it. Each call takes the buffer and hands it back.
let mut body = client.buffer_blocking();
body.as_mut_slice()[..5].copy_from_slice(b"hello");
let (stored, body) = client.store("greeting", body, 5).wait();
stored.unwrap();
let (fetched, body) = client.fetch("greeting", body).wait();
assert_eq!(fetched.unwrap(), Some(5));
assert_eq!(&body.as_slice()[..5], b"hello");
```

The client can also copy from and into your own slices (`store_from`,
`fetch_into`), stream objects of any size (`upload`, `download`), and
describe objects (`stat`, `list`).

## Examples

Complete programs are in
[`crates/longshore_s3/examples/`](crates/longshore_s3/examples/). Each runs
against a store you name in the environment:

```sh
S3_ENDPOINT=s3.us-east-1.amazonaws.com S3_REGION=us-east-1 S3_BUCKET=my-bucket \
S3_ACCESS_KEY=... S3_SECRET_KEY=... S3_TLS=1 \
    cargo run --release -p longshore_s3 --example streams
```

## Performance

One client thread against Amazon S3 on Linux `io_uring`, 8 MiB objects,
instances in the bucket's region, medians of five runs. GB means 10^9
bytes.

| Request | Graviton4, 300 Gbit/s card | AMD Zen 5, 200 Gbit/s card |
|---|---|---|
| PUT, plain HTTP | 36.4 GB/s | 23.9 GB/s |
| PUT with a CRC-64 checksum on every body | 16.7 GB/s | 14.1 GB/s |
| GET | 4.6 GB/s | 7.9 GB/s |
| HTTPS PUT | 5.1 GB/s | 7.6 GB/s |
| HTTPS GET | 2.8 GB/s | 5.2 GB/s |

More I/O threads raise every row: on Graviton4, eight threads store 31.1
GB/s over HTTPS with a checksum on every body. These figures need the
large-segment address setting, which is off by default.
[Measurements][benchmarks] has the conditions and comparisons with s5cmd
and the AWS CLI, and [`bench/results/`][results] holds every measurement.

## Requirements

| Platform | Support |
|---|---|
| Linux 6.1 or later, x86-64 or AArch64 | Full: `io_uring`, or `epoll` with `Builder::portable(true)` |
| macOS | Portable `kqueue` backend, for development and testing (no core pinning) |
| Other targets | Builds and runs the simulator; `Builder::build` returns `BuildError::Unsupported` |

In a container, `io_uring` needs a seccomp profile that allows it and a
large enough locked-memory limit; see [Running in containers][containers].
The C compiler is for the crypto libraries; [TLS and crypto
providers][tls] lists what the build needs and how to leave AWS-LC out.

## Crates

Most programs depend on `longshore` alone, which gathers the published
crates under one name. They are released together: use the same version
of each.

| Crate | In `longshore` as | What it does |
|---|---|---|
| [`longshore`](https://crates.io/crates/longshore) | | Re-exports every crate below |
| [`longshore_s3`][c-s3] | `store`, `client`, `crypto` | The object store, and the client any thread can share |
| [`longshore_tcp`][c-tcp] | `tcp` | TCP connections and listeners for your own protocols |
| [`longshore_file`][c-file] | `file` | File I/O with direct I/O and ordered writes |
| [`longshore_common`][c-common] | `io`, `sim` | The I/O backends and the simulator |
| [`longshore_http_client`][c-http] | `http` | HTTP/1.1 connection pool |
| [`longshore_stream`][c-stream] | `stream` | One connection's byte stream, plain or TLS |
| [`longshore_tls`][c-tls] | `tls` | TLS 1.3 |
| [`longshore_mailbox`][c-mailbox] | `mailbox` | Lock-free mailboxes between threads |
| [`longshore_dns`][c-dns] | `dns` | DNS for a fixed set of names |
| [`longshore_crc`][c-crc] | `checksum` | CRC-64/NVME and CRC-32C |

Built in this repository but not yet published or part of `longshore`:

- [`longshore_s3_cache`][c-cache]: a transparent cache for S3, with its
  program `longshore-cached`. Waiting on measurements against Amazon S3.
- [`longshore_wal`][c-wal]: a write-ahead log for programs that keep their
  own state. In development.
- [`longshore_statechart`][c-statechart]: hierarchical state machines
  declared once and checked at compile time. In development.

## Documentation

- [API reference](https://docs.rs/longshore) on docs.rs, and for the
  `main` branch at <https://carverauto.github.io/longshore/>
- [Status][status]: what works, and against which stores
- [Limits][limits]: what has not been done, measured or proven
- [How it works][design]: the design and the crates
- [The shareable client][client]: operations, settings, failure behaviour
- [TLS and crypto providers][tls]: choosing a provider, and what the build
  needs
- [The I/O layer][io], [TCP connections][tcp], [Files][file], [The
  write-ahead log][wal], [State machines][statechart]
- [Running in containers][containers]
- [Measurements][benchmarks] and [how to run the benchmarks][bench]

## Contributing

Contributions are welcome. To build and run the tests:

```sh
cargo test --workspace
cargo clippy --workspace --all-targets --all-features -- -D warnings
./scripts/test.sh        # the tests, the model checks, then the real-kernel checks
```

The simulator, unit and property tests run on macOS; anything that uses
`io_uring` runs on Linux, and `scripts/test-linux.sh` starts a container
for it when you are on another system. [Building and testing][testing]
explains every check.

Larger changes start as a proposal under [`openspec/`](openspec/), which
also holds the project's conventions (`openspec/project.md`). Every pull
request goes through the project's review gate before it is merged.

## License

Licensed under the [Apache License 2.0](LICENSE).

[bench]: https://github.com/carverauto/longshore/blob/main/bench/README.md
[benchmarks]: https://github.com/carverauto/longshore/blob/main/docs/benchmarks.md
[client]: https://github.com/carverauto/longshore/blob/main/docs/client.md
[containers]: https://github.com/carverauto/longshore/blob/main/docs/containers.md
[design]: https://github.com/carverauto/longshore/blob/main/docs/design.md
[file]: https://github.com/carverauto/longshore/blob/main/docs/file.md
[io]: https://github.com/carverauto/longshore/blob/main/docs/io.md
[tcp]: https://github.com/carverauto/longshore/blob/main/docs/tcp.md
[tls]: https://github.com/carverauto/longshore/blob/main/docs/tls.md
[wal]: https://github.com/carverauto/longshore/blob/main/docs/wal.md
[limits]: https://github.com/carverauto/longshore/blob/main/docs/limits.md
[results]: https://github.com/carverauto/longshore/tree/main/bench/results
[statechart]: https://github.com/carverauto/longshore/blob/main/docs/statechart.md
[status]: https://github.com/carverauto/longshore/blob/main/docs/status.md
[testing]: https://github.com/carverauto/longshore/blob/main/docs/testing.md
[c-cache]: https://github.com/carverauto/longshore/blob/main/crates/longshore_s3_cache/README.md
[c-common]: https://github.com/carverauto/longshore/blob/main/crates/longshore_common/README.md
[c-crc]: https://github.com/carverauto/longshore/blob/main/crates/longshore_crc/README.md
[c-dns]: https://github.com/carverauto/longshore/blob/main/crates/longshore_dns/README.md
[c-file]: https://github.com/carverauto/longshore/blob/main/crates/longshore_file/README.md
[c-http]: https://github.com/carverauto/longshore/blob/main/crates/longshore_http_client/README.md
[c-mailbox]: https://github.com/carverauto/longshore/blob/main/crates/longshore_mailbox/README.md
[c-s3]: https://github.com/carverauto/longshore/blob/main/crates/longshore_s3/README.md
[c-statechart]: https://github.com/carverauto/longshore/blob/main/crates/longshore_statechart/README.md
[c-stream]: https://github.com/carverauto/longshore/blob/main/crates/longshore_stream/README.md
[c-tcp]: https://github.com/carverauto/longshore/blob/main/crates/longshore_tcp/README.md
[c-tls]: https://github.com/carverauto/longshore/blob/main/crates/longshore_tls/README.md
[c-wal]: https://github.com/carverauto/longshore/blob/main/crates/longshore_wal/README.md
