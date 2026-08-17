use crate::superblock::BLOCK_SIZE;

#[derive(Debug)]
pub enum TsuraError {
    DiskError(DiskErrorKind),
    NoFreeInodes,
    NoFreeBlocks,
    NoFreeTags,
    NoFreeTagSlots,
    NotFound,
    NotADirectory,
    NotImplemented,
    FileTooLarge,
    CorruptedFile,
    InvalidUtf8,
    InvalidMagic,
}

#[derive(Debug)]
pub enum DiskErrorKind {
    NotFound,
    PermissionDenied,
    Other,
}

#[cfg(not(feature = "std"))]
impl From<DiskErrorKind> for TsuraError {
    fn from(e: DiskErrorKind) -> Self {
        TsuraError::DiskError(e)
    }
}

#[cfg(feature = "std")]
impl From<std::io::Error> for TsuraError {
    fn from(e: std::io::Error) -> Self {
        let kind = match e.kind() {
            std::io::ErrorKind::NotFound => DiskErrorKind::NotFound,
            std::io::ErrorKind::PermissionDenied => DiskErrorKind::PermissionDenied,
            _ => DiskErrorKind::Other,
        };
        TsuraError::DiskError(kind)
    }
}

bitflags::bitflags! {
    pub struct TsuraPermissions: u16 {
        const OWNER_READ   = 0b100_000_000;
        const OWNER_WRITE  = 0b010_000_000;
        const OWNER_EXEC   = 0b001_000_000;

        const GROUP_READ   = 0b000_100_000;
        const GROUP_WRITE  = 0b000_010_000;
        const GROUP_EXEC   = 0b000_001_000;

        const OTHERS_READ  = 0b000_000_100;
        const OTHERS_WRITE = 0b000_000_010;
        const OTHERS_EXEC  = 0b000_000_001;
    }
}

impl Default for TsuraPermissions {
    fn default() -> Self {
        TsuraPermissions::OWNER_READ
            | TsuraPermissions::OWNER_WRITE
            | TsuraPermissions::GROUP_READ
            | TsuraPermissions::OTHERS_READ
    }
}

impl TsuraPermissions {
    pub fn default_file() -> TsuraPermissions {
        Self::default()
    }

    pub fn default_dir() -> TsuraPermissions {
        Self::default()
            | TsuraPermissions::OWNER_EXEC
            | TsuraPermissions::GROUP_EXEC
            | TsuraPermissions::OTHERS_EXEC
    }
}

#[repr(u8)]
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum InodeType {
    Unused = 0,
    File = 1,
    Directory = 2,
    PostingList = 3,
}

pub trait BlockDevice {
    fn read_block(&mut self, block_num: u64) -> Result<[u8; BLOCK_SIZE as usize], TsuraError>;
    fn write_block(&mut self, block_num: u64, value: &[u8; BLOCK_SIZE as usize]) -> Result<(), TsuraError>;
}

#[cfg(feature = "std")]
impl BlockDevice for std::fs::File {
    fn read_block(&mut self, block_num: u64) -> Result<[u8; BLOCK_SIZE as usize], TsuraError> {
        use std::io::{Seek, SeekFrom};
        use std::io::Read;

        let offset = block_num * BLOCK_SIZE;
        self.seek(SeekFrom::Start(offset))?;

        let mut buf = [0u8; BLOCK_SIZE as usize];
        self.read_exact(&mut buf)?;

        Ok(buf)
    }

    fn write_block(&mut self, block_num: u64, value: &[u8; BLOCK_SIZE as usize]) -> Result<(), TsuraError> {
        use std::io::{Seek, SeekFrom};
        use std::io::Write;

        let offset = block_num * BLOCK_SIZE;

        self.seek(SeekFrom::Start(offset))?;
        self.write_all(value)?;

        Ok(())
    }
}

pub trait Clock: Send + Sync {
    /// Returns seconds since unix epoch.
    fn now(&self) -> u64;
}

#[cfg(feature = "std")]
pub struct SystemClock;

#[cfg(feature = "std")]
impl Clock for SystemClock {
    fn now(&self) -> u64 {
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_secs()
    }
}