use alloc::vec::Vec;
use alloc::string::String;

use crate::disk;
use crate::inode;
use crate::superblock::Superblock;
use crate::types::BlockDevice;
use crate::types::TsuraError;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DirEntry {
    pub inode_number: u64,
    pub name: String,
}

impl DirEntry {
    pub fn to_bytes(&self) -> Vec<u8> {
        let mut bytes = Vec::new();
        bytes.extend_from_slice(&self.inode_number.to_le_bytes());

        let name_length = self.name.len() as u8;
        bytes.push(name_length);

        bytes.extend_from_slice(self.name.as_bytes());
        bytes
    }
}

/// Reads a single directory entry from `block`, starting at `offset`.
///
/// Callers need to handle the case where inode_number = 0,
/// meaning end of entries.
pub fn read_dirent(block: &[u8], offset: usize) -> DirEntry {
    let inode_num_bytes = block[offset..offset + 8].try_into().unwrap();
    let inode_number = u64::from_le_bytes(inode_num_bytes);
    let name_length = block[offset + 8];
    let name_bytes = &block[offset + 9..offset + 9 + name_length as usize];

    let name = String::from_utf8(name_bytes.to_vec()).unwrap();

    DirEntry { inode_number, name }
}

/// Reads all directory entries from a single block, stopping at the
/// first empty entry (inode_number = 0) or at the end of the block.
pub fn read_dir_entries(block: &[u8]) -> Vec<DirEntry> {
    let mut entries = Vec::new();
    let mut offset = 0;

    while offset < block.len() {
        let inode_num_bytes = block[offset..offset + 8].try_into().unwrap();
        let inode_number = u64::from_le_bytes(inode_num_bytes);

        // if at end of entries, return current entries
        if inode_number == 0 {
            return entries;
        } else {
            let entry = read_dirent(block, offset);

            offset += entry.to_bytes().len();
            entries.push(entry);
        }
    }

    entries
}

pub fn insert_dir_entry<D: BlockDevice>(
    parent_inode_num: u64,
    entry: &DirEntry,
    device: &mut D,
    sb: &Superblock,
) -> Result<(), TsuraError> {
    let parent_inode = inode::read_inode(parent_inode_num, device, sb)?;
    let parent_block_num = parent_inode.direct_ptr[0];
    let mut parent_block = disk::read_block(parent_block_num, device)?;
    let entries = read_dir_entries(&parent_block);

    let mut offset = 0;
    for existing_entry in entries {
        offset += existing_entry.to_bytes().len();
    }

    parent_block[offset..offset + entry.to_bytes().len()].copy_from_slice(&entry.to_bytes());

    disk::write_block(parent_block_num, &parent_block, device)?;

    Ok(())
}

pub fn remove_dir_entry<D: BlockDevice>(
    parent_inode_num: u64,
    name: &str,
    device: &mut D,
    sb: &Superblock,
) -> Result<(), TsuraError> {
    let parent_inode = inode::read_inode(parent_inode_num, device, sb)?;

    let mut block_numbers = Vec::new();

    // direct pointer
    for ptr in parent_inode.direct_ptr {
        if ptr != 0 {
            block_numbers.push(ptr);
        }
    }

    // indirect pointer
    if parent_inode.indirect_ptr != 0 {
        let ptr_block = disk::read_ptr_block(parent_inode.indirect_ptr, device)?;
        for &ptr in &ptr_block {
            if ptr != 0 {
                block_numbers.push(ptr);
            }
        }
    }

    for block_num in block_numbers {
        let mut block = disk::read_block(block_num, device)?;
        let entries = read_dir_entries(&block);

        if entries.iter().any(|e| e.name == name) {
            let remaining_entries: Vec<_> = entries.into_iter().filter(|e| e.name != name).collect();

            block.fill(0);

            let mut offset = 0;
            for entry in remaining_entries {
                let bytes = entry.to_bytes();
                block[offset..offset + bytes.len()].copy_from_slice(&bytes);
                offset += bytes.len();
            }

            disk::write_block(block_num, &block, device)?;
            return Ok(());
        }
    }

    Err(TsuraError::NotFound)
}

// TODO: add tests