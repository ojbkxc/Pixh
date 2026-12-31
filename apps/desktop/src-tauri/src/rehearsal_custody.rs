//! Shared exact private smoke root custody and cleanup.
#[cfg(windows)]
use std::time::Duration;
use std::{
    fs::{self, DirBuilder, Metadata},
    io,
    path::{Path, PathBuf},
};

// Exclusive temporary directory, never adopt an existing path. Validate
// same directory on cleanup; protects against accidental substitution,
// not a claim of hostile same-user filesystem containment.
pub(crate) struct Scratch {
    root: PathBuf,
    identity: Metadata,
}
fn ordinary(meta: &Metadata) -> bool {
    if !meta.is_dir() || meta.file_type().is_symlink() {
        return false;
    }
    #[cfg(unix)]
    {
        use std::os::unix::fs::MetadataExt;
        if meta.mode() & 0o077 != 0 {
            return false;
        }
    }
    #[cfg(windows)]
    {
        use std::os::windows::fs::MetadataExt;
        if meta.file_attributes() & 0x400 != 0 {
            return false;
        }
    }
    true
}
pub(crate) fn private_directory(path: &Path) -> io::Result<()> {
    let builder = DirBuilder::new();
    #[cfg(unix)]
    let builder = {
        use std::os::unix::fs::DirBuilderExt;
        let mut builder = builder;
        builder.mode(0o700);
        builder
    };
    builder.create(path)
}
impl Scratch {
    pub(crate) fn new() -> io::Result<Self> {
        let parent = std::env::temp_dir().canonicalize()?;
        for n in 0..100 {
            let root = parent.join(format!("pixh-native-smoke-{}-{n}", std::process::id()));
            match private_directory(&root) {
                Ok(()) => {
                    let identity = fs::symlink_metadata(&root)?;
                    if ordinary(&identity) {
                        return Ok(Self { root, identity });
                    }
                    return Err(io::Error::other("private smoke root refused"));
                }
                Err(e) if e.kind() == io::ErrorKind::AlreadyExists => {}
                Err(e) => return Err(e),
            }
        }
        Err(io::Error::other("private smoke root unavailable"))
    }
    pub(crate) fn root(&self) -> &Path {
        &self.root
    }
    fn verify_identity(&self, failure: fn(u8)) -> io::Result<()> {
        let current = fs::symlink_metadata(&self.root).map_err(|e| {
            failure(72);
            e
        })?;
        if !ordinary(&current) {
            failure(73);
            return Err(io::Error::other("private smoke root changed"));
        }
        let canonical = self.root.canonicalize().map_err(|e| {
            failure(74);
            e
        })?;
        if canonical != self.root {
            failure(75);
            return Err(io::Error::other("private smoke root changed"));
        }
        #[cfg(unix)]
        {
            use std::os::unix::fs::MetadataExt;
            if (current.dev(), current.ino()) != (self.identity.dev(), self.identity.ino()) {
                failure(76);
                return Err(io::Error::other("private smoke root changed"));
            }
        }
        #[cfg(windows)]
        {
            // Creation time detects accidental replacement using stable
            // Windows metadata, without claiming hostile-user containment.
            use std::os::windows::fs::MetadataExt;
            if current.creation_time() != self.identity.creation_time() {
                failure(76);
                return Err(io::Error::other("private smoke root changed"));
            }
        }
        #[cfg(not(any(unix, windows)))]
        let _ = &self.identity;
        Ok(())
    }

    pub(crate) fn finish(self, stage: fn(u8), failure: fn(u8)) -> io::Result<()> {
        #[cfg(not(windows))]
        let _ = stage;
        self.verify_identity(failure)?;
        // Preserve the colleague's bounded, Windows-only post-exit retry:
        // the WebView2 process may release its private file handles shortly
        // after destruction. Revalidate the exact owned root (including
        // creation time) on every retry. Never treat removal errors as proof.
        #[cfg(windows)]
        {
            let deadline = std::time::Instant::now() + Duration::from_secs(5);
            loop {
                match fs::remove_dir_all(&self.root) {
                    Ok(()) => break,
                    Err(err)
                        if matches!(err.raw_os_error(), Some(5 | 32 | 33 | 145))
                            && std::time::Instant::now() < deadline =>
                    {
                        stage(83); // still waiting for a known transient cleanup error
                        let remaining =
                            deadline.saturating_duration_since(std::time::Instant::now());
                        std::thread::sleep(Duration::from_millis(250).min(remaining));
                        self.verify_identity(failure)?;
                    }
                    Err(err) => {
                        failure(77);
                        match err.raw_os_error() {
                            Some(32 | 33) => failure(78), // sharing/lock violation
                            Some(5) => failure(79),       // access denied
                            Some(145) => failure(82),     // directory not empty
                            _ => {}
                        }
                        return Err(err);
                    }
                }
            }
        }
        #[cfg(not(windows))]
        fs::remove_dir_all(&self.root).map_err(|e| {
            failure(77);
            e
        })?;
        match fs::symlink_metadata(&self.root) {
            Err(e) if e.kind() == io::ErrorKind::NotFound => Ok(()),
            Ok(_) => {
                failure(80);
                Err(io::Error::other("private smoke cleanup incomplete"))
            }
            Err(e) => {
                failure(81);
                Err(e)
            }
        }
    }
}
