use std::time::Duration;

use fuser::{Errno, FileHandle, FopenFlags, Generation, INodeNo, LockOwner, OpenFlags, RenameFlags, ReplyAttr, ReplyCreate, ReplyData, ReplyDirectory, ReplyEmpty, ReplyEntry, ReplyWrite, Request, WriteFlags};
use tsura::{bitmap, dirent, inode, types::{InodeType, TsuraError}, utils};

use crate::tsura_impl::TsuraFs;

const TTL: Duration = Duration::from_secs(1);

impl fuser::Filesystem for TsuraFs {
    fn getattr(&self, _req: &Request, ino: INodeNo, _fh: Option<FileHandle>, reply: ReplyAttr) {
        let mut fs = self.fs.lock().unwrap();
        let sb = fs.sb.clone();

        match inode::read_inode(ino.into(), &mut fs.device, &sb) {
            Ok(inode) => {
                let attr = self.inode_to_attr(ino.into(), &inode);
                reply.attr(&TTL, &attr);
            }
            Err(TsuraError::NotFound) => reply.error(Errno::ENOENT),
            Err(_) => reply.error(Errno::EIO),
        }
    }

    fn lookup(&self, _req: &Request, parent: INodeNo, name: &std::ffi::OsStr, reply: ReplyEntry) {
        let name_str = match name.to_str() {
            Some(s) => s,
            None => {
                reply.error(Errno::EINVAL);
                return;
            }
        };

        let mut fs = self.fs.lock().unwrap();
        let sb = fs.sb.clone();

        let entries = match utils::readdir(parent.into(), &mut fs.device, &sb) {
            Ok(entries) => entries,
            Err(TsuraError::NotFound) => {
                reply.error(Errno::ENOENT);
                return;
            }
            Err(_) => {
                reply.error(Errno::EIO);
                return;
            }
        };

        if let Some(target_entry) = entries.into_iter().find(|e| e.name == name_str) {
            if let Ok(child_inode) = inode::read_inode(target_entry.inode_number, &mut fs.device, &sb) {
                let attr = self.inode_to_attr(target_entry.inode_number, &child_inode);
                reply.entry(&TTL, &attr, Generation(0));
                return;
            }
        }

        reply.error(Errno::ENOENT);
    }

    fn create(
        &self,
        _req: &Request,
        parent: INodeNo,
        name: &std::ffi::OsStr,
        _mode: u32,
        _umask: u32,
        _flags: i32,
        reply: ReplyCreate,
    ) {
        let name_str = match name.to_str() {
            Some(s) => s,
            None => {
                reply.error(Errno::EINVAL);
                return;
            }
        };

        let mut fs = self.fs.lock().unwrap();
        let now = fs.clock.now();
        let sb = fs.sb.clone();

        let child_ino = match utils::create_file(parent.into(), name_str, now, &mut fs.device, &sb) {
            Ok(ino) => ino,
            Err(TsuraError::NoFreeBlocks) => {
                reply.error(Errno::ENOSPC);
                return;
            }
            Err(e) => {
                log::error!("Failed to read newly created inode: {:?}", e);
                reply.error(Errno::EIO);
                return;
            }
        };

        match inode::read_inode(child_ino, &mut fs.device, &sb) {
            Ok(child_inode) => {
                let attr = self.inode_to_attr(child_ino, &child_inode);
                reply.created(&TTL, &attr, Generation(0), FileHandle(child_ino), FopenFlags::empty());
            }
            Err(_) => reply.error(Errno::EIO),
        }
    }

    fn readdir(
        &self,
        _req: &Request,
        ino: INodeNo,
        _fh: FileHandle,
        offset: u64,
        mut reply: ReplyDirectory,
    ) {
        let mut fs = self.fs.lock().unwrap();
        let sb = fs.sb.clone();

        let entries = match utils::readdir(ino.into(), &mut fs.device, &sb) {
            Ok(entries) => entries,
            Err(TsuraError::NotFound) => {
                reply.error(Errno::ENOENT);
                return;
            }
            Err(_) => {
                reply.error(Errno::EIO);
                return;
            }
        };

        for (i, entry) in entries.into_iter().enumerate().skip(offset as usize) {
            let file_type = match inode::read_inode(entry.inode_number, &mut fs.device, &sb) {
                Ok(ino_data) => match ino_data.inode_type {
                    InodeType::Directory => fuser::FileType::Directory,
                    InodeType::File => fuser::FileType::RegularFile,
                    _ => {
                        reply.error(Errno::EBADMSG);
                        return;
                    }

                }
                Err(_) => fuser::FileType::RegularFile,
            };

            let next_offset = (i + 1) as u64;
            if reply.add(INodeNo(entry.inode_number), next_offset, file_type, entry.name) {
                break;
            }
        }

        reply.ok();
    }

    fn open(&self, _req: &Request, ino: INodeNo, _flags: OpenFlags, reply: fuser::ReplyOpen) {
        reply.opened(FileHandle(ino.into()), FopenFlags::empty());
    }

    fn read(
        &self,
        _req: &Request,
        ino: INodeNo,
        _fh: FileHandle,
        offset: u64,
        size: u32,
        _flags: OpenFlags,
        _lock_owner: Option<LockOwner>,
        reply: ReplyData,
    ) {
        let mut fs = self.fs.lock().unwrap();
        let sb = fs.sb.clone();

        
        let data = match utils::read_file(ino.into(), &mut fs.device, &sb) {
            Ok(data) => data,
            Err(TsuraError::NotFound) => {
                reply.error(Errno::ENOENT);
                return;
            }
            Err(_) => {
                reply.error(Errno::EIO);
                return;
            }
        };

        let offset = offset as usize;
        let size = size as usize;

        if offset >= data.len() {
            reply.data(&[]);
            return;
        }

        let end = (offset + size).min(data.len());
        let chunk = &data[offset..end];

        reply.data(chunk);
    }

    fn write(
        &self,
        _req: &Request,
        ino: INodeNo,
        _fh: FileHandle,
        offset: u64,
        data: &[u8],
        _write_flags: WriteFlags,
        _flags: OpenFlags,
        _lock_owner: Option<LockOwner>,
        reply: ReplyWrite,
    ) {
        let mut fs = self.fs.lock().unwrap();
        let sb = fs.sb.clone();
        let offset = offset as usize;

        let mut existing_data = match utils::read_file(ino.into(), &mut fs.device, &sb) {
            Ok(bytes) => bytes,
            Err(TsuraError::NotFound) => {
                reply.error(Errno::ENOENT);
                return;
            }
            Err(_) => Vec::new(),
        };

        if offset > existing_data.len() {
            existing_data.resize(offset, 0);
        }

        let required_len = offset + data.len();
        if required_len > existing_data.len() {
            existing_data.resize(required_len, 0);
        }
        existing_data[offset..required_len].copy_from_slice(data);

        match utils::write_file(ino.into(), &existing_data, &mut fs.device, &sb) {
            Ok(()) => {
                reply.written(data.len() as u32);
            }
            Err(TsuraError::NoFreeBlocks) => reply.error(Errno::ENOSPC),
            Err(_) => reply.error(Errno::EIO),
        }
    }

    fn rename(
        &self,
        _req: &Request,
        parent: INodeNo,
        name: &std::ffi::OsStr,
        newparent: INodeNo,
        newname: &std::ffi::OsStr,
        _flags: RenameFlags,
        reply: ReplyEmpty,
    ) {
        let name_str = match name.to_str() {
            Some(s) => s,
            None => {
                reply.error(Errno::EINVAL);
                return;
            }
        };

        let new_name_str = match newname.to_str() {
            Some(s) => s,
            None => {
                reply.error(Errno::EINVAL);
                return;
            }
        };

        let mut fs = self.fs.lock().unwrap();
        let sb = fs.sb.clone();

        let parent_entries = match utils::readdir(parent.into(), &mut fs.device, &sb) {
            Ok(entries) => entries,
            Err(_) => {
                reply.error(Errno::ENOENT);
                return;
            }
        };

        let target_entry = match parent_entries.into_iter().find(|e| e.name == name_str) {
            Some(entry) => entry,
            None => {
                reply.error(Errno::ENOENT);
                return;
            }
        };

        let child_ino = target_entry.inode_number;

        if let Err(_) = dirent::remove_dir_entry(parent.into(), name_str, &mut fs.device, &sb) {
            reply.error(Errno::EIO);
            return;
        }        

        let _ = dirent::remove_dir_entry(newparent.into(), new_name_str, &mut fs.device, &sb);

        let new_entry = dirent::DirEntry {
            inode_number: child_ino,
            name: new_name_str.to_string(),
        };

        if let Err(_) = dirent::insert_dir_entry(newparent.into(), &new_entry, &mut fs.device, &sb) {
            reply.error(Errno::EIO);
            return;
        }

        // 5. If moving between different directories, update `parent_inode` on the child inode
        if parent != newparent {
            if let Ok(mut child_inode) = inode::read_inode(child_ino, &mut fs.device, &sb) {
                child_inode.parent_inode = newparent.into();
                let _ = inode::write_inode(child_ino, child_inode, &mut fs.device, &sb);
            }
        }

        reply.ok();
    }

    fn mkdir(
        &self,
        _req: &Request,
        parent: INodeNo,
        name: &std::ffi::OsStr,
        _mode: u32,
        _umask: u32,
        reply: fuser::ReplyEntry,
    ) {
        let name_str = match name.to_str() {
            Some(s) => s,
            None => {
                reply.error(Errno::EINVAL);
                return;
            }
        };

        let mut fs = self.fs.lock().unwrap();
        let now = fs.clock.now();
        let sb = fs.sb.clone();

        let child_ino = match utils::create_dir(parent.into(), name_str, now, &mut fs.device, &sb) {
            Ok(ino) => ino,
            Err(TsuraError::NoFreeBlocks) => {
                reply.error(Errno::ENOSPC);
                return;
            }
            Err(_) => {
                reply.error(Errno::EIO);
                return;
            }
        };

        match inode::read_inode(child_ino, &mut fs.device, &sb) {
            Ok(child_inode) => {
                let attr = self.inode_to_attr(child_ino, &child_inode);
                reply.entry(&TTL, &attr, Generation(0));
            }
            Err(_) => reply.error(Errno::EIO),
        }
    }

    fn unlink(
        &self,
        _req: &Request,
        parent: INodeNo,
        name: &std::ffi::OsStr,
        reply: fuser::ReplyEmpty,
    ) {
        let name_str = match name.to_str() {
            Some(s) => s,
            None => {
                reply.error(Errno::EINVAL);
                return;
            }
        };

        let mut fs = self.fs.lock().unwrap();
        let sb = fs.sb.clone();

        let entries = match utils::readdir(parent.into(), &mut fs.device, &sb) {
            Ok(entries) => entries,
            Err(TsuraError::NotFound) => {
                reply.error(Errno::ENOENT);
                return;
            }
            Err(_) => {
                reply.error(Errno::EIO);
                return;
            }
        };

        let target_entry = match entries.into_iter().find(|e| e.name == name_str) {
            Some(entry) => entry,
            None => {
                reply.error(Errno::ENOENT);
                return;
            }
        };

        let child_ino = target_entry.inode_number;

        let child_inode = match inode::read_inode(child_ino, &mut fs.device, &sb) {
            Ok(ino_data) => ino_data,
            Err(_) => {
                reply.error(Errno::EIO);
                return;
            }
        };

        if child_inode.inode_type == tsura::types::InodeType::Directory {
            reply.error(Errno::EISDIR);
            return;
        }

        if let Err(_) = dirent::remove_dir_entry(parent.into(), name_str, &mut fs.device, &sb) {
            reply.error(Errno::EIO);
            return;
        }

        // 4. Free the target file's allocated data blocks & inode bitmap bit
        // (If you have a helper like `utils::delete_file` or `inode::free_inode`, call it here)
        let mut bitmap = bitmap::read_bitmap(&mut fs.device, &sb).unwrap();
        let _ = inode::free_inode(child_ino, &mut bitmap, &mut fs.device, &sb);
        let _ = bitmap::write_bitmap(&bitmap, &mut fs.device, &sb);

        reply.ok();
    }

    fn setattr(
        &self,
        _req: &Request,
        ino: INodeNo,
        mode: Option<u32>,
        _uid: Option<u32>,
        _gid: Option<u32>,
        size: Option<u64>,
        _atime: Option<fuser::TimeOrNow>,
        mtime: Option<fuser::TimeOrNow>,
        _ctime: Option<std::time::SystemTime>,
        _fh: Option<FileHandle>,
        _crtime: Option<std::time::SystemTime>,
        _chgtime: Option<std::time::SystemTime>,
        _bkuptime: Option<std::time::SystemTime>,
        _flags: Option<fuser::BsdFileFlags>,
        reply: ReplyAttr,
    ) {
        let mut fs = self.fs.lock().unwrap();
        let sb = fs.sb.clone();

        let mut inode = match inode::read_inode(ino.into(), &mut fs.device, &sb) {
            Ok(inode) => inode,
            Err(_) => {
                reply.error(Errno::ENOENT);
                return;
            }
        };

        if let Some(new_size) = size {
            if new_size < inode.size {
                if let Ok(mut bytes) = utils::read_file(ino.into(), &mut fs.device, &sb) {
                    bytes.truncate(new_size as usize);
                    let _ = utils::write_file(ino.into(), &bytes, &mut fs.device, &sb);
                }
            } else if new_size > inode.size {
                if let Ok(mut bytes) = utils::read_file(ino.into(), &mut fs.device, &sb) {
                    bytes.resize(new_size as usize, 0);
                    let _ = utils::write_file(ino.into(), &bytes, &mut fs.device, &sb);
                }
            }
            inode.size = new_size;
        }

        if let Some(new_mode) = mode {
            inode.permissions = new_mode as u16;
        }

        let now = fs.clock.now();
        
        if let Some(mtime_val) = mtime {
            match mtime_val {
                fuser::TimeOrNow::Now => inode.last_modified = now,
                fuser::TimeOrNow::SpecificTime(st) => {
                    if let Ok(dur) = st.duration_since(std::time::UNIX_EPOCH) {
                        inode.last_modified = dur.as_secs();
                    }
                }
            }
        }

        if let Err(_) = inode::write_inode(ino.into(), inode, &mut fs.device, &sb) {
            reply.error(Errno::EIO);
            return;
        }

        let attr = self.inode_to_attr(ino.into(), &inode);
        reply.attr(&TTL, &attr);
    }
}