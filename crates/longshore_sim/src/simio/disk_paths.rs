// Copyright 2026 Carver Automation Corporation.
//
// Licensed under the Apache License, Version 2.0 (the "License").
// SPDX-License-Identifier: Apache-2.0

//! Path normalization, inode/name allocation, `open`, and `close` for [`SimDisk`].

use super::dirs::DirChangeKind;
use super::log::LogKind;
use super::{SimDisk, SimInode, SimName, SimOpenFile};
use longshore_common::io::posix::errno::linux::{
    EBADF, EEXIST, EINVAL, EISDIR, ENAMETOOLONG, ENOENT, ENOSPC, ENOTDIR,
};
use longshore_common::io::{FileSlot, OpenFlags};

pub(super) fn base_range(path: &[u8]) -> core::ops::Range<usize> {
    let pos = path.iter().rposition(|&b| b == b'/').unwrap_or(0);
    pos + 1..path.len()
}

impl SimDisk {
    pub(super) fn normalize_into(raw: &[u8], dst: &mut [u8]) -> Result<usize, i32> {
        let trimmed = raw.strip_suffix(&[0]).unwrap_or(raw);
        if trimmed.is_empty() || dst.is_empty() {
            return Err(-EINVAL);
        }
        // A relative path is the root's, the one working directory; `.`
        // names the directory it is in, as it does on any POSIX system.
        dst[0] = b'/';
        let mut out = 1usize;
        let parts = trimmed.split(|b| *b == b'/');
        for part in parts.filter(|part| !part.is_empty() && *part != b".") {
            let sep = usize::from(out > 1);
            if out + sep + part.len() > dst.len() {
                return Err(-ENAMETOOLONG);
            }
            if sep == 1 {
                dst[out] = b'/';
            }
            dst[out + sep..out + sep + part.len()].copy_from_slice(part);
            out += sep + part.len();
        }
        Ok(out)
    }

    pub(super) fn name_slice(&self, i: usize) -> &[u8] {
        let base = i * self.max_name_len;
        &self.name_bytes[base..base + self.names[i].len as usize]
    }

    pub(super) fn find_name(&self, path: &[u8]) -> Option<usize> {
        (0..self.names.len()).find(|&i| self.names[i].used && self.name_slice(i) == path)
    }

    pub(super) fn check_parent(&self, path: &[u8]) -> Result<u32, i32> {
        let parent = match path.iter().rposition(|&b| b == b'/') {
            Some(0) | None => b"/" as &[u8],
            Some(pos) => &path[..pos],
        };
        let pi = self.find_name(parent).ok_or(-ENOENT)?;
        let parent_ii = self.names[pi].inode;
        if !self.inodes[parent_ii as usize].is_dir {
            return Err(-ENOTDIR);
        }
        Ok(parent_ii)
    }

    pub(super) fn alloc_file_inode(&mut self) -> Result<usize, i32> {
        let di = self.data_used.iter().position(|&u| !u).ok_or(-ENOSPC)?;
        let ii = self.inodes.iter().position(|i| !i.used).ok_or(-ENOSPC)?;
        self.data_used[di] = true;
        let d_off = di * self.max_bytes_per_file;
        self.durable_data[d_off..d_off + self.max_bytes_per_file].fill(0);
        self.stale(di);
        self.clear_poisoned_inode(di);
        let ino = self.next_ino;
        self.next_ino += 1;
        self.inodes[ii] = SimInode {
            used: true,
            is_dir: false,
            data_idx: di as u32,
            durable_size: 0,
            live_links: 1,
            durable_links: 0,
            opens: 0,
            dir_log_refs: 0,
            ino,
        };
        Ok(ii)
    }

    pub(super) fn alloc_dir_inode(&mut self) -> Result<usize, i32> {
        let ii = self.inodes.iter().position(|i| !i.used).ok_or(-ENOSPC)?;
        let ino = self.next_ino;
        self.next_ino += 1;
        self.inodes[ii] = SimInode {
            used: true,
            is_dir: true,
            data_idx: 0,
            durable_size: 0,
            live_links: 1,
            durable_links: 0,
            opens: 0,
            dir_log_refs: 0,
            ino,
        };
        Ok(ii)
    }

    pub(super) fn free_inode_if_dead(&mut self, ii: usize) {
        let ino = &mut self.inodes[ii];
        if ino.used
            && ino.live_links == 0
            && ino.durable_links == 0
            && ino.opens == 0
            && ino.dir_log_refs == 0
        {
            let ino_num = ino.ino;
            let is_dir = ino.is_dir;
            let di = ino.data_idx as usize;
            if !is_dir {
                self.data_used[di] = false;
            }
            *ino = SimInode::EMPTY;
            if !is_dir {
                self.clear_poisoned_inode(di);
            }
            self.purge_inode_log(ii);
            self.clear_read_errors_for_inode(ino_num);
        }
    }

    pub(super) fn open(&mut self, slot: FileSlot, raw_path: &[u8], flags: OpenFlags) -> i32 {
        let len = match Self::normalize_into(raw_path, &mut self.scratch_a) {
            Ok(n) => n,
            Err(e) => return e,
        };
        if let Some(ni) = self.find_name(&self.scratch_a[..len]) {
            return self.open_existing(slot, ni, flags);
        }
        if !flags.create() || flags.directory() {
            return -ENOENT;
        }
        let parent_ii = match self.check_parent(&self.scratch_a[..len]) {
            Ok(p) => p,
            Err(e) => return e,
        };
        let ii = match self.alloc_file_inode() {
            Ok(i) => i,
            Err(e) => return e,
        };
        let ni = match self.names.iter().position(|n| !n.used) {
            Some(i) => i,
            None => {
                self.inodes[ii].live_links = 0;
                self.free_inode_if_dead(ii);
                return -ENOSPC;
            }
        };
        let base = ni * self.max_name_len;
        self.name_bytes[base..base + len].copy_from_slice(&self.scratch_a[..len]);
        self.names[ni] = SimName {
            used: true,
            len: len as u16,
            inode: ii as u32,
        };
        self.inodes[ii].opens += 1;
        self.open_slots[slot.get() as usize] = Some(SimOpenFile {
            inode: ii as u32,
            flags,
        });
        let a_range = base_range(&self.scratch_a[..len]);
        let name_len = a_range.len();
        self.record_dir_change(
            DirChangeKind::Create {
                parent: parent_ii,
                child: ii as u32,
                name_len: name_len as u16,
            },
            a_range,
            0..0,
        );
        0
    }

    /// Opens the file or directory that name `ni` already names.
    fn open_existing(&mut self, slot: FileSlot, ni: usize, flags: OpenFlags) -> i32 {
        if flags.create() && flags.exclusive() {
            return -EEXIST;
        }
        let ii = self.names[ni].inode as usize;
        if self.inodes[ii].is_dir {
            if flags.write() || flags.empty() || flags.create() {
                return -EISDIR;
            }
        } else {
            if flags.directory() {
                return -ENOTDIR;
            }
            if flags.empty() {
                self.push_log_entry(ii, LogKind::Truncate, &[]);
            }
        }
        self.inodes[ii].opens += 1;
        self.open_slots[slot.get() as usize] = Some(SimOpenFile {
            inode: ii as u32,
            flags,
        });
        0
    }

    pub(super) fn close(&mut self, slot: FileSlot) -> i32 {
        let Some(entry) = self
            .open_slots
            .get_mut(slot.get() as usize)
            .and_then(Option::take)
        else {
            return -EBADF;
        };
        let ii = entry.inode as usize;
        self.inodes[ii].opens = self.inodes[ii].opens.saturating_sub(1);
        self.free_inode_if_dead(ii);
        0
    }

    pub(super) fn undo_open_handle(&mut self, slot: FileSlot) {
        if let Some(entry) = self
            .open_slots
            .get_mut(slot.get() as usize)
            .and_then(Option::take)
        {
            let ii = entry.inode as usize;
            self.inodes[ii].opens = self.inodes[ii].opens.saturating_sub(1);
            self.free_inode_if_dead(ii);
        }
    }
}
