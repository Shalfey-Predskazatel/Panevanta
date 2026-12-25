use std::path::Path;
/// Win10 >= WebView2 120: allow the two AppContainer groups read/execute
/// access to the bundled browser files only. Never touch the system runtime.
pub fn prepare_fixed(dir:&Path) {
    use std::os::windows::process::CommandExt;
    use std::process::{Command,Stdio};
    let Some(windows)=std::env::var_os("SystemRoot") else{return};
    let system=Path::new(&windows).join("System32");
    let exe=system.join("icacls.exe");
    #[link(name="ntdll")]
    unsafe extern "system" {fn RtlGetVersion(version:*mut u32)->i32;}
    let mut info=[0u32;69];
    info[0]=276;
    if unsafe{RtlGetVersion(info.as_mut_ptr())}!=0 || info[3]>=22000{return}
    if !dir.join("msedgewebview2.exe").is_file(){return}
    let _=Command::new(exe).arg(dir)
        .args(["/grant:r","*S-1-15-2-1:(OI)(CI)(RX)","*S-1-15-2-2:(OI)(CI)(RX)"])
        .stdin(Stdio::null()).stdout(Stdio::null()).stderr(Stdio::null())
        .creation_flags(0x08000000).status();
}