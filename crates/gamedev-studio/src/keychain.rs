//! The macOS keyring backend uses SecKeychainFindGenericPassword. Its
//! interactive default can block a launch agent behind a modal login prompt.
//! This changes only this process's UI policy. It never unlocks the keychain,
//! edits an item's access list or treats a denial as a successful lookup.
use anyhow::{ensure, Result};

#[link(name = "Security", kind = "framework")]
unsafe extern "C" {
    fn SecKeychainGetUserInteractionAllowed(enabled: *mut u8) -> i32;
    fn SecKeychainSetUserInteractionAllowed(enabled: u8) -> i32;
}

pub(crate) fn unattended() -> Result<()> {
    // SAFETY: Boolean is UInt8 in the macOS C ABI. There are no pointers.
    let status = unsafe { SecKeychainSetUserInteractionAllowed(0) };
    ensure!(status == 0, "Cannot enable silent Keychain access ({status})");
    Ok(())
}

pub(crate) struct SilentAccess(u8);
impl SilentAccess {
    // Account operations hold GUARD across this scope. A worker starts with
    // interaction disabled, so dropping the guard cannot re-enable prompts.
    pub(crate) fn begin() -> Result<Self> {
        let mut before = 0;
        // SAFETY: 'before' is a writable Boolean for the duration of the call.
        let status = unsafe { SecKeychainGetUserInteractionAllowed(&mut before) };
        ensure!(status == 0, "Cannot check Keychain interaction policy ({status})");
        unattended()?;
        Ok(Self(before))
    }
}
impl Drop for SilentAccess {
    fn drop(&mut self) {
        // SAFETY: Restore only the caller's previous process-local setting.
        unsafe { SecKeychainSetUserInteractionAllowed(self.0); }
    }
}
