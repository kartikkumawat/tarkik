//! Build script for `tarkik-core`.
//!
//! Captures the Cargo target triple at compile time so offline artifact
//! verification can match `inner/<target_triple>/<filename>` entries in
//! `SHA256SUMS.txt`.

fn main() {
    println!("cargo:rerun-if-env-changed=TARGET");
    println!(
        "cargo:rustc-env=TARKIK_TARGET_TRIPLE={}",
        std::env::var("TARGET").expect("TARGET environment variable must be set by Cargo")
    );
}
