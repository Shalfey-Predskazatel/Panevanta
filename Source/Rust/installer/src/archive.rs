use crate::{APP, ErrorText, R, UNINSTALL};
use flate2::read::DeflateDecoder;
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use std::{
    collections::HashSet,
    fs::{self, File},
    io::{self, BufReader, Read, Seek, SeekFrom, Write},
    path::Path,
};

#[derive(Serialize, Deserialize, Clone)]
pub struct Entry {
    pub name: String,
    pub offset: u64,
    pub packed: u64,
    pub size: u64,
    pub hash: String,
}
#[derive(Serialize, Deserialize, Clone)]
pub struct Package {
    pub app: String,
    pub version: String,
    pub stub: u64,
    pub remove: bool,
    pub files: Vec<Entry>,
}
const CORRUPT: &str = "Не удалось проверить установщик. Скачайте файл ещё раз.";
fn hex(hash: Sha256) -> String {
    hash.finalize()
        .iter()
        .map(|byte| format!("{byte:02x}"))
        .collect()
}
fn safe_name(name: &str) -> bool {
    !name.is_empty()
        && name.len() < 220
        && !name.contains(['\\', ':', '*', '?', '"', '>', '<', '|', '\0'])
        && name
            .split('/')
            .all(|s| !s.is_empty() && !s.ends_with(['.', ' ']))
        && (name.starts_with("Dependencies/")
            || name.starts_with("Player/")
            || name.starts_with("Licenses/")
            || name == format!("{APP}.exe")
            || matches!(
                name,
                "README.txt"
                    | "README.ru.txt"
                    | "Panevanta.Native.dll"
                    | "Panevanta.NR.dll"
                    | "vcruntime140.dll"
                    | "vcruntime140_1.dll"
                    | "msvcp140.dll"
            ))
}
impl Package {
    pub fn load(exe: &Path) -> R<Self> {
        let mut f = File::open(exe).msg()?;
        let trailer = f.seek(SeekFrom::End(-44)).map_err(|_| CORRUPT)?;
        let mut tail = [0u8; 44];
        f.read_exact(&mut tail).msg()?;
        let n = u32::from_le_bytes(tail[32..36].try_into().unwrap()) as u64;
        if &tail[36..] != b"RTXPKG10" || n > 4 * 1024 * 1024 || n >= trailer {
            return Err(CORRUPT.into());
        }
        let metadata = trailer - n;
        f.seek(SeekFrom::Start(metadata)).msg()?;
        let mut bytes = vec![0u8; n as usize];
        f.read_exact(&mut bytes).msg()?;
        if Sha256::digest(&bytes)[..] != tail[..32] {
            return Err(CORRUPT.into());
        }
        let p: Self = serde_json::from_slice(&bytes).map_err(|_| CORRUPT)?;
        if p.app != APP
            || p.files.is_empty()
            || p.stub > metadata
            || p.stub < 1024
            || p.files.len() > 12000
            || p.version.len() > 40
        {
            return Err(CORRUPT.into());
        }
        let mut names = HashSet::new();
        let mut end = p.stub;
        for e in &p.files {
            if !safe_name(&e.name)
                || !names.insert(e.name.to_lowercase())
                || e.size > 2_000_000_000
                || e.offset != end
                || e.hash.len() != 64
                || e.packed == 0
            {
                return Err(CORRUPT.into());
            }
            end = end.checked_add(e.packed).ok_or(CORRUPT)?;
        }
        if (!p.remove && end != metadata)
            || (p.remove && metadata != p.stub)
            || !names.contains(&format!("{APP}.exe").to_lowercase())
        {
            return Err(CORRUPT.into());
        }
        Ok(p)
    }

    pub fn size(&self) -> u64 {
        self.files.iter().map(|f| f.size).sum::<u64>() + self.stub
    }

    pub fn uninstaller(&self, exe: &Path, folder: &Path) -> R<()> {
        let mut src = File::open(exe).msg()?.take(self.stub);
        let mut out = File::create_new(folder.join(UNINSTALL)).msg()?;
        if io::copy(&mut src, &mut out).msg()? != self.stub {
            return Err(CORRUPT.into());
        }
        let mut meta = self.clone();
        meta.remove = true;
        let data = serde_json::to_vec(&meta).msg()?;
        out.write_all(&data).msg()?;
        out.write_all(&Sha256::digest(&data)).msg()?;
        out.write_all(&(data.len() as u32).to_le_bytes()).msg()?;
        out.write_all(b"RTXPKG10").msg()?;
        out.sync_all().msg()
    }

    // Stream the selected entries. No temporary archive, network or external unzipper.
    pub fn extract(
        &self,
        exe: &Path,
        folder: Option<&Path>,
        web_only: bool,
        mut tick: impl FnMut(u64, &str) -> R<()>,
    ) -> R<()> {
        if self.remove {
            return Err(CORRUPT.into());
        }
        let mut input = File::open(exe).msg()?;
        let mut buf = vec![0u8; 512 * 1024];
        let mut count = 0;
        for e in &self.files {
            if web_only && !e.name.starts_with("Dependencies/WebView2/") {
                continue;
            }
            tick(count, &e.name)?;
            let mut out = if let Some(root) = folder {
                let file = root.join(&e.name);
                fs::create_dir_all(file.parent().unwrap()).msg()?;
                Some(File::create_new(file).msg()?)
            } else {
                None
            };
            input.seek(SeekFrom::Start(e.offset)).msg()?;
            let mut dec = DeflateDecoder::new(BufReader::with_capacity(
                256 * 1024,
                (&mut input).take(e.packed),
            ));
            let mut hash = Sha256::new();
            let mut size = 0;
            loop {
                let n = dec.read(&mut buf).map_err(|_| CORRUPT)?;
                if n == 0 {
                    break;
                }
                size += n as u64;
                if size > e.size {
                    return Err(CORRUPT.into());
                }
                hash.update(&buf[..n]);
                if let Some(file) = out.as_mut() {
                    file.write_all(&buf[..n]).msg()?;
                }
                count += n as u64;
                tick(count, &e.name)?;
            }
            if size != e.size || dec.total_in() != e.packed || hex(hash) != e.hash {
                return Err(format!("{CORRUPT} ({})", e.name));
            }
        }
        Ok(())
    }
}
pub fn matches_file(path: &Path, e: &Entry) -> bool {
    let Ok(mut f) = File::open(path) else {
        return false;
    };
    if f.metadata().map_or(true, |s| s.len() != e.size) {
        return false;
    }
    let mut sha = Sha256::new();
    let mut b = vec![0u8; 256 * 1024];
    loop {
        match f.read(&mut b) {
            Ok(0) => break,
            Ok(n) => sha.update(&b[..n]),
            Err(_) => return false,
        }
    }
    hex(sha) == e.hash
}

#[test]
fn boundaries() {
    for n in [
        "../settings",
        "Dependencies/../oops",
        "Player/a:b",
        "Player//root",
        "Licenses/..",
        "C:/x",
        "Program.txt",
        "settings/user.json",
    ] {
        assert!(!safe_name(n))
    }
    assert!(safe_name("Dependencies/WebView2/Locales/ru.pak"))
}
