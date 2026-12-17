mod device_session;
use device_session::Store;
use std::{
    fs,
    os::unix::fs::{symlink, PermissionsExt},
    path::PathBuf,
};
fn main() {
    let folder = PathBuf::from(std::env::args().nth(1).unwrap());
    let store = Store::new(&folder).unwrap();
    let path = folder.join("device-session-v3/account");
    let fixture = b"synthetic-session-only-test-value";
    if cfg!(first) {
        assert!(store.read().unwrap().is_none());
        store.save(fixture).unwrap();
        assert_eq!(
            fs::metadata(&path).unwrap().permissions().mode() & 0o777,
            0o600
        );
        let disk = fs::read(&path).unwrap();
        assert!(!disk.windows(fixture.len()).any(|x| x == fixture));
        println!("PASS first process sealed session, private mode and no plaintext");
    } else {
        assert_eq!(store.read().unwrap().unwrap(), fixture);
        let prev = fs::read(&path).unwrap();
        store.save(fixture).unwrap();
        let mut changed = fs::read(&path).unwrap();
        assert_ne!(prev, changed);
        let i = changed.len() / 2;
        changed[i] ^= 1;
        fs::write(&path, changed).unwrap();
        assert!(store.read().is_err());
        store.save(b"test-rotated-session").unwrap();
        assert_eq!(store.read().unwrap().unwrap(), b"test-rotated-session");
        store.sign_out().unwrap();
        assert_eq!(
            store.read().unwrap_err().kind(),
            std::io::ErrorKind::NotConnected
        );
        fs::remove_file(&path).unwrap();
        let dummy = folder.join("dummy");
        fs::write(&dummy, b"unrelated").unwrap();
        symlink(&dummy, &path).unwrap();
        assert!(store.read().is_err());
        assert_eq!(fs::read(&dummy).unwrap(), b"unrelated");
        println!(
            "PASS second process restored, rotated, rejected tampering and symlinks, logged out"
        );
    }
}
