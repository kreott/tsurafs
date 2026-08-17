use alloc::vec::Vec;

use crate::{
    bitmap, disk, superblock::{BLOCK_SIZE, Superblock}, types::{BlockDevice, InodeType, TsuraError},
};

#[repr(C, packed)]
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Inode {
    pub size: u64,
    pub permissions: u16,
    pub direct_ptr: [u64; 12],
    pub indirect_ptr: u64,
    pub parent_inode: u64,
    pub created_at: u64,
    pub last_modified: u64,
    pub inode_type: InodeType,
    pub tag_slots: [u16; 16],
}

impl Inode {
    pub fn to_bytes(&self) -> &[u8] {
        unsafe { alloc::slice::from_raw_parts(self as *const Inode as *const u8, size_of::<Inode>()) }
    }

    /// Reads all active tag_ids in `Inode.tag_slots`.
    pub fn read_tag_slots(&self) -> Vec<u16> {
        let mut tag_ids = Vec::new();

        for tag_id in self.tag_slots {
            if tag_id == 0 {
                continue;
            }

            tag_ids.push(tag_id);
        }

        tag_ids
    }
}

/// Finds the location of an inode on the disk.
///
/// Returns (absolute_block, byte_offset)
fn inode_location(inode_num: u64, sb: &Superblock) -> (u64, usize) {
    let inodes_per_block = BLOCK_SIZE / size_of::<Inode>() as u64; // 5 inodes per block, used to pad for alignment

    let block_offset = inode_num / inodes_per_block;
    let index_in_block = inode_num % inodes_per_block;

    let byte_offset = (index_in_block * size_of::<Inode>() as u64) as usize;
    let absolute_block = sb.inode_table_start + block_offset;

    (absolute_block, byte_offset as usize)
}

/// Reads a single inode off the disk.
pub fn read_inode<D: BlockDevice>(inode_num: u64, device: &mut D, sb: &Superblock) -> Result<Inode, TsuraError> {
    let (absolute_block, byte_offset) = inode_location(inode_num, sb);
    let block_bytes = disk::read_block(absolute_block, device)?;

    let inode_bytes = &block_bytes[byte_offset..byte_offset + size_of::<Inode>()];
    let inode = unsafe { core::ptr::read_unaligned(inode_bytes.as_ptr() as *const Inode) };

    Ok(inode)
}

/// Writes a single inode to the disk.
pub fn write_inode<D: BlockDevice>(
    inode_num: u64,
    inode: Inode,
    device: &mut D,
    sb: &Superblock,
) -> Result<(), TsuraError> {
    let (absolute_block, byte_offset) = inode_location(inode_num, sb);
    let mut block_bytes = disk::read_block(absolute_block, device)?;

    let inode_bytes = inode.to_bytes();

    block_bytes[byte_offset..byte_offset + inode_bytes.len()].copy_from_slice(inode_bytes);
    disk::write_block(absolute_block, &block_bytes, device)?;

    Ok(())
}

/// Loops through every inode_number and returns the first inode
/// marked unused. **Does NOT mark it as used**.
pub fn find_free_inode<D: BlockDevice>(device: &mut D, sb: &Superblock) -> Result<u64, TsuraError> {
    for inode_num in 1..sb.inode_count {
        let inode = read_inode(inode_num, device, sb)?;

        if inode.inode_type == InodeType::Unused {
            return Ok(inode_num);
        }
    }

    Err(TsuraError::NoFreeInodes)
}

/// Frees an inode's data blocks.
pub fn free_inode_blocks<D: BlockDevice>(
    inode: &Inode,
    bitmap: &mut [u8],
    device: &mut D,
) -> Result<(), TsuraError> {
    // direct ptr blocks
    for block_ptr in inode.direct_ptr {
        if block_ptr == 0 {
            break;
        }

        bitmap::set_block_free(bitmap, block_ptr);
    }

    // indirect ptr blocks
    if inode.indirect_ptr != 0 {
        let ptr_block = disk::read_ptr_block(inode.indirect_ptr, device)?;

        for block_ptr in ptr_block {
            if block_ptr == 0 {
                continue;
            }

            bitmap::set_block_free(bitmap, block_ptr);
        }

        bitmap::set_block_free(bitmap, inode.indirect_ptr);
    }

    Ok(())
}

pub fn free_inode<D: BlockDevice>(
    inode_num: u64,
    bitmap: &mut [u8],
    device: &mut D,
    sb: &Superblock,
) -> Result<(), TsuraError> {
    let mut inode = read_inode(inode_num, device, sb)?;
    free_inode_blocks(&inode, bitmap, device)?;

    inode.inode_type = InodeType::Unused;
    write_inode(inode_num, inode, device, sb)?;

    Ok(())
}

// TODO: add tests