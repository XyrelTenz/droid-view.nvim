//! POSIX shared memory. On Linux `shm_open("/x")` is exactly `/dev/shm/x`, so
//! ordinary files give the same objects without any `unsafe` mapping.

use std::fs::{self, File, OpenOptions};
use std::io::{self, Seek};
use std::os::unix::fs::OpenOptionsExt;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};

const DIR: &str = "/dev/shm";
const PREFIX: &str = "droidview";

static COUNTER: AtomicU64 = AtomicU64::new(0);

/// A shared-memory object that is unlinked when dropped.
#[derive(Debug)]
pub struct Shm {
    name: String,
    pub file: File,
}

impl Shm {
    pub fn create(size: u64) -> io::Result<Self> {
        let name = unique_name();
        let file = OpenOptions::new()
            .read(true)
            .write(true)
            .create_new(true)
            .mode(0o600)
            .open(Path::new(DIR).join(&name))?;
        let shm = Self { name, file };
        shm.file.set_len(size)?;
        Ok(shm)
    }

    pub fn path(&self) -> PathBuf {
        Path::new(DIR).join(&self.name)
    }

    /// Give the object another name, for a reader that unlinks what it opens.
    pub fn link(&self) -> io::Result<Link> {
        let link = Link { name: unique_name() };
        fs::hard_link(self.path(), link.path())?;
        Ok(link)
    }

    /// Replace this object's contents with the first `len` bytes of `src`.
    /// `sendfile` copies inside the kernel: one memcpy, no user-space buffer.
    pub fn copy_from(&self, src: &File, len: u64) -> io::Result<()> {
        (&self.file).rewind()?;
        let mut offset = 0u64;
        while offset < len {
            let left = (len - offset) as usize;
            let n = rustix::fs::sendfile(&self.file, src, Some(&mut offset), left)?;
            if n == 0 {
                return Err(io::ErrorKind::UnexpectedEof.into());
            }
        }
        Ok(())
    }
}

impl Drop for Shm {
    fn drop(&mut self) {
        let _ = fs::remove_file(self.path());
    }
}

/// A second name for a [`Shm`], unlinked when dropped.
#[derive(Debug)]
pub struct Link {
    name: String,
}

impl Link {
    fn path(&self) -> PathBuf {
        Path::new(DIR).join(&self.name)
    }

    /// Name as passed to `shm_open`.
    pub fn posix_name(&self) -> String {
        format!("/{}", self.name)
    }

    /// The Kitty protocol has the terminal unlink an object once it has read
    /// it, so a missing file means the frame was consumed.
    pub fn consumed(&self) -> bool {
        !self.path().exists()
    }
}

impl Drop for Link {
    fn drop(&mut self) {
        let _ = fs::remove_file(self.path());
    }
}

fn unique_name() -> String {
    let n = COUNTER.fetch_add(1, Ordering::Relaxed);
    format!("{PREFIX}-{}-{n}", std::process::id())
}

/// Remove objects left by daemons that were killed before they could clean up.
pub fn sweep_stale() {
    let Ok(entries) = fs::read_dir(DIR) else { return };
    for entry in entries.flatten() {
        let name = entry.file_name();
        let pid = name
            .to_str()
            .and_then(|n| n.strip_prefix(PREFIX)?.strip_prefix('-')?.split_once('-'))
            .and_then(|(pid, _)| pid.parse::<u32>().ok());
        if let Some(pid) = pid
            && !Path::new("/proc").join(pid.to_string()).exists()
        {
            let _ = fs::remove_file(entry.path());
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::{Read, Write};

    fn read(path: PathBuf) -> Vec<u8> {
        let mut got = Vec::new();
        File::open(path).unwrap().read_to_end(&mut got).unwrap();
        got
    }

    #[test]
    fn is_reusable_after_a_reader_unlinked_it() {
        let mut src = Shm::create(0).unwrap();
        let dst = Shm::create(300_000).unwrap();
        for round in 0..3u32 {
            let data: Vec<u8> = (0..300_000u32).map(|i| (i + round) as u8).collect();
            src.file.rewind().unwrap();
            src.file.write_all(&data).unwrap();
            dst.copy_from(&src.file, data.len() as u64).unwrap();
            let link = dst.link().unwrap();
            assert!(!link.consumed());
            assert!(read(link.path()) == data);
            fs::remove_file(link.path()).unwrap();
            assert!(link.consumed());
        }
    }

    #[test]
    fn leaves_nothing_behind() {
        let shm = Shm::create(1).unwrap();
        let link = shm.link().unwrap();
        let paths = [shm.path(), link.path()];
        drop((shm, link));
        assert!(paths.iter().all(|p| !p.exists()));
    }

    #[test]
    fn sweeps_only_dead_owners() {
        let dead = Path::new(DIR).join(format!("{PREFIX}-4294967295-0"));
        fs::write(&dead, b"x").unwrap();
        let live = Shm::create(1).unwrap();
        sweep_stale();
        assert!(!dead.exists());
        assert!(live.path().exists());
    }
}
