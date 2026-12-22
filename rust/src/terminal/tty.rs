//! Finding the terminal that hosts Neovim, which knows the size of a cell.
//!
//! Neovim's core runs in a child process of its TUI and our stdio is the RPC
//! pipe, so `/dev/tty` is not usable here. The TUI's own descriptors are.

use std::fs::{self, File, OpenOptions};
use std::os::unix::fs::{FileTypeExt, OpenOptionsExt};
use std::path::{Path, PathBuf};

use anyhow::{Context, Result, bail};
use rustix::fs::OFlags;

use crate::layout::Cell;

pub struct Tty {
    file: File,
    pub path: PathBuf,
}

impl Tty {
    /// Open `path`, or the terminal of `ui_pid`, or that of our nearest ancestor.
    pub fn open(path: Option<&str>, ui_pid: Option<u32>) -> Result<Self> {
        let path = match path {
            Some(p) => PathBuf::from(p),
            None => ui_pid
                .into_iter()
                .chain(ancestors())
                .find_map(tty_of)
                .context("could not find the terminal running Neovim; set `tty` in setup()")?,
        };
        let file = OpenOptions::new()
            .read(true)
            .custom_flags((OFlags::NONBLOCK | OFlags::NOCTTY).bits() as i32)
            .open(&path)
            .with_context(|| format!("opening terminal {}", path.display()))?;
        if !rustix::termios::isatty(&file) {
            bail!("{} is not a terminal", path.display());
        }
        Ok(Self { file, path })
    }

    /// Cell size from TIOCGWINSZ; `None` if the terminal reports no pixel size.
    pub fn cell(&self) -> Option<Cell> {
        let ws = rustix::termios::tcgetwinsize(&self.file).ok()?;
        (ws.ws_xpixel > 0 && ws.ws_ypixel > 0 && ws.ws_col > 0 && ws.ws_row > 0).then(|| Cell {
            w: ws.ws_xpixel as f64 / ws.ws_col as f64,
            h: ws.ws_ypixel as f64 / ws.ws_row as f64,
        })
    }
}

fn tty_of(pid: u32) -> Option<PathBuf> {
    [1, 0, 2].into_iter().find_map(|fd| {
        let target = fs::read_link(format!("/proc/{pid}/fd/{fd}")).ok()?;
        let is_tty = target.starts_with("/dev/pts") || target.starts_with("/dev/tty");
        (is_tty && is_char_device(&target)).then_some(target)
    })
}

fn is_char_device(path: &Path) -> bool {
    fs::metadata(path).is_ok_and(|m| m.file_type().is_char_device())
}

fn ancestors() -> impl Iterator<Item = u32> {
    std::iter::successors(Some(std::os::unix::process::parent_id()), |pid| {
        let stat = fs::read_to_string(format!("/proc/{pid}/stat")).ok()?;
        // The command name may contain spaces or parentheses; fields resume after the last ')'.
        let ppid = stat.rsplit_once(") ")?.1.split(' ').nth(1)?.parse().ok()?;
        (ppid > 1).then_some(ppid)
    })
}
