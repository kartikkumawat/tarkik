fn main() {
    let os = std::env::var("CARGO_CFG_TARGET_OS").unwrap_or_default();
    let sym = "tree_sitter_javascript";
    match os.as_str() {
        "windows" => println!("cargo:rustc-cdylib-link-arg=/EXPORT:{sym}"),
        "macos" => println!("cargo:rustc-cdylib-link-arg=-Wl,-exported_symbol,_{sym}"),
        "linux" => println!("cargo:rustc-cdylib-link-arg=-Wl,--export-dynamic-symbol={sym}"),
        _ => {}
    }
}
