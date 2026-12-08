// Copyright 2026 Carver Automation Corporation.
//
// Licensed under the Apache License, Version 2.0 (the "License").
// SPDX-License-Identifier: Apache-2.0

use super::{duration, Members, Program, SEC};
use std::net::SocketAddr;

const FILE: &str = "\
# A node of a cluster of two.
cached.name = cache-0
cached.cores = 4
cached.pin = 2
serve.connections = 512   # the cache's own
cached.listen = 127.0.0.1:9000
cached.port = 9100
cached.unix_dir = /run/longshore
cached.nodes = 10.0.0.5:9000, 10.0.0.6:9000
cached.origin.0.bucket = data
cached.origin.0.host = s3.us-east-1.amazonaws.com
cached.origin.0.region = us-east-1
cached.origin.1.bucket = logs
cached.origin.1.host = minio.test
cached.origin.1.region = local
cached.origin.1.tls = false
cached.origin.1.path_style = true
cached.origin.1.address = 192.0.2.7:9001
cached.drives = /mnt/a, /mnt/b
store.memory_chunks = 64
";

#[test]
fn an_origin_whose_host_is_an_address_is_not_resolved() {
    let file = "cached.origin.0.bucket = data
cached.origin.0.host = 10.100.33.1
cached.origin.0.region = us-east-1
cached.origin.0.tls = false
cached.origin.0.path_style = true
cached.origin.0.port = 9080
cached.origin.1.bucket = data
cached.origin.1.host = 2001:db8::7
cached.origin.1.region = us-east-1
cached.origin.2.bucket = data
cached.origin.2.host = s3.test
cached.origin.2.region = us-east-1
";
    let (p, _) = Program::read(file.as_bytes()).unwrap();
    let addresses: Vec<Option<SocketAddr>> = p.origins.iter().map(|o| o.address).collect();
    assert_eq!(
        addresses,
        [
            Some("10.100.33.1:9080".parse().unwrap()),
            Some("[2001:db8::7]:443".parse().unwrap()),
            None,
        ]
    );
}

#[test]
fn a_file_is_the_program_s_lines_and_the_cache_s_settings() {
    let (p, rest) = Program::read(FILE.as_bytes()).unwrap();
    assert_eq!((p.name.as_str(), p.cores, p.pin), ("cache-0", 4, Some(2)));
    assert_eq!(p.listen, "127.0.0.1:9000".parse::<SocketAddr>().unwrap());
    assert_eq!(p.ports(), [9100, 9101, 9102, 9103]);
    assert_eq!(p.unix_dir.as_deref(), Some("/run/longshore"));
    let nodes = vec![
        "10.0.0.5:9000".parse().unwrap(),
        "10.0.0.6:9000".parse().unwrap(),
    ];
    assert_eq!(p.members, Members::Nodes(nodes));
    assert_eq!(
        p.leave_ns,
        p.every_ns + p.round_ns,
        "long enough to be heard"
    );
    assert_eq!(p.origins.len(), 2);
    assert_eq!(
        p.origins[0].host_header(),
        "data.s3.us-east-1.amazonaws.com"
    );
    assert_eq!((p.origins[0].tls, p.origins[0].port()), (true, 443));
    assert_eq!(p.origins[1].host_header(), "minio.test");
    assert_eq!((p.origins[1].tls, p.origins[1].port()), (false, 80));
    assert_eq!(p.drives, ["/mnt/a", "/mnt/b"]);
    assert!(p.sharded());
    // The settings keep their lines where they were, the program's blank.
    let rest = String::from_utf8(rest).unwrap();
    let lines: Vec<&str> = rest.lines().collect();
    assert_eq!(
        lines[4].trim(),
        "serve.connections = 512   # the cache's own"
    );
    assert_eq!(lines[19].trim(), "store.memory_chunks = 64");
    assert!(lines.iter().all(|l| !l.contains("cached.")));
}

#[test]
fn a_name_is_resolved_on_the_shared_port_unless_told_otherwise() {
    let text = "cached.cluster_name = cache.svc.cluster.local\ncached.nameservers = 10.96.0.10\n";
    let (p, _) = Program::read(text.as_bytes()).unwrap();
    let servers = vec!["10.96.0.10:53".parse().unwrap()];
    let host = "cache.svc.cluster.local".to_string();
    assert_eq!(
        p.members,
        Members::Name {
            host,
            port: 9000,
            servers
        }
    );
}

#[test]
fn what_cannot_be_read_is_refused_naming_its_line() {
    let refused = |text: &str| Program::read(text.as_bytes()).unwrap_err();
    assert_eq!(refused("\ncached.cores = 0\n").line, 2);
    assert_eq!(refused("cached.colors = 4\n").line, 1);
    assert_eq!(refused("cached.cores = 2\ncached.cores = 3\n").line, 2);
    assert_eq!(
        refused("cached.origin.1.bucket = b\n").line,
        1,
        "origins in order"
    );
    assert!(refused("cached.origin.0.bucket = b\n")
        .what
        .contains("host"));
    let both = "cached.nodes = 10.0.0.5:9000\ncached.cluster_name = x\n";
    assert_eq!(refused(both).line, 0);
    assert_eq!(
        refused("cached.tls_cert = a.pem\n").line,
        0,
        "a key goes with it"
    );
    assert_eq!(refused("cached.port = 65535\ncached.cores = 2\n").line, 0);
}

#[test]
fn a_node_alone_of_one_core_is_no_shard() {
    let (p, rest) = Program::read(b"store.memory_chunks = 8\n").unwrap();
    assert!(!p.sharded());
    assert_eq!((p.leave_ns, p.stop_ns), (0, 20 * SEC));
    assert_eq!(rest, b"store.memory_chunks = 8\n\n");
}

#[test]
fn a_wait_to_leave_of_the_longest_rounds_is_the_longest_wait() {
    let file = "cached.nodes = 10.0.0.5:9000\n\
                cached.cluster_every = 18446744073709ms\n\
                cached.cluster_round = 18446744073709ms\n";
    let (p, _) = Program::read(file.as_bytes()).unwrap();
    assert_eq!(p.every_ns, 18_446_744_073_709 * 1_000_000);
    assert_eq!(p.leave_ns, u64::MAX);
}

#[test]
fn durations_read_as_the_settings_read_them() {
    assert_eq!(duration("250ms"), Some(250_000_000));
    assert_eq!(duration("20s"), Some(20 * SEC));
    assert_eq!(duration("2m"), Some(120 * SEC));
    assert_eq!(duration("0"), Some(0));
    assert_eq!(duration("5"), None);
    assert_eq!(duration("1d"), None);
}
