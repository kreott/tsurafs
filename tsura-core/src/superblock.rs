use crate::{disk, types::{BlockDevice, TsuraError}};

pub const BLOCK_SIZE: u64 = 1024;
pub const VERSION_MAJOR: u8 = 1;
pub const VERSION_MINOR: u8 = 1;

#[repr(C, packed)]
#[derive(Debug, Clone, Copy)]
pub struct Superblock {
    pub magic: [u8; 8],
    pub total_blocks: u64,
    pub inode_table_start: u64,
    pub bitmap_start: u64,
    pub tag_table_start: u64,
    pub data_region_start: u64,
    pub block_size: u32,
    pub inode_count: u64,
    pub version_major: u8,
    pub version_minor: u8,
}

impl Superblock {
    pub fn to_bytes(&self) -> &[u8] {
        unsafe {
            alloc::slice::from_raw_parts(
                self as *const Superblock as *const u8,
                size_of::<Superblock>(),
            )
        }
    }
}

/// Writes a superblock to block 0 of disk.
pub fn write_superblock<D: BlockDevice>(sb: &Superblock, device: &mut D) -> Result<(), TsuraError> {
    let sb_bytes = sb.to_bytes();
    let mut bytes = [0u8; BLOCK_SIZE as usize];

    bytes[0..sb_bytes.len()].copy_from_slice(sb_bytes);
    crate::disk::write_block(0, &bytes, device)?;

    Ok(())
}

/// Reads the superblock from block 0 of disk.
pub fn read_superblock<D: BlockDevice>(device: &mut D) -> Result<Superblock, TsuraError> {
    let sb_bytes = disk::read_block(0, device)?;
    let sb = unsafe { *(sb_bytes.as_ptr() as *const Superblock) };

    if sb.magic != *b"tsura:3c" {
        return Err(TsuraError::InvalidMagic);
    }

    Ok(sb)
}

// TODO: add tests