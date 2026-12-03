// Copyright 2026 Carver Automation Corporation.
//
// Licensed under the Apache License, Version 2.0 (the "License").
// SPDX-License-Identifier: Apache-2.0

//! The self-check `longshore-bench`'s `cache_uring` runs on a real kernel
//! (`longshore_s3_cache::check`), here on the simulator and on this
//! machine's portable backend, so that the check itself is known to pass
//! where the cache does.

use longshore_common::sim::{DiskConfig, Faults, SimIo};
use longshore_s3_cache::check;

/// A simulator for `limits`, with a disk for the tier's file.
fn sim(limits: longshore_common::io::Limits) -> SimIo {
    let mut io = SimIo::new(limits, 7, Faults::NONE);
    io.setup_disk(
        DiskConfig::BASE
            .with_max_files(4)
            .with_max_dirs(2)
            .with_max_bytes_per_file(4 << 20)
            .with_max_name_len(256)
            .with_sector_size(4096),
    );
    io
}

#[test]
fn the_self_check_passes_on_the_simulator() {
    let ran = check::run_all(&mut sim, "/");
    assert!(ran.disk(), "the simulated disk takes the tier's file");
}

#[cfg(any(target_os = "linux", target_os = "macos"))]
#[test]
fn the_self_check_passes_on_the_portable_backend() {
    use longshore_common::io::posix::PosixIo;
    let dir = std::env::temp_dir().join(format!("longshore-cache-check-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    let root = format!("{}/", dir.display());
    let ran = check::run_all(&mut |l| PosixIo::new(l).unwrap(), &root);
    let _: Option<()> = std::fs::remove_dir_all(&dir).ok();
    // A temporary directory may be on a file system without direct I/O,
    // where the disk tier's check is left out; the others ran.
    let _: bool = ran.disk();
}
