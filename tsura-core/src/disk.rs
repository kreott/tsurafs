use crate::inode::Inode;
use crate::superblock::{BLOCK_SIZE, Superblock};
use crate::types::{BlockDevice, TsuraError};
use crate::{bitmap, disk};

/// Reads a single block from disk.
pub fn read_block<D: BlockDevice>(block_num: u64, device: &mut D) -> Result<[u8; BLOCK_SIZE as usize], TsuraError> {
    device.read_block(block_num)
}

/// Writes a single block to disk.
pub fn write_block<D: BlockDevice>(block_num: u64, value: &[u8; BLOCK_SIZE as usize], device: &mut D) -> Result<(), TsuraError> {
    device.write_block(block_num, value)
}

/// Allocates a new zeroed block.
pub fn allocate_zeroed_block<D: BlockDevice>(bitmap: &mut [u8], device: &mut D, sb: &Superblock) -> Result<u64, TsuraError> {
    let new_block_num = bitmap::find_free_block(bitmap, sb)?;
    bitmap::set_block_used(bitmap, new_block_num);

    // zero out block
    let zero = [0u8; 1024];
    device.write_block(new_block_num, &zero)?;

    Ok(new_block_num)
}

/// Reads a single pointer block from disk.
///
/// A pointer block is the block that `Inode.indirect_ptr` points towards.
/// That block is filled with direct pointers to data blocks.
pub fn read_ptr_block<D: BlockDevice>(block_num: u64, device: &mut D) -> Result<[u64; 128], TsuraError> {
    let mut pointers = [0u64; 128];
    let mut byte_offset = 0;
    let mut ptr_index = 0;

    let block_data = device.read_block(block_num)?;

    while byte_offset < block_data.len() {
        let ptr_bytes = block_data[byte_offset..byte_offset + 8].try_into().unwrap();
        let ptr_number = u64::from_le_bytes(ptr_bytes);

        pointers[ptr_index] = ptr_number;

        ptr_index += 1;
        byte_offset += 8;
    }

    Ok(pointers)
}

/// Writes a single pointer block to disk.
///
/// A pointer block is the block that `Inode.indirect_ptr` points towards.
/// That block is filled with direct pointers to data blocks.
pub fn write_ptr_block<D: BlockDevice>(
    block_num: u64,
    ptr_block: &[u64; 128],
    device: &mut D,
) -> Result<(), TsuraError> {
    let mut byte_offset = 0;

    let mut block_data = device.read_block(block_num)?;

    for ptr in ptr_block {
        let ptr_bytes = ptr.to_le_bytes();
        block_data[byte_offset..byte_offset + 8].copy_from_slice(&ptr_bytes);
        byte_offset += 8;
    }

    device.write_block(block_num, &block_data)?;

    Ok(())
}

/// Allocates a new zeroed pointer block.
pub fn allocate_zeroed_ptr_block<D: BlockDevice>(
    bitmap: &mut [u8],
    device: &mut D,
    sb: &Superblock,
) -> Result<u64, TsuraError> {
    let new_block_num = bitmap::find_free_block(bitmap, sb)?;
    bitmap::set_block_used(bitmap, new_block_num);

    // zero out pointer block
    let zero = [0u64; 128];
    disk::write_ptr_block(new_block_num, &zero, device)?;

    Ok(new_block_num)
}

pub fn get_block(
    block_index: usize,
    inode: &Inode,
    ptr_block: &[u64; 128],
) -> Result<u64, TsuraError> {
    // read direct pointer
    if block_index < 12 {
        // this slot should be allocated since we're reading data within inode.size
        if inode.direct_ptr[block_index] == 0 {
            return Err(TsuraError::CorruptedFile);
        }

        return Ok(inode.direct_ptr[block_index]);
    }

    // out of bounds
    let slot = block_index - 12;
    if slot >= ptr_block.len() {
        return Err(TsuraError::FileTooLarge);
    }

    // this slot should be allocated since we're reading data within inode.size
    if ptr_block[slot] == 0 {
        return Err(TsuraError::CorruptedFile);
    }

    // indirect pointer
    return Ok(ptr_block[slot]);
}

/// Resolves the block number for a given block index within a file,
/// allocating a new data block when one doesn't exist.
///
/// Only performs changes in memory, except for newly allocated blocks,
/// and the caller is responsible for writing the changes back to disk
/// after all calls are done (e.g. after a write loop).
pub fn resolve_block<D: BlockDevice>(
    block_index: u64,
    inode: &mut Inode,
    ptr_block: &mut [u64; 128],
    bitmap: &mut [u8],
    device: &mut D,
    sb: &Superblock,
) -> Result<u64, TsuraError> {
    if block_index < 12 {
        // direct allocation, else no allocation needed
        if inode.direct_ptr[block_index as usize] == 0 {
            let new_block = allocate_zeroed_block(bitmap, device, sb)?;
            inode.direct_ptr[block_index as usize] = new_block;
        }
        return Ok(inode.direct_ptr[block_index as usize]);
    }

    // out of bounds
    let slot = block_index - 12;
    if slot >= 128 {
        return Err(TsuraError::FileTooLarge);
    }

    // allocate new pointer table
    if inode.indirect_ptr == 0 {
        inode.indirect_ptr = allocate_zeroed_ptr_block(bitmap, device, sb)?;
    }

    // allocate new block in pointer table
    if ptr_block[slot as usize] == 0 {
        let new_block = allocate_zeroed_block(bitmap, device, sb)?;
        ptr_block[slot as usize] = new_block;
        write_ptr_block(inode.indirect_ptr, &ptr_block, device)?;
    }

    Ok(ptr_block[slot as usize])
}

// disk tests //

#[cfg(feature = "std")]
#[cfg(test)]
mod tests {
    use tempfile::NamedTempFile;
    use alloc::boxed::Box;
    use crate::{Filesystem, disk, superblock::BLOCK_SIZE, types::SystemClock};

    #[test]
    fn assert_read_write() {
        let tmp = NamedTempFile::new().unwrap();
        let path = tmp.path().to_str().unwrap();
        let file = std::fs::OpenOptions::new()
            .read(true)
            .write(true)
            .open(path)
            .unwrap();

        file.set_len(BLOCK_SIZE * 67).unwrap();
        let clock = Box::new(SystemClock);
        let mut fs = Filesystem::new(file, clock).unwrap();

        let data: [u8; BLOCK_SIZE as usize] = vec![1, 2, 3, 4, 5, 6, 7, 8].repeat(128).try_into().unwrap();
        
        disk::write_block(20, &data, &mut fs.device).unwrap();
        let block = disk::read_block(20, &mut fs.device).unwrap();

        assert_eq!(data, block)
    }

    #[test]
    fn assert_ptr_block_read_write() {
        let tmp = NamedTempFile::new().unwrap();
        let path = tmp.path().to_str().unwrap();
        let file = std::fs::OpenOptions::new()
            .read(true)
            .write(true)
            .open(path)
            .unwrap();

        file.set_len(BLOCK_SIZE * 67).unwrap();
        let clock = Box::new(SystemClock);
        let mut fs = Filesystem::new(file, clock).unwrap();

        let data: [u64; 128] = std::array::from_fn(|i| i as u64);

        disk::write_ptr_block(20, &data, &mut fs.device).unwrap();
        let ptr_block = disk::read_ptr_block(20, &mut fs.device).unwrap();

        assert_eq!(data, ptr_block)
    }

    #[test]
    fn write_block_out_of_bounds_grows_file() {
        let tmp = NamedTempFile::new().unwrap();
        let path = tmp.path().to_str().unwrap();
        let file = std::fs::OpenOptions::new()
            .read(true)
            .write(true)
            .open(path)
            .unwrap();

        file.set_len(BLOCK_SIZE * 67).unwrap();
        let mut fs = Filesystem::open_image(path).unwrap();

        let original_len = std::fs::metadata(path).unwrap().len();

        let data = [42u8; BLOCK_SIZE as usize];
        disk::write_block(1000, &data, &mut fs.device).unwrap();

        let new_len = std::fs::metadata(path).unwrap().len();
        assert!(new_len > original_len);
    }
}