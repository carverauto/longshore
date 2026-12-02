// Copyright 2026 Carver Automation Corporation.
//
// Licensed under the Apache License, Version 2.0 (the "License").
// SPDX-License-Identifier: Apache-2.0

//! `longshore-cached <file>`: the S3 cache of `longshore_s3_cache` as a
//! program, running the node the file describes until `SIGTERM` or
//! `SIGINT`.
//!
//! One thread a core, pinned if told to, each with its own backend
//! (`io_uring` on Linux, `kqueue` or `epoll` elsewhere or when told to be
//! portable), its own cache, its own slice of memory and of each drive,
//! and its own stores of the origins: a shard. The shards share nothing on
//! a request's path. With more than one core, or other nodes, each shard
//! owns the keys rendezvous hashing gives it and relays the others to
//! their owner; one thread more learns the cluster and publishes its map
//! to the node's shards.
//!
//! A stop, on `SIGTERM` or `SIGINT`, announces the node as leaving, waits
//! for the other nodes to hear it (`cached.leave_wait`), then stops every
//! shard: no new connection is taken, every answer under way is sent,
//! and, with `store.save`, the memory tier is saved to the disk tier, all
//! within `cached.stop_timeout`. A shard whose backend fails ends alone,
//! and the others serve on.
//!
//! What the program reads is one file: its own lines and the cache's
//! settings ([`program`]).

mod boot;
mod build;
mod node;
mod pem;
mod program;
mod refresh;
mod shard;
mod signals;
mod start;
#[cfg(test)]
mod tests;

use crate::node::{Node, Note};
use crate::shard::Ended;
use std::process::ExitCode;
use std::time::{Duration, Instant};

fn main() -> ExitCode {
    let began = Instant::now();
    let Some(path) = std::env::args().nth(1).filter(|a| !a.starts_with('-')) else {
        eprintln!("usage: longshore-cached <file>");
        return ExitCode::from(2);
    };
    let text = match std::fs::read(&path) {
        Ok(text) => text,
        Err(e) => {
            eprintln!("longshore-cached: {path}: {e}");
            return ExitCode::from(2);
        }
    };
    let vars: Vec<_> = std::env::vars_os().collect();
    let shared = match start::shared(&text, &vars) {
        Ok(shared) => shared,
        Err(why) => {
            eprintln!("longshore-cached: {path}: {why}");
            return ExitCode::from(2);
        }
    };
    let portable = shared.program.portable;
    // Before any thread: every one started from here leaves them to `wait`.
    signals::block();
    let node = match start_node(shared, portable) {
        Ok(node) => node,
        Err(why) => {
            eprintln!("longshore-cached: {why}");
            return ExitCode::FAILURE;
        }
    };
    eprintln!(
        "longshore-cached: {} shards serving, {} ms after start",
        node.cores(),
        began.elapsed().as_millis()
    );
    let to = node.sender();
    let signals = std::thread::Builder::new()
        .name("longshore-cached-signals".to_string())
        .spawn(move || loop {
            if to.send(Note::Signal(signals::wait())).is_err() {
                return;
            }
        });
    if let Err(e) = signals {
        eprintln!("longshore-cached: no thread for signals: {e}");
        node.stop();
        node.join();
        return ExitCode::FAILURE;
    }
    serve(node)
}

/// Start the node on the kernel's backend.
fn start_node(shared: crate::build::Shared, portable: bool) -> Result<Node, String> {
    #[cfg(target_os = "linux")]
    if !portable {
        return Node::start::<longshore_common::io::uring::UringIo>(shared);
    }
    let _: bool = portable;
    Node::start::<longshore_common::io::posix::PosixIo>(shared)
}

/// Serve until a signal, or until every shard has ended: then stop.
fn serve(node: Node) -> ExitCode {
    let cores = usize::from(node.cores());
    let (mut ended, mut failed) = (0, 0);
    let mut leaving: Option<Instant> = None;
    let mut stopping = false;
    while ended < cores {
        if let Some(since) = leaving.filter(|_| !stopping) {
            if since.elapsed() >= node.leave_wait() {
                node.stop();
                stopping = true;
            }
        }
        let Some(note) = node.next(Duration::from_millis(100)) else {
            continue;
        };
        match note {
            Note::Signal(sig) if leaving.is_none() => {
                eprintln!("longshore-cached: signal {sig}: leaving, then stopping");
                node.leave();
                leaving = Some(Instant::now());
            }
            // A second signal stops at once.
            Note::Signal(_) => {
                node.stop();
                stopping = true;
            }
            Note::Ended(core, Ended::Failed(why)) => {
                eprintln!("longshore-cached: core {core} ended: {why}");
                (ended, failed) = (ended + 1, failed + 1);
            }
            Note::Ended(core, Ended::Stopped { saved, in_time, .. }) => {
                let saved = saved.map_or(String::new(), |b| format!(", {b} blocks saved"));
                let late = if in_time { "" } else { ", past its bound" };
                let after = leaving.map_or(0, |at| at.elapsed().as_millis());
                eprintln!("longshore-cached: core {core} stopped{saved}{late}, {after} ms after the signal");
                ended += 1;
            }
            Note::Refresher(why) => eprintln!("longshore-cached: the cluster: {why}"),
        }
    }
    node.stop();
    node.join();
    if failed > 0 && !stopping {
        ExitCode::FAILURE
    } else {
        ExitCode::SUCCESS
    }
}
