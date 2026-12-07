# TLS and crypto providers

HTTPS is TLS 1.3 with AES-GCM. rustls always runs the handshake. The crypto
provider, a Cargo feature, decides who seals and opens the records and
which crypto library rustls uses for the handshake.

| Provider | Feature flag | Records sealed and opened by | Handshake crypto | Use it when |
|---|---|---|---|---|
| AWS-LC | `aws-lc` (default; `tls` is the same) | AWS-LC, with no copy of the body | AWS-LC | Throughput matters most: the fastest |
| ring | `ring` | ring, copying each body once | ring | You want ring as the only crypto library, with no AWS-LC (and none of its C build) |
| rustls | `rustls` | rustls's own record layer | ring | You want all of TLS from rustls; it allocates a buffer for every record it sends |
| none | no provider feature | — | — | Plain HTTP, for networks where everything is internal |

## Performance

One client core, AES-128-GCM, 16 KiB records, in a Linux container on an
Apple M3 Max. GB = 10^9 bytes. HTTPS runs over loopback with 8 connections
and 8 MiB bodies; CPU is the client thread's per GB moved.

| Provider | Seal | Open | HTTPS PUT | CPU per GB | HTTPS GET | CPU per GB |
|---|---|---|---|---|---|---|
| none (plain HTTP) | — | — | 12.1 GB/s | 82 ms | 4.08 GB/s | 245 ms |
| AWS-LC | 10.2 GB/s | 11.1 GB/s | 7.20 GB/s | 139 ms | 2.99 GB/s | 333 ms |
| ring | 6.8 GB/s | 6.6 GB/s | 5.14 GB/s | 195 ms | 2.59 GB/s | 385 ms |
| rustls | 6.2 GB/s | 6.7 GB/s | 4.61 GB/s | 217 ms | 2.49 GB/s | 402 ms |

Seal and open measure the record layer alone (`cargo bench -p
longshore-bench --bench tls_providers`); PUT and GET come from `http_uring
--provider`. With ring, TLS adds about twice as much CPU to an upload as
with AWS-LC. [`bench/results/m29-tls-providers.md`](../bench/results/m29-tls-providers.md)
has the conditions and ranges; x86-64 and cloud hosts are still to be
measured.

## Switching a provider on

AWS-LC, the default:

```toml
[dependencies]
longshore = "0.5"
```

ring only, with no AWS-LC in the build:

```toml
[dependencies]
longshore = { version = "0.5", default-features = false, features = ["ring"] }
```

rustls for everything:

```toml
[dependencies]
longshore = { version = "0.5", default-features = false, features = ["rustls"] }
```

No TLS at all (plain HTTP; `ring` stays in the build for request signing):

```toml
[dependencies]
longshore = { version = "0.5", default-features = false }
```

Then turn HTTPS on in the client with `.tls(true)`. Asking for TLS in a
build without a provider makes `build()` fail with an error that names the
feature to enable.

## Choosing at run time

Features add up, so a build can hold several providers, for example
`features = ["aws-lc", "ring"]`, or because two dependencies ask for
different ones. The client then uses the first compiled in of AWS-LC, ring
and rustls, unless told otherwise:

```rust,no_run
use longshore::client::{Builder, TlsProvider};
use longshore::store::creds::Credentials;

let credentials = Credentials::new("ACCESS_KEY", "SECRET_KEY").unwrap();
let client = Builder::new("my-bucket.s3.us-east-1.amazonaws.com", "us-east-1", credentials)
    .tls(true)
    .port(443)
    .tls_provider(TlsProvider::Ring)
    .build()
    .unwrap();
```

Choosing a provider that is not compiled in makes `build()` fail with an
error that names its feature. `compiled()`, called on a provider, says
whether its feature is on in this build: `TlsProvider::Ring.compiled()`.

## What the build needs

A C compiler (GCC or Clang; on macOS, the Xcode command-line tools). ring,
which signs every request, compiles some C and assembly with it in every
build. AWS-LC, the default `aws-lc` provider (`aws-lc-sys` 0.47), compiles
a larger C library with it.

On x86-64 and AArch64 Linux (glibc or musl) and on macOS that is all it
needs: the crate ships the bindings, so no CMake, Go, Perl or NASM.

- CMake and `bindgen-cli` (libclang) are needed only on a target without
  shipped bindings, or when `AWS_LC_SYS_CMAKE_BUILDER=1` or
  `AWS_LC_SYS_NO_ASM=1` asks for the CMake build.
- Go and Perl only for a FIPS build, which longshore does not ask for.
- NASM only on Windows x86-64.

To leave AWS-LC out, build with `default-features = false` and the `ring`
or `rustls` feature, or no provider for plain HTTP (see
[Switching a provider on](#switching-a-provider-on)).
