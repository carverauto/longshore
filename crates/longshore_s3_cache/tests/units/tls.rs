// Copyright 2026 Carver Automation Corporation.
//
// Licensed under the Apache License, Version 2.0 (the "License").
// SPDX-License-Identifier: Apache-2.0

//! What asking for TLS plans, and what is refused: built without the
//! `tls` feature, the plan itself; with it, a certificate for a cache not
//! planned for TLS, and listening in the clear when it was.

use crate::bench::HEAD;
use longshore_common::io::Limits;

fn base() -> Limits {
    Limits::BASE.with_small_buffer_size(HEAD)
}

#[test]
#[cfg(not(feature = "tls-core"))]
fn built_without_tls_a_plan_that_asks_for_it_is_refused_naming_tls() {
    use crate::bench::sizes;
    use longshore_s3_cache::{CacheConfig, ConfigError};
    let refused = CacheConfig::plan(base(), sizes(2).with_tls());
    assert_eq!(refused.unwrap_err(), ConfigError::Tls);
    // In the clear, the same plan is had.
    let (_, cfg) = CacheConfig::plan(base(), sizes(2)).unwrap();
    assert!(!cfg.tls());
}

#[cfg(feature = "tls-core")]
mod with_tls {
    use super::base;
    use crate::bench::{sizes, Bench, ADDR};
    use longshore_s3_cache::{
        Cache, CacheConfig, ConfigError, ServerSetup, TLS_BUFFER_DEFAULT, TLS_BUFFER_MIN,
    };
    use std::io::ErrorKind;

    /// The cache's setup, with a certificate for `cache.test`.
    fn setup() -> ServerSetup {
        let made = rcgen::generate_simple_self_signed(vec!["cache.test".into()]).unwrap();
        let (cert, key) = (made.cert.der().to_vec(), made.signing_key.serialize_der());
        ServerSetup::new(&[&cert], &key).unwrap()
    }

    #[test]
    fn a_plan_for_tls_takes_two_large_buffers_a_connection_and_nothing_else_more() {
        let (plain, _) = CacheConfig::plan(base(), sizes(3)).unwrap();
        let (limits, cfg) = CacheConfig::plan(base(), sizes(3).with_tls()).unwrap();
        assert!(cfg.tls());
        assert_eq!(
            (limits.buffers(), limits.buffer_size()),
            (6, TLS_BUFFER_DEFAULT)
        );
        assert_eq!(limits.ops_max(), plain.ops_max(), "one stream operation");
        assert_eq!(limits.sockets_max(), plain.sockets_max());
        assert_eq!(limits.small_buffers(), plain.small_buffers());
    }

    #[test]
    fn a_plan_for_tls_takes_the_large_class_at_its_size_if_it_is_large_enough() {
        let before = base().with_buffers(4).with_buffer_size(TLS_BUFFER_MIN);
        let (limits, _) = CacheConfig::plan(before, sizes(2).with_tls()).unwrap();
        assert_eq!(
            (limits.buffers(), limits.buffer_size()),
            (8, TLS_BUFFER_MIN)
        );
        let small = base().with_buffers(4).with_buffer_size(4096);
        let refused = CacheConfig::plan(small, sizes(2).with_tls());
        assert_eq!(refused.unwrap_err(), ConfigError::ClassSize);
        // A size set with no buffer of it yet is taken over.
        let unused = base().with_buffer_size(4096);
        let (taken, _) = CacheConfig::plan(unused, sizes(2).with_tls()).unwrap();
        assert_eq!(
            (taken.buffers(), taken.buffer_size()),
            (4, TLS_BUFFER_DEFAULT)
        );
    }

    #[test]
    fn a_certificate_for_a_cache_not_planned_for_tls_is_refused() {
        let (limits, cfg) = CacheConfig::plan(base(), sizes(2)).unwrap();
        let cache = Cache::new(cfg, &limits, Vec::new()).unwrap();
        assert!(!cache.secured());
        let refused = cache.with_tls(setup()).err();
        assert_eq!(refused, Some(ConfigError::Tls));
    }

    #[test]
    fn a_cache_planned_for_tls_does_not_listen_in_the_clear() {
        let mut b = Bench::over(base(), sizes(2).with_tls());
        let refused = b.cache.listen(&mut b.io, ADDR).unwrap_err();
        assert_eq!(refused.kind(), ErrorKind::InvalidInput);
        assert!(b.ops().is_empty(), "nothing submitted");
        let mut certified = Bench::over(base(), sizes(2).with_tls());
        let cfg = certified.cfg;
        let (limits, _) = CacheConfig::plan(base(), sizes(2).with_tls()).unwrap();
        certified.cache = Cache::new(cfg, &limits, Vec::new())
            .unwrap()
            .with_tls(setup())
            .unwrap();
        assert!(certified.cache.secured());
        let bound = certified.cache.listen(&mut certified.io, ADDR).unwrap();
        assert_eq!(bound, ADDR);
    }
}
