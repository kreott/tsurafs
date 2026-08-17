use std::{fs::File, sync::Mutex, time::{Duration, UNIX_EPOCH}};

use fuser::{FileAttr, FileType, INodeNo};
use tsura::{Filesystem, inode::Inode, superblock::BLOCK_SIZE, types::InodeType};

pub struct TsuraFs {
    pub fs: Mutex<Filesystem<File>>,
}

impl TsuraFs {
    pub fn new(path: &str) -> Self {
        let fs = Filesystem::open_image(path).expect("Filesystem::open_image: No such file or directory");

        Self {
            fs: Mutex::new(fs),
        }
    }

    pub fn inode_to_attr(&self, inode_num: u64, inode: &Inode) -> FileAttr {
        let kind = match inode.inode_type {
            InodeType::Directory => FileType::Directory,
            _ => FileType::RegularFile,
        };

        FileAttr {
            ino: INodeNo(inode_num),
            size: inode.size,
            blocks: ((inode.size + BLOCK_SIZE - 1) / BLOCK_SIZE) * 2, // x2 because FileAttr expects a block size of 512
            atime: UNIX_EPOCH + Duration::from_secs(inode.last_modified),
            mtime: UNIX_EPOCH + Duration::from_secs(inode.last_modified),
            ctime: UNIX_EPOCH + Duration::from_secs(inode.created_at),
            crtime: UNIX_EPOCH + Duration::from_secs(inode.created_at),
            kind,
            perm: inode.permissions,
            nlink: 1,
            uid: 1000,
            gid: 1000,
            rdev: 0,
            flags: 0,
            blksize: BLOCK_SIZE as u32,
        }
    }
}