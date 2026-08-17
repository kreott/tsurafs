use alloc::vec::Vec;

use crate::{
    disk, superblock::{BLOCK_SIZE, Superblock}, types::{BlockDevice, TsuraError},
};

/// Loops over all blocks (except the superblock) and returns the first
/// block marked `free`. **Does NOT mark it as used**.
pub fn find_free_block(bitmap: &[u8], sb: &Superblock) -> Result<u64, TsuraError> {
    for block in sb.data_region_start..sb.total_blocks {
        let byte_index = block / 8;
        let bit_index = block % 8;
        let mask = 1u8 << bit_index;

        let free = bitmap[byte_index as usize] & mask == 0;
        if free {
            return Ok(block);
        }
    }

    Err(TsuraError::NoFreeBlocks)
}

/// Marks a block in the bitmap as used.
pub fn set_block_used(bitmap: &mut [u8], block_num: u64) {
    let byte_index = block_num / 8;
    let bit_index = block_num % 8;
    let mask = 1u8 << bit_index;

    bitmap[byte_index as usize] |= mask;
}

/// Marks a block in the bitmap as free.
pub fn set_block_free(bitmap: &mut [u8], block_num: u64) {
    let byte_index = block_num / 8;
    let bit_index = block_num % 8;
    let mask = 1u8 << bit_index;

    bitmap[byte_index as usize] &= !mask;
}

/// Reads the free space bitmap into a Vec<u8>.
pub fn read_bitmap<D: BlockDevice>(device: &mut D, sb: &Superblock) -> Result<Vec<u8>, TsuraError> {
    let bitmap_bytes = (sb.total_blocks + 8 - 1) / 8;
    let bitmap_blocks = (bitmap_bytes + BLOCK_SIZE - 1) / BLOCK_SIZE;

    let mut bitmap = Vec::new();
    for i in 0..bitmap_blocks {
        let block = disk::read_block(sb.bitmap_start + i, device)?;
        bitmap.extend_from_slice(&block);
    }

    Ok(bitmap)
}

/// Writes the free space bitmap onto the disk.
pub fn write_bitmap<D: BlockDevice>(bitmap: &[u8], device: &mut D, sb: &Superblock) -> Result<(), TsuraError> {
    let block_size = BLOCK_SIZE as usize;
    let bitmap_blocks = (bitmap.len() + block_size - 1) / block_size;

    for i in 0..bitmap_blocks {
        let start = i * block_size;
        let end = start + block_size;
        let end = end.min(bitmap.len());

        let mut block_data = [0u8; BLOCK_SIZE as usize];
        block_data[0..end - start].copy_from_slice(&bitmap[start..end]);

        disk::write_block(sb.bitmap_start + i as u64, &block_data, device)?;
    }

    Ok(())
}

// TODO: add tests