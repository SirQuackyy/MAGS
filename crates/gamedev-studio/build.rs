use std::{env, path::PathBuf, process::Command};

fn main() {
    println!("cargo:rerun-if-changed=DeviceSession.swift");
    if env::var("CARGO_CFG_TARGET_OS").as_deref() != Ok("macos") {
        return;
    }
    let arch = match env::var("CARGO_CFG_TARGET_ARCH").unwrap().as_str() {
        "aarch64" => "arm64",
        "x86_64" => "x86_64",
        _ => panic!("Unsupported macOS architecture"),
    };
    let out = PathBuf::from(env::var_os("OUT_DIR").unwrap());
    let status = Command::new("xcrun")
        .args([
            "swiftc",
            "-O",
            "-parse-as-library",
            "-emit-library",
            "-static",
            "-module-name",
            "MagsDeviceSession",
            "-target",
            &format!("{arch}-apple-macosx12.0"),
            "DeviceSession.swift",
            "-o",
        ])
        .arg(out.join("libMagsDeviceSession.a"))
        .status()
        .expect("Run the macOS Swift compiler");
    assert!(
        status.success(),
        "Secure Enclave session library failed to build"
    );
    let compiler = Command::new("xcrun")
        .args(["--find", "swiftc"])
        .output()
        .unwrap();
    assert!(compiler.status.success());
    let tool = PathBuf::from(String::from_utf8(compiler.stdout).unwrap().trim());
    let runtime = tool
        .parent()
        .unwrap()
        .parent()
        .unwrap()
        .join("lib/swift/macosx");
    println!("cargo:rustc-link-search=native={}", out.display());
    println!("cargo:rustc-link-search=native={}", runtime.display());
    println!("cargo:rustc-link-search=native=/usr/lib/swift");
    println!("cargo:rustc-link-lib=static=MagsDeviceSession");
}
