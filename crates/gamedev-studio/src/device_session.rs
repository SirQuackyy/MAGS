//! Private, device-bound storage for the Mac account session. Always called
//! under account-refresh.lock. Never place cleartext in a temporary file.
use std::{
    fs::{self, OpenOptions},
    io::{self, Read, Write},
    os::unix::fs::{DirBuilderExt, MetadataExt, OpenOptionsExt},
    path::{Path, PathBuf},
};

const LIMIT: usize = 262_144;
const LOGGED_OUT: &[u8] = b"MAGS signed out v3\n";
const NO_FOLLOW: i32 = 0x100; // Darwin O_NOFOLLOW
unsafe extern "C" {
    fn mags_device_session(
        seal: i32,
        bytes: *const u8,
        len: usize,
        out: *mut u8,
        capacity: usize,
    ) -> isize;
    fn geteuid() -> u32;
}

fn transform(clear_to_sealed: bool, bytes: &[u8]) -> io::Result<Vec<u8>> {
    let mut out = vec![0u8; LIMIT];
    // SAFETY: Swift borrows these disjoint buffers synchronously and checks
    // both lengths. No pointers are retained across this call.
    let used = unsafe {
        mags_device_session(
            clear_to_sealed as i32,
            bytes.as_ptr(),
            bytes.len(),
            out.as_mut_ptr(),
            out.len(),
        )
    };
    if used <= 0 || used as usize > out.len() {
        return Err(io::Error::other(
            "Cannot access this Mac's Secure Enclave session",
        ));
    }
    out.truncate(used as usize);
    Ok(out)
}

pub(crate) struct Store(PathBuf);
impl Store {
    pub(crate) fn new(config: &Path) -> io::Result<Self> {
        let path = config.join("device-session-v3");
        match fs::DirBuilder::new().mode(0o700).create(&path) {
            Err(e) if e.kind() != io::ErrorKind::AlreadyExists => return Err(e),
            _ => {}
        }
        let m = fs::symlink_metadata(&path)?;
        // SAFETY: geteuid has no parameters and cannot fail.
        if !m.is_dir() || m.uid() != unsafe { geteuid() } || m.mode() & 0o077 != 0 {
            return Err(io::Error::other("Unsafe Mac session folder"));
        }
        Ok(Self(path))
    }

    pub(crate) fn read(&self) -> io::Result<Option<Vec<u8>>> {
        let f = match OpenOptions::new()
            .read(true)
            .custom_flags(NO_FOLLOW)
            .open(self.0.join("account"))
        {
            Ok(f) => f,
            Err(e) if e.kind() == io::ErrorKind::NotFound => return Ok(None),
            Err(e) => return Err(e),
        };
        let m = f.metadata()?;
        if !m.is_file()
            || m.uid() != unsafe { geteuid() }
            || m.mode() & 0o077 != 0
            || m.nlink() != 1
        {
            return Err(io::Error::other("Unsafe Mac session file"));
        }
        let mut data = vec![];
        f.take(LIMIT as u64 + 1).read_to_end(&mut data)?;
        if data == LOGGED_OUT {
            return Err(io::Error::new(io::ErrorKind::NotConnected, "Signed out"));
        }
        transform(false, &data).map(Some)
    }

    fn replace(&self, data: &[u8]) -> io::Result<()> {
        let tmp = self.0.join(format!(
            "pending-{}-{}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap_or_default()
                .as_nanos()
        ));
        let mut f = OpenOptions::new()
            .write(true)
            .create_new(true)
            .mode(0o600)
            .open(&tmp)?;
        let result = (|| {
            f.write_all(data)?;
            f.sync_all()?;
            fs::rename(&tmp, self.0.join("account"))?;
            fs::File::open(&self.0)?.sync_all()
        })();
        if result.is_err() {
            let _ = fs::remove_file(tmp);
        }
        result
    }

    pub(crate) fn save(&self, clear: &[u8]) -> io::Result<()> {
        let sealed = transform(true, clear)?;
        if transform(false, &sealed)? != clear {
            return Err(io::Error::other("Could not verify the encrypted session"));
        }
        self.replace(&sealed)
    }

    // A tombstone prevents a legacy login from coming back after logout.
    pub(crate) fn sign_out(&self) -> io::Result<()> {
        self.replace(LOGGED_OUT)
    }
}
