//! Offline level generation shares the desktop implementation and file format.
#[allow(dead_code)]
#[path = "../../../crates/studio-core/src/levelgen/mod.rs"]
mod levelgen;

use std::ffi::{c_char, CString};
use std::ptr;

fn layout(mode: u32, width: u32, height: u32, seed: u32, density: u32) -> Option<CString> {
    if !(24..=96).contains(&width) || !(24..=96).contains(&height) || density > 200 {
        return None;
    }
    let kind = *levelgen::LevelKind::ALL.get(mode as usize)?;
    let mut params = levelgen::GenParams::new(kind, width as usize, height as usize, seed.into());
    params.enemy_density = Some(density as f32 / 100.);
    let result = levelgen::generate(&params).ok()?;
    if !result.validation.ok { return None; }
    CString::new(serde_json::to_vec_pretty(&result).ok()?).ok()
}

/// Returns an owned, nul-terminated layout or null if validation failed.
#[no_mangle]
pub extern "C" fn mags_layout(mode: u32, width: u32, height: u32, seed: u32, density: u32) -> *mut c_char {
    std::panic::catch_unwind(|| layout(mode, width, height, seed, density))
        .ok().flatten().map_or(ptr::null_mut(), CString::into_raw)
}

/// # Safety
/// Pass null or the unique, unchanged pointer returned by mags_layout exactly once.
#[no_mangle]
pub unsafe extern "C" fn mags_layout_free(value: *mut c_char) {
    if !value.is_null() {
        drop(unsafe { CString::from_raw(value) });
    }
}

#[cfg(test)]
mod checks {
    use super::*;

    #[test]
    fn desktop_seed_and_round_trip() {
        for mode in 0..4 {
            let p = mags_layout(mode, 48, 32, 42, 100);
            assert!(!p.is_null(), "mode {mode}");
            let data = unsafe { std::ffi::CStr::from_ptr(p) }.to_bytes();
            let map: levelgen::Layout = serde_json::from_slice(data).unwrap();
            assert_eq!(map.seed, 42);
            assert_eq!(map.kind, levelgen::LevelKind::ALL[mode as usize]);
            assert!(map.validation.ok);
            if mode == 0 { assert_eq!(map.rooms.len(), 14); }
            unsafe { mags_layout_free(p) };
        }
    }

    #[test]
    fn invalid_arguments_cannot_allocate_large_boards() {
        assert!(mags_layout(4, 48, 32, 42, 100).is_null());
        assert!(mags_layout(1, 0, 0, 0, 0).is_null());
        assert!(mags_layout(1, u32::MAX, 40, 0, 0).is_null());
        assert!(mags_layout(0, 48, 32, 0, u32::MAX).is_null());
    }
}
