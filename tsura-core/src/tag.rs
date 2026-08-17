use alloc::string::{String, ToString};
use alloc::vec::Vec;
use alloc::vec;
use alloc::collections::BTreeSet;

use crate::{
    bitmap, disk, inode::{self, Inode}, superblock::{BLOCK_SIZE, Superblock}, tag, types::{BlockDevice, InodeType, TsuraError}, utils,
};

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TagEntry {
    pub tag_id: u16,
    pub posting_list_inode: u64,
    pub name: String,
}

impl TagEntry {
    pub fn to_bytes(&self) -> Vec<u8> {
        let mut bytes = Vec::new();
        bytes.extend_from_slice(&self.tag_id.to_le_bytes());
        bytes.extend_from_slice(&self.posting_list_inode.to_le_bytes());

        let name_length = self.name.len() as u8;
        bytes.push(name_length);

        bytes.extend_from_slice(self.name.as_bytes());
        bytes
    }
}

/// Returns the size of the tag table in blocks.
pub fn tag_table_blocks(sb: &Superblock) -> u64 {
    sb.data_region_start - sb.tag_table_start
}

/// Reads a single tag entry from `bytes`, starting at `offset`.
pub fn read_tag_entry(bytes: &[u8], offset: usize) -> Result<TagEntry, TsuraError> {
    if offset + 11 > bytes.len() {
        return Err(TsuraError::CorruptedFile);
    }

    let tag_id_bytes = bytes[offset..offset + 2].try_into().unwrap();
    let tag_id = u16::from_le_bytes(tag_id_bytes);
    let posting_list_inode_bytes = bytes[offset + 2..offset + 10].try_into().unwrap();
    let posting_list_inode = u64::from_le_bytes(posting_list_inode_bytes);
    let name_length = bytes[offset + 10];

    if offset + 11 + name_length as usize > bytes.len() {
        return Err(TsuraError::CorruptedFile);
    }

    let name_bytes = &bytes[offset + 11..offset + 11 + name_length as usize];
    let name = String::from_utf8(name_bytes.to_vec()).map_err(|_| TsuraError::CorruptedFile)?;

    let tag_entry = TagEntry {
        tag_id,
        posting_list_inode,
        name,
    };

    Ok(tag_entry)
}

/// Reads all tag entries in an array of bytes.
pub fn read_tag_entries_from_bytes(bytes: &[u8]) -> Result<Vec<TagEntry>, TsuraError> {
    let mut entries = Vec::new();
    let mut offset = 0;

    while offset + 11 <= bytes.len() {
        // TODO: read_tag_entry rereads posting_list_inode, optimize
        let posting_list_bytes = *bytes[offset + 2..offset + 10].as_array().unwrap();
        let posting_list_inode = u64::from_le_bytes(posting_list_bytes);

        if posting_list_inode == 0 {
            break;
        }

        let tag_entry = read_tag_entry(bytes, offset)?;

        offset += tag_entry.to_bytes().len();
        entries.push(tag_entry);
    }

    Ok(entries)
}

/// Reads the whole tag table into a Vec<TagEntry>.
pub fn read_tag_table<D: BlockDevice>(device: &mut D, sb: &Superblock) -> Result<Vec<TagEntry>, TsuraError> {
    let mut tag_table_data = Vec::new();
    let block_count = tag_table_blocks(sb);

    for i in 0..block_count {
        let block_num = sb.tag_table_start + i;
        tag_table_data.extend(disk::read_block(block_num, device)?);
    }

    Ok(read_tag_entries_from_bytes(&tag_table_data)?)
}

/// Writes the whole tag table onto disk.
pub fn write_tag_table<D: BlockDevice>(
    tag_table: &Vec<TagEntry>,
    device: &mut D,
    sb: &Superblock,
) -> Result<(), TsuraError> {
    let blocks = tag_table_blocks(sb) as usize;
    let block_size = BLOCK_SIZE as usize;

    let mut bytes_to_write = vec![0u8; blocks * block_size];
    let mut offset = 0;

    for entry in tag_table {
        let entry_bytes = entry.to_bytes();
        bytes_to_write[offset..offset + entry_bytes.len()].copy_from_slice(&entry_bytes);
        offset += entry_bytes.len();
    }

    for i in 0..blocks {
        let block_num = sb.tag_table_start + i as u64;

        let block_bytes = bytes_to_write[i * block_size..(i + 1) * block_size]
            .try_into()
            .map_err(|_| TsuraError::CorruptedFile)?;

        disk::write_block(block_num, block_bytes, device)?;
    }

    Ok(())
}

/// Loops through all possible tag_id numbers (u16::MAX) and
/// returns the first one marked unused. **Does NOT mark it as used**.
pub fn find_free_tag_id<D: BlockDevice>(device: &mut D, sb: &Superblock) -> Result<u16, TsuraError> {
    let tag_table = read_tag_table(device, sb)?;
    let used_ids: BTreeSet<u16> = tag_table.iter().map(|t| t.tag_id).collect();

    // todo: rework and optimize 😭😭😭
    for id in 1..u16::MAX {
        if !used_ids.contains(&id) {
            return Ok(id);
        }
    }

    Err(TsuraError::NoFreeTags)
}

/// Inserts `inode_num` into a posting list's sorted array.
/// Does nothing if `inode_num` is already present.
pub fn insert_into_posting_list<D: BlockDevice>(
    posting_list_inode: u64,
    inode_num: u64,
    device: &mut D,
    sb: &Superblock,
) -> Result<(), TsuraError> {
    let posting_list_data = utils::read_file(posting_list_inode, device, sb)?;

    // data length should always be byte-aligned
    if !posting_list_data.chunks_exact(8).remainder().is_empty() {
        return Err(TsuraError::CorruptedFile);
    }

    let mut inode_numbers: Vec<u64> = posting_list_data
        .chunks_exact(8)
        .map(|chunk| u64::from_le_bytes(chunk.try_into().unwrap()))
        .collect();

    match inode_numbers.binary_search(&inode_num) {
        Ok(_) => {
            return Ok(());
        }

        Err(index) => {
            inode_numbers.insert(index, inode_num);
        }
    }

    let new_posting_list: Vec<u8> = inode_numbers.iter().flat_map(|n| n.to_le_bytes()).collect();
    utils::write_file(posting_list_inode, &new_posting_list, device, sb)?;

    Ok(())
}

/// Removes `inode_num` from a posting list.
/// Does nothing if `inode_num` doesn't exist in the array.
pub fn remove_from_posting_list<D: BlockDevice>(
    posting_list_inode: u64,
    inode_num: u64,
    device: &mut D,
    sb: &Superblock,
) -> Result<(), TsuraError> {
    let posting_list_data = utils::read_file(posting_list_inode, device, sb)?;

    // data length should always be byte-aligned
    if !posting_list_data.chunks_exact(8).remainder().is_empty() {
        return Err(TsuraError::CorruptedFile);
    }

    let mut inode_numbers: Vec<u64> = posting_list_data
        .chunks_exact(8)
        .map(|chunk| u64::from_le_bytes(chunk.try_into().unwrap()))
        .collect();

    match inode_numbers.binary_search(&inode_num) {
        Ok(index) => {
            inode_numbers.remove(index);
        }

        Err(_) => {
            return Ok(())
        }
    }

    let new_posting_list: Vec<u8> = inode_numbers.iter().flat_map(|n| n.to_le_bytes()).collect();
    utils::write_file(posting_list_inode, &new_posting_list, device, sb)?;

    Ok(())
}

pub fn lookup_tag<D: BlockDevice>(
    tag_name: &str,
    device: &mut D,
    sb: &Superblock,
) -> Result<Vec<u64>, TsuraError> {
    let tag_table = read_tag_table(device, sb)?;
    let entry = tag_table
        .iter()
        .find(|e| e.name == tag_name)
        .ok_or(TsuraError::NotFound)?;

    let posting_list_data = utils::read_file(entry.posting_list_inode, device, sb)?;

    // data length should always be byte-aligned
    if !posting_list_data.chunks_exact(8).remainder().is_empty() {
        return Err(TsuraError::CorruptedFile);
    }

    let inode_numbers: Vec<u64> = posting_list_data
        .chunks_exact(8)
        .map(|chunk| u64::from_le_bytes(chunk.try_into().unwrap()))
        .collect();

    // no entries found
    if inode_numbers.is_empty() {
        return Err(TsuraError::NotFound);
    }

    Ok(inode_numbers)
}

pub fn get_inode_tags<D: BlockDevice>(
    inode_num: u64,
    device: &mut D,
    sb: &Superblock,
) -> Result<Vec<String>, TsuraError> {
    let mut tag_names = Vec::new();
    let tag_table = read_tag_table(device, sb)?;

    let inode = inode::read_inode(inode_num, device, sb)?;
    let tag_ids = inode.read_tag_slots();

    for tag in tag_ids {
        let tag_entry = tag_table
            .iter()
            .find(|t| t.tag_id == tag)
            .ok_or(TsuraError::NotFound)?;

        tag_names.push(tag_entry.name.clone());
    }

    Ok(tag_names)
}

pub fn clear_tag_from_inode<D: BlockDevice>(
    inode_num: u64,
    tag_id: u16,
    device: &mut D,
    sb: &Superblock,
) -> Result<(), TsuraError> {
    let mut inode = inode::read_inode(inode_num, device, sb)?;
    let tags = inode.read_tag_slots();

    let Some(index) = tags.iter().position(|t| *t == tag_id) else {
        return Err(TsuraError::CorruptedFile);
    };
    inode.tag_slots[index] = 0;

    inode::write_inode(inode_num, inode, device, sb)?;
    Ok(())
}

pub fn add_tag<D: BlockDevice>(
    inode_num: u64,
    tag_name: &str,
    timestamp: u64,
    device: &mut D,
    sb: &Superblock,
) -> Result<(), TsuraError> {
    let mut tag_table = tag::read_tag_table(device, sb)?;

    let (tag_id, posting_list_inode) =
        if let Some(tag_entry) = tag_table.iter().find(|e| e.name == tag_name) {
            // entry exists
            (tag_entry.tag_id, tag_entry.posting_list_inode)
        } else {
            // entry doesn't exist
            let tag_id = tag::find_free_tag_id(device, sb)?;
            let posting_list_inode = inode::find_free_inode(device, sb)?;

            let new_inode = Inode {
                size: 0,
                permissions: 0,
                direct_ptr: [0u64; 12],
                indirect_ptr: 0,
                parent_inode: 0,
                created_at: timestamp,
                last_modified: timestamp,
                inode_type: InodeType::PostingList,
                tag_slots: [0u16; 16],
            };
            inode::write_inode(posting_list_inode, new_inode, device, sb)?;

            let tag_entry = TagEntry {
                tag_id,
                posting_list_inode,
                name: tag_name.to_string(),
            };
            tag_table.push(tag_entry);
            write_tag_table(&tag_table, device, sb)?;

            (tag_id, posting_list_inode)
        };

    insert_into_posting_list(posting_list_inode, inode_num, device, sb)?;
    
    let mut inode = inode::read_inode(inode_num, device, sb)?;
    let tag_slots = inode.tag_slots;

    if tag_slots.iter().any(|t| *t == tag_id) {
        return Ok(());
    }

    let index = tag_slots
        .iter()
        .position(|t| *t == 0)
        .ok_or(TsuraError::NoFreeTagSlots)?;

    inode.tag_slots[index] = tag_id;

    inode::write_inode(inode_num, inode, device, sb)?;
    
    Ok(())
}

pub fn remove_tag<D: BlockDevice>(tag_name: &str, device: &mut D, sb: &Superblock) -> Result<(), TsuraError> {
    let mut bitmap = bitmap::read_bitmap(device, sb)?;

    let mut tag_table = read_tag_table(device, sb)?;

    let tag_entry = tag_table
        .iter()
        .find(|e| e.name == tag_name)
        .ok_or(TsuraError::NotFound)?;

    let tag_id = tag_entry.tag_id;
    let posting_list_inode = tag_entry.posting_list_inode;
    let posting_list_data = utils::read_file(posting_list_inode, device, sb)?;

    // data length should always be byte-aligned
    if !posting_list_data.chunks_exact(8).remainder().is_empty() {
        return Err(TsuraError::CorruptedFile);
    }

    for inode_bytes in posting_list_data.chunks_exact(8) {
        let inode_num = u64::from_le_bytes(inode_bytes.try_into().unwrap());
        clear_tag_from_inode(inode_num, tag_id, device, sb)?;
    }

    tag_table.retain(|t| t.tag_id != tag_id);
    write_tag_table(&tag_table, device, sb)?;

    inode::free_inode(posting_list_inode, &mut bitmap, device, sb)?;
    bitmap::write_bitmap(&bitmap, device, sb)?;

    Ok(())
}

pub fn untag<D: BlockDevice>(inode_num: u64, tag_name: &str, device: &mut D, sb: &Superblock) -> Result<(), TsuraError> {
    let tag_table = read_tag_table(device, sb)?;

    let tag_entry = tag_table.iter()
        .find(|t| t.name == tag_name)
        .ok_or(TsuraError::NotFound)?;

    let inode = inode::read_inode(inode_num, device, sb)?;
    let tag_slots = inode.tag_slots;

    // if tag is not in tag_slots just return
    if !tag_slots.iter().any(|t| *t == tag_entry.tag_id) {
        return Ok(())
    }

    clear_tag_from_inode(inode_num, tag_entry.tag_id, device, sb)?;

    remove_from_posting_list(tag_entry.posting_list_inode, inode_num, device, sb)?;

    Ok(())
}

// TODO: add tests