fn main() {
    println!("cargo:rustc-check-cfg=cfg(player_runtime)");
    println!("cargo:rustc-cfg=player_runtime");
    println!("cargo:rerun-if-changed=icons/icon.ico");
    tauri_build::build()
}
