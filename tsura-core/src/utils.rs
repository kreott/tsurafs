use alloc::string::ToString;
use alloc::vec::Vec;

use crate::dirent::{self, DirEntry};
use crate::inode::{self, Inode};
use crate::superblock::{BLOCK_SIZE, Superblock};
use crate::types::{BlockDevice, InodeType, TsuraError, TsuraPermissions};
use crate::{bitmap, disk};

pub fn create_file<D: BlockDevice>(
    parent_inode_num: u64,
    name: &str,
    timestamp: u64,
    device: &mut D,
    sb: &Superblock,
) -> Result<u64, TsuraError> {
    let new_inode_num = inode::find_free_inode(device, sb)?;

    let new_inode = Inode {
        size: 0,
        permissions: TsuraPermissions::default_file().bits(),
        direct_ptr: [0u64; 12],
        indirect_ptr: 0,
        parent_inode: parent_inode_num,
        created_at: timestamp,
        last_modified: timestamp,
        inode_type: InodeType::File,
        tag_slots: [0u16; 16],
    };

    inode::write_inode(new_inode_num, new_inode, device, sb)?;

    let new_dirent = DirEntry {
        inode_number: new_inode_num,
        name: name.to_string(),
    };

    dirent::insert_dir_entry(parent_inode_num, &new_dirent, device, sb)?;

    Ok(new_inode_num)
}

/// Creates a new directory on the disk. Returns the directory's `inode_number`
pub fn create_dir<D: BlockDevice>(
    parent_inode_num: u64,
    name: &str,
    timestamp: u64,
    device: &mut D,
    sb: &Superblock,
) -> Result<u64, TsuraError> {
    let new_inode_num = inode::find_free_inode(device, sb)?;

    let direct_ptr = {
        let mut bitmap = bitmap::read_bitmap(device, sb)?;
        let block_num = bitmap::find_free_block(&bitmap, sb)?;

        bitmap::set_block_used(&mut bitmap, block_num);
        bitmap::write_bitmap(&bitmap, device, sb)?;

        // zero out the block to avoid random garbage data
        let buffer = [0u8; BLOCK_SIZE as usize];
        disk::write_block(block_num, &buffer, device)?;

        let mut direct_ptr = [0u64; 12];
        direct_ptr[0] = block_num;
        direct_ptr
    };

    let new_inode = Inode {
        size: 0,
        permissions: TsuraPermissions::default_dir().bits(),
        direct_ptr,
        indirect_ptr: 0,
        parent_inode: parent_inode_num,
        created_at: timestamp,
        last_modified: timestamp,
        inode_type: InodeType::Directory,
        tag_slots: [0u16; 16],
    };

    inode::write_inode(new_inode_num, new_inode, device, sb)?;

    let new_dirent = DirEntry {
        inode_number: new_inode_num,
        name: name.to_string(),
    };

    dirent::insert_dir_entry(parent_inode_num, &new_dirent, device, sb)?;

    Ok(new_inode_num)
}

pub fn readdir<D: BlockDevice>(
    inode_num: u64,
    device: &mut D,
    sb: &Superblock,
) -> Result<Vec<DirEntry>, TsuraError> {
    let inode = inode::read_inode(inode_num, device, sb)?;

    let mut entries = Vec::new();

    // first add . and .. entries
    let current = DirEntry {
        inode_number: inode_num,
        name: ".".to_string(),
    };

    let parent = DirEntry {
        inode_number: inode.parent_inode,
        name: "..".to_string(),
    };

    entries.push(current);
    entries.push(parent);

    // add entries from each block in direct_ptr
    for block_ptr in inode.direct_ptr {
        if block_ptr == 0 {
            break;
        }

        let block_data = disk::read_block(block_ptr, device)?;
        entries.extend(dirent::read_dir_entries(&block_data));
    }

    // if indirect_ptr is unused
    if inode.indirect_ptr == 0 {
        return Ok(entries);
    }

    // add entries from each block in indirect_ptr
    let pointer_block = disk::read_ptr_block(inode.indirect_ptr, device)?;
    for block_ptr in pointer_block {
        if block_ptr == 0 {
            break;
        }

        let block_data = disk::read_block(block_ptr, device)?;
        entries.extend(dirent::read_dir_entries(&block_data));
    }

    Ok(entries)
}

pub fn read_file<D: BlockDevice>(inode_num: u64, device: &mut D, sb: &Superblock) -> Result<Vec<u8>, TsuraError> {
    let mut inode = inode::read_inode(inode_num, device, sb)?;
    let mut result = Vec::new();

    let ptr_block = if inode.indirect_ptr == 0 {
        [0u64; 128]
    } else {
        disk::read_ptr_block(inode.indirect_ptr, device)?
    };

    let mut current_offset = 0;

    while current_offset < inode.size {
        let block_index = current_offset / BLOCK_SIZE;
        let byte_offset_in_block = (current_offset % BLOCK_SIZE) as usize;

        let block_num = disk::get_block(block_index as usize, &mut inode, &ptr_block)?;
        let block_data = disk::read_block(block_num, device)?;

        let bytes_available = BLOCK_SIZE - byte_offset_in_block as u64;
        let bytes_to_take = bytes_available.min(inode.size - current_offset);

        let range = byte_offset_in_block..byte_offset_in_block + bytes_to_take as usize;

        result.extend_from_slice(&block_data[range]);

        current_offset += bytes_to_take;
    }

    Ok(result)
}

pub fn write_file<D: BlockDevice>(
    inode_num: u64,
    data: &[u8],
    device: &mut D,
    sb: &Superblock,
) -> Result<(), TsuraError> {
    let mut inode = inode::read_inode(inode_num, device, sb)?;
    let mut bitmap = bitmap::read_bitmap(device, sb)?;

    let mut ptr_block = if inode.indirect_ptr == 0 {
        [0u64; 128]
    } else {
        disk::read_ptr_block(inode.indirect_ptr, device)?
    };

    let mut current_offset: usize = 0;

    while current_offset < data.len() {
        let block_index = current_offset as u64 / BLOCK_SIZE;
        let byte_offset_in_block = (current_offset as u64 % BLOCK_SIZE) as usize;

        let block_num = disk::resolve_block(
            block_index as u64,
            &mut inode,
            &mut ptr_block,
            &mut bitmap,
            device,
            sb,
        )?;
        let mut block_data = disk::read_block(block_num, device)?;

        let bytes_available = BLOCK_SIZE as usize - byte_offset_in_block;
        let bytes_to_write = bytes_available.min(data.len() - current_offset);

        let range = byte_offset_in_block..byte_offset_in_block + bytes_to_write;
        block_data[range].copy_from_slice(&data[current_offset..current_offset + bytes_to_write]);

        disk::write_block(block_num, &block_data, device)?;

        current_offset += bytes_to_write;
    }

    inode.size = current_offset.max(inode.size as usize) as u64;

    // write bitmap, inode and pointer table back to disk
    if inode.indirect_ptr != 0 {
        disk::write_ptr_block(inode.indirect_ptr, &ptr_block, device)?;
    }
    bitmap::write_bitmap(&bitmap, device, sb)?;
    inode::write_inode(inode_num, inode, device, sb)?;

    Ok(())
}

// TODO: add tests