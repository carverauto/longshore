// Copyright 2026 Carver Automation Corporation.
//
// Licensed under the Apache License, Version 2.0 (the "License").
// SPDX-License-Identifier: Apache-2.0

//! Settings an I/O thread could not start with are refused at build, on
//! every platform, before any thread exists.

use longshore_s3::client::{BuildError, Builder, TlsProvider};
use longshore_s3::creds::Credentials;
use std::net::SocketAddr;
use std::time::Duration;

#[cfg(test)]
fn settings(host: &str) -> Builder {
    let credentials = Credentials::new("AKIDEXAMPLE", "secret").unwrap();
    Builder::new(host, "us-east-1", credentials).nameservers(vec!["192.0.2.53:53".parse().unwrap()])
}

fn refused(b: Builder) -> bool {
    matches!(b.build(), Err(BuildError::Setting(_)))
}

/// Built, with its I/O threads started, where the client runs at all.
fn built(b: Builder) -> bool {
    match b.build() {
        Ok(_) => cfg!(any(target_os = "linux", target_os = "macos")),
        Err(BuildError::Unsupported) => !cfg!(any(target_os = "linux", target_os = "macos")),
        Err(_) => false,
    }
}

#[test]
fn a_region_longer_than_64_bytes_is_refused() {
    let b = settings("bucket.s3.example.com").region(&"r".repeat(65));
    assert!(refused(b));
}

#[test]
fn more_than_two_nameservers_are_refused() {
    let b = settings("bucket.s3.example.com").nameservers(
        (1..=3)
            .map(|n| SocketAddr::from(([192, 0, 2, n], 53)))
            .collect(),
    );
    assert!(refused(b));
}

#[test]
fn a_host_dns_cannot_look_up_is_refused_unless_an_address_is_given() {
    for host in [
        "bucket..example.com",
        "bucket example.com",
        "bücket.example",
    ] {
        assert!(refused(settings(host)), "{host:?}");
        let fixed = settings(host).address(Some("192.0.2.1:80".parse().unwrap()));
        assert!(!refused(fixed), "{host:?} with a fixed address");
    }
}

#[test]
fn ordinary_settings_pass_the_checks() {
    let b = settings("bucket.s3.example.com")
        .region(&"r".repeat(64))
        .nameservers(vec![
            "192.0.2.53:53".parse().unwrap(),
            "192.0.2.54:53".parse().unwrap(),
        ]);
    assert!(!refused(b));
}

#[test]
fn ip_literal_hosts_pass_validation_without_nameservers_or_address() {
    let credentials = Credentials::new("AKIDEXAMPLE", "secret").unwrap();
    for host in ["127.0.0.1", "::1", "[::1]", "2001:db8::1", "[2001:db8::1]"] {
        let b = Builder::new(host, "us-east-1", credentials)
            .port(9000)
            .bucket_in_path(Some("horizon".into()))
            .connections(1)
            .buffers(1)
            .operations(1)
            .streams(0)
            .portable(true);
        assert!(built(b), "{host:?} should be accepted as an IP literal");
    }
    let bad_bracketed_v4 = Builder::new("[127.0.0.1]", "us-east-1", credentials);
    assert!(refused(bad_bracketed_v4));
}

#[test]
fn an_ipv6_literal_host_is_refused_with_tls_and_an_ipv4_literal_is_not() {
    let credentials = Credentials::new("AKIDEXAMPLE", "secret").unwrap();
    let plain = |host: &str| {
        Builder::new(host, "us-east-1", credentials)
            .port(9443)
            .bucket_in_path(Some("horizon".into()))
            .connections(1)
            .buffers(1)
            .operations(1)
            .streams(0)
            .portable(true)
    };
    // With or without a TLS provider compiled in, and with one asked for
    // that is not, the refusal names the IPv6 limit.
    for host in ["::1", "[::1]", "2001:db8::1", "[2001:db8::1]"] {
        let providers = [TlsProvider::AwsLc, TlsProvider::Ring, TlsProvider::Rustls];
        let tried = std::iter::once(plain(host).tls(true))
            .chain(providers.map(|p| plain(host).tls(true).tls_provider(p)));
        for b in tried {
            match b.build() {
                Err(BuildError::Setting(msg)) => assert!(msg.contains("IPv6"), "{host:?}: {msg}"),
                Err(e) => panic!("{host:?}: expected a setting error naming IPv6, got {e}"),
                Ok(_) => panic!("{host:?}: an IPv6 literal with TLS must be refused"),
            }
        }
    }
    // A fixed address does not lift the limit for a host in authority form.
    let fixed = plain("[::1]:9443")
        .address(Some("[::1]:9443".parse().unwrap()))
        .tls(true);
    match fixed.build() {
        Err(BuildError::Setting(msg)) => assert!(msg.contains("IPv6"), "{msg}"),
        Err(e) => panic!("[::1]:9443: expected a setting error naming IPv6, got {e}"),
        Ok(_) => panic!("[::1]:9443: an IPv6 literal with TLS must be refused"),
    }
    if TlsProvider::preferred().is_some() {
        assert!(built(plain("127.0.0.1").tls(true)));
    }
}

#[test]
fn timing_and_retry_settings_are_validated() {
    let base = || {
        settings("bucket.s3.example.com")
            .address(Some("127.0.0.1:1".parse().unwrap()))
            .connections(1)
            .buffers(1)
            .operations(1)
            .streams(0)
            .portable(true)
    };
    assert!(refused(base().request_timeout(Duration::ZERO)));
    assert!(refused(base().request_timeout(Duration::from_millis(49))));
    assert!(refused(base().backoff(Duration::ZERO)));
    assert!(refused(base().backoff(Duration::from_millis(49))));
    assert!(refused(base().request_timeout(Duration::MAX)));
    assert!(refused(base().attempts_max(0)));
    assert!(refused(base().backoff(Duration::MAX)));
    assert!(refused(base().backoff_max(Duration::MAX)));
    assert!(refused(
        base()
            .backoff(Duration::from_secs(2))
            .backoff_max(Duration::from_secs(1))
    ));
    let ok = base()
        .request_timeout(Duration::from_secs(10))
        .attempts_max(2)
        .backoff(Duration::from_millis(50))
        .backoff_max(Duration::from_millis(500));
    assert!(built(ok));
}

#[test]
fn a_credentials_file_must_be_an_absolute_path() {
    let relative =
        settings("bucket.s3.example.com").credentials_file(Some("relative/credentials".into()));
    assert!(refused(relative));
    let absolute = settings("bucket.s3.example.com")
        .credentials_file(Some("/etc/longshore/credentials".into()));
    assert!(!refused(absolute));
}

#[test]
fn a_bucket_in_the_path_must_be_a_bucket_name() {
    for bad in [
        "ab",
        "Has-Capitals",
        "with space",
        "with/slash",
        &"x".repeat(64),
    ] {
        let b = settings("s3.example.com").bucket_in_path(Some(bad.into()));
        assert!(refused(b), "{bad:?}");
    }
    let b = settings("s3.example.com").bucket_in_path(Some("my.bucket-1".into()));
    assert!(!refused(b));
}

#[cfg(not(feature = "tls-core"))]
#[test]
fn tls_without_the_feature_is_refused_with_a_setting_error_naming_tls() {
    let b = settings("bucket.s3.example.com").tls(true);
    match b.build() {
        Err(BuildError::Setting(msg)) => {
            assert!(msg.contains("tls"), "setting error must name tls: {msg}");
        }
        _ => panic!("expected BuildError::Setting when tls feature is off"),
    }
}

#[test]
fn a_tls_provider_that_is_not_compiled_in_is_refused_by_its_feature_name() {
    let all = [TlsProvider::AwsLc, TlsProvider::Ring, TlsProvider::Rustls];
    for (p, feature) in all.into_iter().zip(["aws-lc", "ring", "rustls"]) {
        let b = settings("bucket.s3.example.com").tls(true).tls_provider(p);
        match b.build() {
            Err(BuildError::Setting(msg)) => {
                assert!(!p.compiled(), "{p:?} is compiled in but refused: {msg}");
                assert!(
                    msg.contains(feature),
                    "the error must name `{feature}`: {msg}"
                );
            }
            _ => assert!(p.compiled(), "{p:?} is not compiled in but was accepted"),
        }
    }
}

#[test]
fn the_default_tls_provider_is_the_first_compiled_in_of_aws_lc_ring_and_rustls() {
    let expected = [TlsProvider::AwsLc, TlsProvider::Ring, TlsProvider::Rustls]
        .into_iter()
        .find(|p| p.compiled());
    assert_eq!(TlsProvider::preferred(), expected);
    // Without a provider chosen, TLS builds exactly when one is compiled in.
    let b = settings("bucket.s3.example.com").tls(true);
    assert_eq!(refused(b), expected.is_none());
}

#[test]
fn as_many_streams_as_operations_are_refused_and_the_default_stays_below() {
    // Every begun stream keeps a slot for its abort, all perhaps on one
    // thread: with as many streams as slots, their requests have none.
    for (operations, streams) in [(1, 1), (4, 4), (4, 5), (2, 2)] {
        let b = settings("bucket.s3.example.com")
            .operations(operations)
            .streams(streams);
        let Err(BuildError::Setting(what)) = b.build() else {
            panic!("{streams} streams on {operations} operations were not refused");
        };
        assert!(what.contains("streams must be below operations"), "{what}");
    }
    assert!(refused(settings("bucket.s3.example.com").streams(1025)));

    #[cfg(any(target_os = "linux", target_os = "macos"))]
    {
        let on = |operations: u32| {
            settings("bucket.s3.example.com")
                .address(Some("127.0.0.1:1".parse().unwrap()))
                .operations(operations)
                .portable(true)
        };
        // One slot: the default turns streams off, and opening one fails
        // at once rather than wait for ever.
        let client = on(1).build().expect("one slot, streams off by default");
        let opened = client.upload("k").wait();
        assert_eq!(opened.err(), Some(longshore_s3::client::Error::NoStreams));
        // Fewer slots than the default 4 streams: the default is one fewer.
        drop(on(3).build().expect("three slots, two streams by default"));
        drop(
            on(4)
                .streams(3)
                .build()
                .expect("three streams on four slots"),
        );
        drop(on(1).streams(0).build().expect("one slot with streams off"));
    }
}

#[test]
fn builder_validation_edges_and_non_utf8_credentials_and_partial_start_failure() {
    let no_operations = settings("bucket.s3.example.com").operations(0);
    assert!(refused(no_operations));

    let no_buffers = settings("bucket.s3.example.com").buffers(0);
    assert!(refused(no_buffers));

    let small_buffers = settings("bucket.s3.example.com").buffer_size(8191);
    assert!(refused(small_buffers));

    let tiny_tls = settings("bucket.s3.example.com")
        .tls_buffer_size(longshore_http_client::client::TLS_BUFFER_MIN - 1);
    assert!(refused(tiny_tls));

    let over_one_gib_tls = settings("bucket.s3.example.com").tls_buffer_size((1 << 30) + 1);
    assert!(refused(over_one_gib_tls));

    let huge_tls = settings("bucket.s3.example.com").tls_buffer_size(u32::MAX);
    assert!(refused(huge_tls));

    // Exact 1 GiB upper bound passes validation (plain HTTP avoids allocating
    // 1 GiB aligned TLS buffers).
    let one_gib_tls = settings("bucket.s3.example.com")
        .address(Some("127.0.0.1:1".parse().unwrap()))
        .connections(1)
        .buffers(1)
        .buffer_size(8192)
        .operations(1)
        .streams(0)
        .portable(true)
        .tls_buffer_size(1 << 30);
    assert!(built(one_gib_tls));

    #[cfg(all(feature = "tls-core", any(target_os = "linux", target_os = "macos")))]
    {
        if TlsProvider::preferred().is_some() {
            let client = settings("bucket.s3.example.com")
                .address(Some("127.0.0.1:1".parse().unwrap()))
                .tls(true)
                .connections(2)
                .buffers(2)
                .buffer_size(8192)
                .tls_buffer_size(40_001)
                .portable(true)
                .build()
                .expect("TLS client with explicit tls_buffer_size should build");
            assert_eq!(client.buffer_size(), 8192);
        }
    }

    let long_host = settings(&"a".repeat(254)).address(Some("192.0.2.1:80".parse().unwrap()));
    assert!(refused(long_host));

    #[cfg(unix)]
    {
        use std::ffi::OsStr;
        use std::os::unix::ffi::OsStrExt;
        use std::path::PathBuf;

        let non_utf8 = settings("bucket.s3.example.com")
            .credentials_file(Some(PathBuf::from(OsStr::from_bytes(b"/etc/\xff/creds"))));
        assert!(refused(non_utf8));
    }

    // Subprocess partial multi-thread start failure cleanup under lowered RLIMIT_NOFILE.
    #[cfg(any(target_os = "linux", target_os = "macos"))]
    {
        if std::env::var_os(PARTIAL_START).is_some() {
            partial_start_fails_with_io_error();
            return;
        }
        rerun_with_nofile_limit(
            "builder_validation_edges_and_non_utf8_credentials_and_partial_start_failure",
            24,
        );
    }
}

/// Set in the child that runs the partial start.
#[cfg(any(target_os = "linux", target_os = "macos"))]
const PARTIAL_START: &str = "LONGSHORE_S3_PARTIAL_START";

/// 32 threads cannot all start under the child's file limit; the build
/// fails with an I/O error once some have started.
#[cfg(test)]
#[cfg(any(target_os = "linux", target_os = "macos"))]
fn partial_start_fails_with_io_error() {
    let partial = settings("bucket.s3.example.com")
        .address(Some("127.0.0.1:1".parse().unwrap()))
        .threads(32)
        .connections(1)
        .buffers(1)
        .operations(1)
        .streams(0)
        .waiters(1)
        .portable(true);
    assert!(matches!(partial.build(), Err(BuildError::Io(_))));
}

/// Runs `test` again in a child with `PARTIAL_START` set and
/// `RLIMIT_NOFILE` lowered to `nofile`, and asserts it passes.
#[cfg(test)]
#[cfg(any(target_os = "linux", target_os = "macos"))]
fn rerun_with_nofile_limit(test: &str, nofile: u64) {
    use std::os::unix::process::CommandExt;
    #[cfg(target_os = "linux")]
    const RLIMIT_NOFILE: i32 = 7;
    #[cfg(target_os = "macos")]
    const RLIMIT_NOFILE: i32 = 8;
    #[repr(C)]
    struct Rlimit {
        rlim_cur: u64,
        rlim_max: u64,
    }
    extern "C" {
        fn setrlimit(resource: i32, rlim: *const Rlimit) -> i32;
    }
    let exe = std::env::current_exe().unwrap();
    let mut cmd = std::process::Command::new(exe);
    let _: &mut std::process::Command = cmd.arg(test).arg("--exact").env(PARTIAL_START, "1");
    unsafe {
        let _: &mut std::process::Command = cmd.pre_exec(move || {
            let lim = Rlimit {
                rlim_cur: nofile,
                rlim_max: nofile,
            };
            if setrlimit(RLIMIT_NOFILE, &lim) != 0 {
                return Err(std::io::Error::last_os_error());
            }
            Ok(())
        });
    }
    let out = cmd.output().unwrap();
    assert!(
        out.status.success(),
        "partial start child failed:\nstdout={}\nstderr={}",
        String::from_utf8_lossy(&out.stdout),
        String::from_utf8_lossy(&out.stderr)
    );
}
