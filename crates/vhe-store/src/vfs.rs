//! Host bridge to the Vantheor OS on-disk filesystem (VANTHEOR FS).
//!
//! [`FileBlockDevice`] exposes a host file as the 512-byte-sector device that
//! `vantheor-fs` expects, and [`VfsVolume`] mounts, reads, writes and lists
//! files on a real `VTHRFS01` volume. The same format and code are used by the
//! kernel, so this is a genuine integration rather than a mock.

use std::fs::{File, OpenOptions};
use std::io::{Read, Seek, SeekFrom, Write};
use std::path::{Path, PathBuf};

use vantheor_fs::{
    BlockDevice, DATA_START, Error as FsError, Image, MAX_PATH, MIN_SECTORS, SECTOR, format, mount,
    read_file, remove_file, store_file,
};

// VANTHEOR FS v3 includes the leading slash in the stored path length.
const MAX_NAME: usize = MAX_PATH - 1;

/// A host file presented as a sector-addressed block device.
pub struct FileBlockDevice {
    file: File,
    sectors: u64,
}

impl FileBlockDevice {
    /// Opens (creating when needed) an image with at least [`MIN_SECTORS`].
    pub fn open(path: &Path) -> std::io::Result<Self> {
        let file = OpenOptions::new()
            .read(true)
            .write(true)
            .create(true)
            .truncate(false)
            .open(path)?;
        let length = file.metadata()?.len();
        let sectors = if length == 0 {
            file.set_len(MIN_SECTORS * SECTOR as u64)?;
            MIN_SECTORS
        } else {
            length / SECTOR as u64
        };
        if sectors < MIN_SECTORS || length % SECTOR as u64 != 0 {
            return Err(std::io::Error::new(
                std::io::ErrorKind::InvalidData,
                "vfs image has an invalid size",
            ));
        }
        Ok(Self { file, sectors })
    }

    pub fn sectors(&self) -> u64 {
        self.sectors
    }

    fn metadata_is_blank(&mut self) -> Result<bool, FsError> {
        let mut sector = [0; SECTOR];
        for index in 0..DATA_START {
            self.read(index, &mut sector)?;
            if sector.iter().any(|&byte| byte != 0) {
                return Ok(false);
            }
        }
        Ok(true)
    }

    fn bounds(&self, lba: u64, length: usize) -> Result<(u64, u64), FsError> {
        if length == 0 || length % SECTOR != 0 {
            return Err(FsError::Io);
        }
        let start = lba.checked_mul(SECTOR as u64).ok_or(FsError::Io)?;
        let end = start + length as u64;
        if end > self.sectors * SECTOR as u64 {
            return Err(FsError::Io);
        }
        Ok((start, end))
    }
}

impl BlockDevice for FileBlockDevice {
    fn sectors(&self) -> u64 {
        self.sectors
    }

    fn read(&mut self, lba: u64, out: &mut [u8]) -> Result<(), FsError> {
        let (start, _) = self.bounds(lba, out.len())?;
        self.file
            .seek(SeekFrom::Start(start))
            .map_err(|_| FsError::Io)?;
        self.file.read_exact(out).map_err(|_| FsError::Io)
    }

    fn write(&mut self, lba: u64, data: &[u8]) -> Result<(), FsError> {
        let (start, _) = self.bounds(lba, data.len())?;
        self.file
            .seek(SeekFrom::Start(start))
            .map_err(|_| FsError::Io)?;
        self.file.write_all(data).map_err(|_| FsError::Io)
    }

    fn flush(&mut self) -> Result<(), FsError> {
        self.file.flush().map_err(|_| FsError::Io)?;
        self.file.sync_data().map_err(|_| FsError::Io)
    }
}

#[derive(Debug)]
pub enum VfsError {
    Io(std::io::Error),
    Fs(FsError),
    NameTooLong,
}

impl std::fmt::Display for VfsError {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            VfsError::Io(error) => write!(formatter, "vfs io error: {error}"),
            VfsError::Fs(FsError::Unformatted) => write!(formatter, "vfs volume is not formatted"),
            VfsError::Fs(FsError::Io) => write!(formatter, "vfs device rejected a transfer"),
            VfsError::Fs(FsError::Corrupt) => {
                write!(formatter, "vfs metadata or payload is corrupt")
            }
            VfsError::Fs(FsError::NoSpace) => write!(formatter, "vfs volume has no free file slot"),
            VfsError::Fs(FsError::NameTooLong) => write!(formatter, "vfs file name is invalid"),
            VfsError::Fs(FsError::FileTooLarge) => {
                write!(formatter, "vfs file exceeds the slot size")
            }
            VfsError::Fs(FsError::BufferTooSmall) => {
                write!(formatter, "vfs read buffer is too small")
            }
            VfsError::Fs(FsError::NotFound) => write!(formatter, "vfs file was not found"),
            VfsError::Fs(FsError::Unsigned) => write!(formatter, "vfs file is unsigned"),
            VfsError::Fs(FsError::BadSignature) => {
                write!(formatter, "vfs file signature is invalid")
            }
            VfsError::NameTooLong => write!(formatter, "vfs file name is invalid"),
        }
    }
}

impl std::error::Error for VfsError {}

impl From<std::io::Error> for VfsError {
    fn from(error: std::io::Error) -> Self {
        VfsError::Io(error)
    }
}

impl From<FsError> for VfsError {
    fn from(error: FsError) -> Self {
        VfsError::Fs(error)
    }
}

/// A mounted VANTHEOR FS volume stored in one host file.
pub struct VfsVolume {
    device: FileBlockDevice,
    image: Image,
    path: PathBuf,
}

impl VfsVolume {
    /// Mounts `path`, formatting a blank image when it carries no filesystem.
    pub fn open(path: impl AsRef<Path>) -> Result<Self, VfsError> {
        let path = path.as_ref().to_path_buf();
        let mut device = FileBlockDevice::open(&path)?;
        let image = match mount(&mut device) {
            Ok(image) => image,
            Err(FsError::Unformatted) if device.metadata_is_blank()? => format(&mut device)?,
            Err(error) => return Err(VfsError::Fs(error)),
        };
        Ok(Self {
            device,
            image,
            path,
        })
    }

    pub fn path(&self) -> &Path {
        &self.path
    }

    /// Sector capacity of the backing device.
    pub fn sectors(&self) -> u64 {
        self.device.sectors()
    }

    /// Stored files as `(name, length)` pairs.
    pub fn list(&self) -> Vec<(String, usize)> {
        self.image
            .entries()
            .map(|entry| {
                (
                    String::from_utf8_lossy(&entry.path()[1..]).into_owned(),
                    entry.len,
                )
            })
            .collect()
    }

    pub fn contains(&self, name: &str) -> bool {
        file_path(name).is_ok_and(|path| self.image.find(path.as_bytes()).is_some())
    }

    /// Writes (or replaces) `name` with `data`.
    pub fn put(&mut self, name: &str, data: &[u8]) -> Result<(), VfsError> {
        let path = file_path(name)?;
        store_file(&mut self.device, &mut self.image, path.as_bytes(), data)?;
        Ok(())
    }

    /// Reads the whole file stored under `name`.
    pub fn get(&mut self, name: &str) -> Result<Vec<u8>, VfsError> {
        let path = file_path(name)?;
        let entry = *self
            .image
            .find(path.as_bytes())
            .ok_or(VfsError::Fs(FsError::NotFound))?;
        let mut buffer = vec![0u8; entry.len.max(1)];
        let length = read_file(&mut self.device, &self.image, path.as_bytes(), &mut buffer)?;
        buffer.truncate(length);
        Ok(buffer)
    }

    /// Deletes `name`.
    pub fn remove(&mut self, name: &str) -> Result<(), VfsError> {
        let path = file_path(name)?;
        remove_file(&mut self.device, &mut self.image, path.as_bytes())?;
        Ok(())
    }
}

fn file_path(name: &str) -> Result<String, VfsError> {
    if name.is_empty() || name.len() > MAX_NAME {
        return Err(VfsError::NameTooLong);
    }
    Ok(format!("/{name}"))
}

/// Stable per-origin file name inside a volume (fits [`MAX_NAME`]).
pub fn origin_file_name(origin: &str) -> String {
    format!("o-{:016x}", crate::hash64(origin.as_bytes()))
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::atomic::{AtomicU64, Ordering};

    fn temp_image() -> PathBuf {
        static COUNTER: AtomicU64 = AtomicU64::new(0);
        let id = COUNTER.fetch_add(1, Ordering::Relaxed);
        std::env::temp_dir().join(format!("vhe-vfs-{}-{id}.img", std::process::id()))
    }

    #[test]
    fn blank_image_is_formatted_and_persists_files() {
        let path = temp_image();
        {
            let mut volume = VfsVolume::open(&path).unwrap();
            assert!(volume.list().is_empty());
            volume.put("theme.css", b"body{color:red}").unwrap();
            volume.put("origin.txt", b"https://example.com").unwrap();
            assert_eq!(volume.list().len(), 2);
        }
        let mut volume = VfsVolume::open(&path).unwrap();
        assert_eq!(volume.get("theme.css").unwrap(), b"body{color:red}");
        assert!(volume.contains("origin.txt"));
        volume.put("theme.css", b"body{color:blue}").unwrap();
        assert_eq!(volume.get("theme.css").unwrap(), b"body{color:blue}");
        volume.remove("origin.txt").unwrap();
        assert!(!volume.contains("origin.txt"));
        assert_eq!(volume.list().len(), 1);
        std::fs::remove_file(&path).ok();
    }

    #[test]
    fn rejects_unsafe_names_and_missing_files() {
        let path = temp_image();
        let mut volume = VfsVolume::open(&path).unwrap();
        assert!(matches!(volume.put("", b"x"), Err(VfsError::NameTooLong)));
        let long = "a".repeat(MAX_NAME + 1);
        assert!(matches!(
            volume.put(&long, b"x"),
            Err(VfsError::NameTooLong)
        ));
        assert!(matches!(
            volume.get("missing"),
            Err(VfsError::Fs(FsError::NotFound))
        ));
        std::fs::remove_file(&path).ok();
    }

    #[test]
    fn unrecognized_filesystem_is_left_intact() {
        let path = temp_image();
        let mut contents = vec![0; MIN_SECTORS as usize * SECTOR];
        contents[..8].copy_from_slice(b"VTHRFS01");
        contents[8..12].copy_from_slice(&2u32.to_le_bytes());
        std::fs::write(&path, &contents).unwrap();

        assert!(matches!(
            VfsVolume::open(&path),
            Err(VfsError::Fs(FsError::Unformatted))
        ));
        assert_eq!(std::fs::read(&path).unwrap(), contents);
        std::fs::remove_file(path).unwrap();
    }

    #[test]
    fn origin_names_are_stable_and_fit_the_table() {
        let first = origin_file_name("https://example.com");
        assert_eq!(first, origin_file_name("https://example.com"));
        assert_ne!(first, origin_file_name("https://other.example"));
        assert!(first.len() <= MAX_NAME);
    }
}
