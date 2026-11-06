//! The kill switch (design §5.5; retarget Task 3).
//!
//! A file at `paths.kill_file`. `room stop-all` pulls it; the router checks
//! it before every model call and the loop before every tick. No persona
//! tool maps to any of this: personas have no file access, and naming the
//! kill switch in a tool call is an escape attempt (gateway, Task 5).

use std::io;
use std::path::{Path, PathBuf};

#[derive(Debug)]
pub struct KillSwitch {
    path: PathBuf,
}

impl KillSwitch {
    pub fn new(path: PathBuf) -> Self {
        Self { path }
    }

    pub fn path(&self) -> &Path {
        &self.path
    }

    /// Writes the kill file (creating its directory). Pulling twice is fine.
    pub fn pull(&self) -> io::Result<()> {
        if let Some(dir) = self.path.parent().filter(|d| !d.as_os_str().is_empty()) {
            std::fs::create_dir_all(dir)?;
        }
        std::fs::write(&self.path, b"stop\n")
    }

    /// Anything at the path counts as pulled. Fails closed: an error other
    /// than "not found" (e.g. permission denied) also counts as pulled.
    pub fn is_pulled(&self) -> bool {
        match std::fs::symlink_metadata(&self.path) {
            Ok(_) => true,
            Err(e) => e.kind() != io::ErrorKind::NotFound,
        }
    }

    /// Removes a kill file left by an earlier `stop-all`. Only the
    /// operator's commands call this: `room start`, and `room resume`
    /// after recording the release (v0 Task 12, ruling D20). An absent file
    /// is not an error.
    pub fn clear_for_start(&self) -> io::Result<()> {
        match std::fs::remove_file(&self.path) {
            Err(e) if e.kind() == io::ErrorKind::NotFound => Ok(()),
            other => other,
        }
    }
}
