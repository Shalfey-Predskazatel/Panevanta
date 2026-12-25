use std::{fs, path::Path};
fn copy(src:&Path,to:&Path){
    fs::create_dir_all(to).unwrap();
    for e in fs::read_dir(src).unwrap(){
        let e=e.unwrap();
        let dest=to.join(e.file_name());
        if e.file_type().unwrap().is_dir(){copy(&e.path(),&dest)}
        else{fs::copy(e.path(),dest).unwrap();}
    }
}
fn main(){
    fs::create_dir_all("icons").unwrap();
    fs::copy("../icons/icon.ico","icons/icon.ico").unwrap();
    for (input,out) in [("../ui","ui/screen"),("../player/ui","ui/player"),("../installer/ui","ui/setup")]{
        println!("cargo:rerun-if-changed={input}");
        copy(Path::new(input),Path::new(out));
    }
    let js=fs::read_to_string("ui/setup/setup.js").unwrap();
    fs::write("ui/setup/setup.js",js.replace("const t=window.__TAURI__","const t=undefined")).unwrap();
    println!("cargo:rerun-if-changed=cover.html");
    fs::copy("cover.html","ui/index.html").unwrap();
    tauri_build::build()
}