//! Darwin executable preflight. The native loader validates the selected image at spawn.

use std::fs::File;
use std::io;
use std::os::unix::fs::FileExt;

// mach-o/loader.h and mach/machine.h
const MH_MAGIC_64: u32 = 0xfeed_facf;
const MH_EXECUTE: u32 = 2;
const HEADER_SIZE: u64 = 32;
#[cfg(target_arch = "aarch64")]
const HOST_CPU: u32 = 0x0100_000c;
#[cfg(target_arch = "x86_64")]
const HOST_CPU: u32 = 0x0100_0007;

// mach-o/fat.h. Darwin's exec image activator reads the table from its first page.
const FAT_MAGIC: u32 = 0xcafe_babe;
const FAT_HEADER_SIZE: u64 = 8;
const FAT_ARCH_SIZE: usize = 20;
const MAX_FAT_TABLE_END: u64 = 16 * 1024;

pub(super) fn is_executable(file: &File, magic: [u8; 4]) -> io::Result<bool> {
    let len = file.metadata()?.len();
    if u32::from_le_bytes(magic) == MH_MAGIC_64 {
        return executable_slice(file, 0, len);
    }
    if u32::from_be_bytes(magic) != FAT_MAGIC || len < FAT_HEADER_SIZE {
        return Ok(false);
    }

    let mut count = [0; 4];
    file.read_exact_at(&mut count, 4)?;
    let table_size = u64::from(u32::from_be_bytes(count)) * FAT_ARCH_SIZE as u64;
    let table_end = FAT_HEADER_SIZE + table_size;
    if table_end > len || table_end > MAX_FAT_TABLE_END {
        return Ok(false);
    }
    let mut table = vec![0; table_size as usize];
    file.read_exact_at(&mut table, FAT_HEADER_SIZE)?;

    let mut compatible = false;
    for entry in table.chunks_exact(FAT_ARCH_SIZE) {
        let word = |start| u32::from_be_bytes(entry[start..start + 4].try_into().unwrap());
        let offset = u64::from(word(8));
        let size = u64::from(word(12));
        if offset < table_end || offset + size > len {
            return Ok(false);
        }
        if word(0) == HOST_CPU && executable_slice(file, offset, size)? {
            compatible = true;
        }
    }
    Ok(compatible)
}

fn executable_slice(file: &File, offset: u64, size: u64) -> io::Result<bool> {
    if size < HEADER_SIZE {
        return Ok(false);
    }
    let mut header = [0; HEADER_SIZE as usize];
    file.read_exact_at(&mut header, offset)?;
    let word = |start| u32::from_le_bytes(header[start..start + 4].try_into().unwrap());
    let command_count = u64::from(word(16));
    let command_bytes = u64::from(word(20));
    Ok(word(0) == MH_MAGIC_64
        && word(4) == HOST_CPU
        && word(12) == MH_EXECUTE
        && command_count != 0
        && command_count * 8 <= command_bytes
        && command_bytes <= size - HEADER_SIZE)
}
