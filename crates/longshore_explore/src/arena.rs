// Copyright 2026 Carver Automation Corporation.
//
// Licensed under the Apache License, Version 2.0 (the "License").
// SPDX-License-Identifier: Apache-2.0

//! The allocator the snapshot explorer keeps a world in.
//!
//! A world allocates what it needs when it is built, and nothing on the
//! data path after: first principle 2. So all of it can live in one region
//! of memory, and a copy of that region is the whole world, to put back
//! later in the same place, where every pointer in it still points. An
//! exploration binary installs [`Arena`] as its global allocator; while a
//! thread has its arena turned on ([`on`]), what that thread allocates comes
//! from its own region, one allocation after another, and is never freed
//! there: putting a copy back puts back where the next allocation starts,
//! which is kept in the region's first word. Everything else goes to the
//! allocator it wraps: the system's, or the allocation guard of a binary
//! whose other runs are sealed against allocating.

use core::cell::Cell;
use core::ffi::c_void;
use core::sync::atomic::{AtomicUsize, Ordering};
use std::alloc::{GlobalAlloc, Layout};

extern "C" {
    fn mmap(addr: *mut c_void, len: usize, prot: i32, flags: i32, fd: i32, off: i64)
        -> *mut c_void;
}

const PROT_READ_WRITE: i32 = 0x1 | 0x2;
const MAP_PRIVATE: i32 = 0x2;
#[cfg(target_os = "linux")]
const MAP_ANONYMOUS: i32 = 0x20 | 0x4000; // with MAP_NORESERVE
#[cfg(not(target_os = "linux"))]
const MAP_ANONYMOUS: i32 = 0x1000;

/// The address space a thread's arena takes; pages are used as touched.
const RESERVE: usize = 1 << 32;
/// Where allocations start: past the word that says where the next one
/// does.
const START: usize = 64;

thread_local! {
    static ON: Cell<bool> = const { Cell::new(false) };
    static REGION: Cell<usize> = const { Cell::new(0) };
}

/// The global allocator of an exploration binary that the snapshot
/// explorer can run in, around the allocator `A` that serves everything
/// outside a thread's arena.
pub struct Arena<A>(A);

impl<A> Arena<A> {
    /// The arena around `inner`, which serves everything outside a
    /// thread's arena; `const`, for a `#[global_allocator]` static.
    pub const fn new(inner: A) -> Arena<A> {
        Arena(inner)
    }
}

/// Whether this binary allocates through [`Arena`]: set by its first
/// allocation of all.
static INSTALLED: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);

/// The most threads whose regions are told apart from the system's
/// memory: one an exploration ran on each.
const REGIONS_MAX: usize = 1024;

/// Every thread's region, so that what one thread allocated in its arena is
/// known as the arena's wherever it is freed: a panic hook set during a
/// step is dropped by the main thread at exit, for one.
static REGIONS: [AtomicUsize; REGIONS_MAX] = [const { AtomicUsize::new(0) }; REGIONS_MAX];
static REGION_COUNT: AtomicUsize = AtomicUsize::new(0);
/// Below and above every region: most memory is outside both at once.
static LOWEST: AtomicUsize = AtomicUsize::new(usize::MAX);
static HIGHEST: AtomicUsize = AtomicUsize::new(0);

/// This thread's region, mapped when first asked for.
fn region() -> *mut u8 {
    let at = REGION.with(Cell::get);
    if at != 0 {
        return at as *mut u8;
    }
    // SAFETY: an anonymous private mapping, zeroed by the kernel; never
    // unmapped, as the thread may keep a world in it until it ends.
    let base = unsafe {
        mmap(
            core::ptr::null_mut(),
            RESERVE,
            PROT_READ_WRITE,
            MAP_PRIVATE | MAP_ANONYMOUS,
            -1,
            0,
        )
    };
    assert!(base as isize != -1, "mapping the explorer's arena failed");
    let base = base as *mut u8;
    // SAFETY: the region's first word, inside the mapping.
    unsafe { (base as *mut usize).write(START) };
    REGION.with(|r| r.set(base as usize));
    let i = REGION_COUNT.fetch_add(1, Ordering::AcqRel);
    assert!(
        i < REGIONS_MAX,
        "more explorer arenas than threads told apart"
    );
    REGIONS[i].store(base as usize, Ordering::Release);
    let _: usize = LOWEST.fetch_min(base as usize, Ordering::AcqRel);
    let _: usize = HIGHEST.fetch_max(base as usize + RESERVE, Ordering::AcqRel);
    base
}

/// Whether `ptr` is inside any thread's region: memory the arena gave,
/// which is never freed.
fn ours(ptr: *mut u8) -> bool {
    let at = ptr as usize;
    if at < LOWEST.load(Ordering::Acquire) || at >= HIGHEST.load(Ordering::Acquire) {
        return false;
    }
    let count = REGION_COUNT.load(Ordering::Acquire).min(REGIONS_MAX);
    REGIONS[..count].iter().any(|r| {
        let base = r.load(Ordering::Acquire);
        base != 0 && at >= base && at < base + RESERVE
    })
}

fn on_now() -> bool {
    ON.try_with(Cell::get).unwrap_or(false)
}

// SAFETY: every allocation is either the system allocator's or a fresh,
// aligned run of this thread's region that is never handed out twice until
// the region is put back to an earlier copy, which only the explorer does,
// with the world that held it.
unsafe impl<A: GlobalAlloc> GlobalAlloc for Arena<A> {
    unsafe fn alloc(&self, layout: Layout) -> *mut u8 {
        INSTALLED.store(true, std::sync::atomic::Ordering::Relaxed);
        if !on_now() {
            return self.0.alloc(layout);
        }
        let base = region();
        let top = (base as *mut usize).read();
        let at = (top + layout.align() - 1) & !(layout.align() - 1);
        let end = at + layout.size();
        if end > RESERVE {
            return core::ptr::null_mut();
        }
        (base as *mut usize).write(end);
        base.add(at)
    }

    unsafe fn dealloc(&self, ptr: *mut u8, layout: Layout) {
        if !ours(ptr) {
            self.0.dealloc(ptr, layout);
        }
    }

    unsafe fn realloc(&self, ptr: *mut u8, layout: Layout, new_size: usize) -> *mut u8 {
        if !ours(ptr) && !on_now() {
            return self.0.realloc(ptr, layout, new_size);
        }
        let new = self.alloc(Layout::from_size_align_unchecked(new_size, layout.align()));
        if !new.is_null() {
            core::ptr::copy_nonoverlapping(ptr, new, layout.size().min(new_size));
            self.dealloc(ptr, layout);
        }
        new
    }
}

/// Whether this binary's global allocator is [`Arena`].
pub fn installed() -> bool {
    drop(Box::new(0u8));
    INSTALLED.load(std::sync::atomic::Ordering::Relaxed)
}

/// Puts the thread's arena back as it was, even when a panic unwinds.
struct Was(bool);

impl Drop for Was {
    fn drop(&mut self) {
        ON.with(|o| o.set(self.0));
    }
}

/// Run `f` with this thread's allocations in its arena.
pub fn on<R>(f: impl FnOnce() -> R) -> R {
    let _was = Was(ON.with(|o| o.replace(true)));
    f()
}

/// Run `f` with this thread's allocations outside its arena, as the
/// explorer's own bookkeeping must be, even inside a step of the world.
pub fn off<R>(f: impl FnOnce() -> R) -> R {
    let _was = Was(ON.with(|o| o.replace(false)));
    f()
}

/// Empty this thread's arena, for a new world.
pub fn reset() {
    // SAFETY: the region's first word.
    unsafe { (region() as *mut usize).write(START) };
}

/// The bytes of this thread's arena in use: the whole world.
fn used() -> (*mut u8, usize) {
    let base = region();
    // SAFETY: the region's first word.
    (base, unsafe { (base as *mut usize).read() })
}

/// Copy the world into `into`, which keeps its room between copies.
pub fn save(into: &mut Vec<u8>) {
    let (base, len) = used();
    into.clear();
    // SAFETY: the arena's bytes in use, which nothing writes while this
    // copies, on the thread that owns them.
    into.extend_from_slice(unsafe { core::slice::from_raw_parts(base, len) });
}

/// Put the world `from` back, where it was: every pointer in it is valid
/// again, and the next allocation starts where it did then.
pub fn restore(from: &[u8]) {
    let base = region();
    // SAFETY: back into the region it was copied from, which is as large.
    unsafe { core::ptr::copy_nonoverlapping(from.as_ptr(), base, from.len()) };
}
