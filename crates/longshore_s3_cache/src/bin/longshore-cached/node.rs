// Copyright 2026 Carver Automation Corporation.
//
// Licensed under the Apache License, Version 2.0 (the "License").
// SPDX-License-Identifier: Apache-2.0

//! A node: one shard a core, each on a thread of its own, and the thread
//! that learns the cluster. Started together; stopped by announcing the
//! node as leaving, waiting for the other nodes to hear it, and then
//! telling every shard to stop. A shard that ends on its own (its backend
//! failed, or it panicked) is reported, and the others keep serving.

use crate::build::{Backend, Shared};
use crate::refresh::{self, Flags};
use crate::shard::{self, Ended};
use longshore_s3::shards::Shards;
use longshore_s3_cache::Stopper;
use std::sync::atomic::Ordering;
use std::sync::mpsc::{channel, Receiver, Sender};
use std::sync::Arc;
use std::thread::JoinHandle;
use std::time::Duration;

/// What a node tells the program.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Note {
    /// Core `.0`'s shard ended.
    Ended(u16, Ended),
    /// The refresher could not start or failed: the node serves on with
    /// the map it has.
    Refresher(String),
    /// A signal: the node is asked to stop.
    Signal(i32),
}

/// A running node.
pub struct Node {
    shared: Arc<Shared>,
    stoppers: Vec<Stopper>,
    flags: Arc<Flags>,
    notes: Receiver<Note>,
    sender: Sender<Note>,
    threads: Vec<JoinHandle<()>>,
}

/// Sends `Ended::Failed` for a shard whose thread ends without saying how:
/// one that panicked.
struct Report {
    core: u16,
    to: Sender<Note>,
    said: bool,
}

impl Drop for Report {
    fn drop(&mut self) {
        if !self.said {
            let why = format!("core {}: it panicked", self.core);
            // The node may have stopped listening.
            drop(self.to.send(Note::Ended(self.core, Ended::Failed(why))));
        }
    }
}

impl Node {
    /// Start the node `shared` describes on backends of `B`: every shard
    /// built and listening, or none, and why.
    pub fn start<B: Backend + 'static>(shared: Shared) -> Result<Node, String> {
        let shared = Arc::new(shared);
        // Until the cluster is learned, the node is the cluster.
        let alone = Shards::new()
            .with(shared.own)
            .ok_or_else(|| "the node's own entry".to_string())?;
        let _: bool = shared.membership.publish(&alone);
        let (sender, notes) = channel();
        let flags = Arc::new(Flags::default());
        let mut node = Node {
            shared: Arc::clone(&shared),
            stoppers: Vec::new(),
            flags: Arc::clone(&flags),
            notes,
            sender: sender.clone(),
            threads: Vec::new(),
        };
        for core in 0..shared.program.cores {
            let (ready, built) = channel();
            let (shared, to) = (Arc::clone(&shared), sender.clone());
            let thread = std::thread::Builder::new()
                .name(format!("longshore-cached-{core}"))
                .spawn(move || {
                    let mut report = Report {
                        core,
                        to,
                        said: false,
                    };
                    let ended = shard::run::<B>(core, &shared, &ready);
                    report.said = true;
                    drop(report.to.send(Note::Ended(core, ended)));
                })
                .map_err(|e| format!("core {core}'s thread: {e}"))?;
            node.threads.push(thread);
            match built.recv() {
                Ok(Ok(stopper)) => node.stoppers.push(stopper),
                Ok(Err(why)) => {
                    node.stop();
                    return Err(format!("core {core}: {why}"));
                }
                Err(_) => {
                    node.stop();
                    return Err(format!("core {core}: its thread ended"));
                }
            }
        }
        let (shared, to) = (Arc::clone(&shared), sender);
        let thread = std::thread::Builder::new()
            .name("longshore-cached-cluster".to_string())
            .spawn(move || {
                let own = (shared.own, Arc::clone(&shared.membership));
                if let Err(why) =
                    refresh::run::<B>(&shared.program, &shared.nameservers, own, &flags)
                {
                    drop(to.send(Note::Refresher(why)));
                }
            })
            .map_err(|e| format!("the cluster's thread: {e}"))?;
        node.threads.push(thread);
        Ok(node)
    }

    /// Where a signal is told, from another thread.
    #[must_use]
    pub fn sender(&self) -> Sender<Note> {
        self.sender.clone()
    }

    /// The next thing the node tells, waiting at most `wait`.
    pub fn next(&self, wait: Duration) -> Option<Note> {
        self.notes.recv_timeout(wait).ok()
    }

    /// Announce the node as leaving: the other nodes move its keys away
    /// at their next round, and its own shards relay them there.
    pub fn leave(&self) {
        self.flags.leaving.store(true, Ordering::Release);
    }

    /// How long a leaving node waits before it stops.
    #[must_use]
    pub fn leave_wait(&self) -> Duration {
        Duration::from_nanos(self.shared.program.leave_ns)
    }

    /// Tell every shard to stop, and the cluster's thread to end.
    pub fn stop(&self) {
        for stopper in &self.stoppers {
            let _: bool = stopper.stop();
        }
        self.flags.stop.store(true, Ordering::Release);
    }

    /// The map of the cluster the node holds now.
    #[must_use]
    #[cfg(test)]
    pub fn shards(&self) -> Shards {
        self.shared
            .membership
            .since(u64::MAX)
            .map_or_else(Shards::new, |(_, map)| map)
    }

    /// How many shards the node has.
    #[must_use]
    pub fn cores(&self) -> u16 {
        self.shared.program.cores
    }

    /// Wait for every thread to end.
    pub fn join(self) {
        for thread in self.threads {
            // A thread that panicked said so when it ended.
            drop(thread.join());
        }
    }
}
