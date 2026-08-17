#![cfg_attr(not(feature = "std"), no_std)]

extern crate alloc;
use alloc::boxed::Box;
use alloc::vec::Vec;
use alloc::format;

#[cfg(feature = "std")]
use std::fs::File;

#[cfg(feature = "std")]
use crate::types::SystemClock;

#[cfg(feature = "std")]
use crate::{inode::Inode, superblock::{BLOCK_SIZE, VERSION_MAJOR, VERSION_MINOR}, types::TsuraPermissions};

use crate::{dirent::DirEntry, superblock::Superblock, types::{BlockDevice, InodeType, Clock, TsuraError}};

pub mod bitmap;
pub mod dirent;
pub mod disk;
pub mod inode;
pub mod superblock;
pub mod tag;
pub mod types;
pub mod utils;

#[cfg(not(feature = "fuse"))]
pub struct Filesystem<D: BlockDevice> {
    device: D,
    clock: Box<dyn Clock>,
    sb: Superblock,
}

#[cfg(feature = "fuse")]
pub struct Filesystem<D: BlockDevice> {
    pub device: D,
    pub clock: Box<dyn Clock>,
    pub sb: Superblock,
}

#[cfg(feature = "std")]
impl Filesystem<File> {
    /// Opens a disk image at path.
    pub fn open_image(path: &str) -> Result<Filesystem<File>, TsuraError> {
        let file = std::fs::OpenOptions::new()
            .read(true)
            .write(true)
            .open(path)?;
        
        Filesystem::new(file, Box::new(SystemClock))
    }

    /// Initializes a new image at the specified path.
    pub fn create_new_image(total_blocks: u64, path: &str) -> Result<Filesystem<File>, TsuraError> {
        // superblock fields
        let magic = *b"tsura:3c";

        let bytes_per_inode = size_of::<Inode>() as u64;
        let inode_count = total_blocks / bytes_per_inode;

        let inode_table_bytes = inode_count * bytes_per_inode;
        let inode_table_blocks = (inode_table_bytes + BLOCK_SIZE - 1) / BLOCK_SIZE;

        let bitmap_bytes = (total_blocks + 8 - 1) / 8;
        let bitmap_blocks = (bitmap_bytes + BLOCK_SIZE - 1) / BLOCK_SIZE;

        let inode_table_start = 1; // always block 1
        let bitmap_start = inode_table_start + inode_table_blocks;

        let estimated_tag_count = inode_count / 4;
        let avg_tag_entry_size = 20;
        let tag_table_bytes = estimated_tag_count * avg_tag_entry_size;
        let tag_table_blocks = (tag_table_bytes + BLOCK_SIZE - 1) / BLOCK_SIZE;

        let tag_table_start = bitmap_start + bitmap_blocks;
        let data_region_start = tag_table_start + tag_table_blocks;

        let sb = Superblock {
            magic,
            total_blocks,
            inode_table_start,
            bitmap_start,
            tag_table_start,
            data_region_start,
            block_size: BLOCK_SIZE as u32,
            inode_count,
            version_major: VERSION_MAJOR,
            version_minor: VERSION_MINOR,
        };

        std::fs::File::create(path)?;

        let mut file = std::fs::OpenOptions::new()
            .read(true)
            .write(true)
            .open(path)?;

        file.set_len(BLOCK_SIZE * total_blocks)?;

        superblock::write_superblock(&sb, &mut file)?;

        let mut bitmap = bitmap::read_bitmap(&mut file, &sb)?;

        // mark all metadata block as used
        for block in 0..sb.data_region_start {
            bitmap::set_block_used(&mut bitmap, block);
        }

        let block_pointer: u64 = bitmap::find_free_block(&bitmap, &sb)?;
        bitmap::set_block_used(&mut bitmap, block_pointer);

        let mut direct_ptr = [0u64; 12];
        direct_ptr[0] = block_pointer;

        bitmap::write_bitmap(&bitmap, &mut file, &sb)?;

        let clock = Box::new(SystemClock);

        let root_dir = Inode {
            size: 0,
            permissions: TsuraPermissions::default_dir().bits(),
            direct_ptr,
            indirect_ptr: 0,
            parent_inode: 1, // root points at itself
            created_at: clock.now(),
            last_modified: clock.now(),
            inode_type: InodeType::Directory,
            tag_slots: [0u16; 16],
        };

        inode::write_inode(1, root_dir, &mut file, &sb)?;

        let filesystem = Filesystem {
            device: file,
            clock,
            sb,
        };

        Ok(filesystem)
    }
}

impl<D: BlockDevice> Filesystem<D> {
    pub fn new(mut device: D, clock: Box<dyn Clock>) -> Result<Filesystem<D>, TsuraError> {
        let sb = superblock::read_superblock(&mut device)?;

        let filesystem = Filesystem {
            device,
            clock,
            sb,
        };

        Ok(filesystem)
    }

    /// Resolves a given path and returns the resulting inode number.
    fn resolve_path(&mut self, path: &str) -> Result<u64, TsuraError> {
        let mut current_inode = 1; // root
        for segment in path.trim_start_matches('/').split('/') {
            if segment.is_empty() {
                continue;
            }

            let entries = utils::readdir(current_inode, &mut self.device, &self.sb)?;
            current_inode = entries
                .iter()
                .find(|e| e.name == segment)
                .map(|e| e.inode_number)
                .ok_or(TsuraError::NotFound)?;
        }
        Ok(current_inode)
    }

    pub fn is_directory(&mut self, path: &str) -> Result<bool, TsuraError> {
        let inode_num = self.resolve_path(path)?;
        let inode = inode::read_inode(inode_num, &mut self.device, &self.sb)?;

        Ok(inode.inode_type == InodeType::Directory)
    }

    /// Splits a given path and returns (parent_path, name).
    pub fn split_path<'a>(&self, path: &'a str) -> (&'a str, &'a str) {
        path.rsplit_once('/').expect(&format!(
            "invalid path: {}. Always use explicitly full paths (starting with '/').",
            path
        ))
    }

    /// Creates a new empty file.
    pub fn create_file(&mut self, path: &str) -> Result<u64, TsuraError> {
        let (_, name) = self.split_path(path);

        let inode_num = self.resolve_path(path)?;
        let inode = inode::read_inode(inode_num, &mut self.device, &self.sb)?;

        utils::create_file(inode.parent_inode, name, self.clock.now(), &mut self.device, &self.sb)
    }

    /// Reads a file and returns a Vec<u8> of its contents.
    pub fn read_file(&mut self, path: &str) -> Result<Vec<u8>, TsuraError> {
        let inode_num = self.resolve_path(path)?;

        utils::read_file(inode_num, &mut self.device, &self.sb)
    }

    /// Writes data to a file.
    pub fn write_file(&mut self, path: &str, data: &[u8]) -> Result<(), TsuraError> {
        let inode_num = self.resolve_path(path)?;

        utils::write_file(inode_num, data, &mut self.device, &self.sb)
    }

    /// Reads a directory's entries
    pub fn readdir(&mut self, path: &str) -> Result<Vec<DirEntry>, TsuraError> {
        let inode_num = self.resolve_path(path)?;

        utils::readdir(inode_num, &mut self.device, &self.sb)
    }

    /// Tags a file.
    pub fn tag_file(&mut self, tag_name: &str, path: &str) -> Result<(), TsuraError> {
        let inode_num = self.resolve_path(path)?;

        tag::add_tag(inode_num, tag_name, self.clock.now(), &mut self.device, &self.sb)
    }

    /// Removes a tag from file.
    pub fn untag_file(&mut self, tag_name: &str, path: &str) -> Result<(), TsuraError> {
        let inode_num = self.resolve_path(path)?;

        tag::untag(inode_num, tag_name, &mut self.device, &self.sb)
    }

    /// Untags all files with this tag, then fully removes it from the tag table.
    pub fn delete_tag(&mut self, tag_name: &str) -> Result<(), TsuraError> {
        tag::remove_tag(tag_name, &mut self.device, &self.sb)
    }
}