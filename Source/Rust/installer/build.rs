fn main() {
    println!("cargo:rerun-if-env-changed=TAURI_CONFIG");
    println!("cargo:rerun-if-changed=icons");
    println!("cargo:rerun-if-changed=ui");
    tauri_build::build()
}