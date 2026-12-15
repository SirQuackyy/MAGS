fn main() {
    println!("cargo:rerun-if-changed=native/movie.m");
    if std::env::var("CARGO_CFG_TARGET_OS").as_deref() == Ok("macos") {
        cc::Build::new()
            .file("native/movie.m")
            .flag("-fobjc-arc")
            .compile("mags_movie");
        for name in ["Foundation", "AVFoundation", "CoreMedia", "CoreGraphics"] {
            println!("cargo:rustc-link-lib=framework={name}");
        }
    }
}
