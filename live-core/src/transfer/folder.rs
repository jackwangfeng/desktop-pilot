// A ZIP32 (store only) keeps folders compatible with file2 receivers. There is
// intentionally no extraction code on the receiving side.
use super::*;
use flate2::Crc;

const MAX_ENTRIES: usize = 10000;
const MAX_SIZE: u64 = 2 << 30;

struct Scratch(PathBuf);
impl Drop for Scratch {
    fn drop(&mut self) {
        let _ = fs::remove_dir(&self.0);
    }
}

pub(super) fn send(job: &Transfer, ip: Ipv4Addr, folder: &Path, priority: bool) -> Result<()> {
    if !folder.is_absolute() || !fs::symlink_metadata(folder).is_ok_and(|m| m.is_dir()) {
        return Err(BAD);
    }
    let name = format!(
        "{}.zip",
        folder.file_name().and_then(|v| v.to_str()).ok_or(BAD)?
    );
    valid_name(&name)?;
    let temp = std::env::temp_dir();
    if temp
        .canonicalize()
        .map_err(|_| IO)?
        .starts_with(folder.canonicalize().map_err(|_| IO)?)
    {
        return Err("folder");
    }
    let path = temp.join(format!(
        "pilot-folder-{:016x}",
        getrandom::u64().map_err(|_| IO)?
    ));
    let builder = &mut fs::DirBuilder::new();
    #[cfg(unix)]
    {
        use std::os::unix::fs::DirBuilderExt;
        builder.mode(0o700);
    }
    builder.create(&path).map_err(|_| IO)?;
    let scratch = Scratch(path);
    let archive = scratch.0.join(name);
    let output = File::create_new(&archive).map_err(|_| IO)?;
    job.lock().status = json!({"phase":"packing"});
    let result = pack(job, folder, output).and_then(|_| job.send(ip, &archive, priority));
    let _ = fs::remove_file(&archive);
    result
}

fn u16le(b: &mut Vec<u8>, x: u16) {
    b.extend_from_slice(&x.to_le_bytes())
}
fn u32le(b: &mut Vec<u8>, x: u32) {
    b.extend_from_slice(&x.to_le_bytes())
}

fn pack(job: &Transfer, folder: &Path, mut out: File) -> Result<()> {
    let mut central = Vec::new();
    let mut todo = vec![(folder.to_owned(), String::new(), 0)];
    let mut count = 0u16;
    let mut bytes = [0u8; CHUNK];
    while let Some((path, parent, depth)) = todo.pop() {
        job.check()?;
        let meta = path.symlink_metadata().map_err(|_| IO)?;
        let component = path.file_name().and_then(|s| s.to_str()).ok_or("folder")?;
        #[cfg(windows)]
        {
            use std::os::windows::fs::MetadataExt;
            if meta.file_attributes() & 0x400 != 0 {
                return Err("folder");
            }
            if depth > 0 && meta.file_attributes() & 6 != 0 {
                continue;
            }
        }
        if depth > 0 && component.starts_with('.') {
            continue;
        }
        valid_name(component).map_err(|_| "folder")?;
        let mut name = parent + component;
        if name.len() > 1024 || depth > 32 || (!meta.is_dir() && !meta.is_file()) {
            return Err("folder");
        }
        count += 1;
        if meta.is_dir() {
            name.push('/');
            for entry in fs::read_dir(&path).map_err(|_| IO)? {
                job.check()?;
                if todo.len() + count as usize >= MAX_ENTRIES {
                    return Err("folder");
                }
                todo.push((entry.map_err(|_| IO)?.path(), name.clone(), depth + 1));
            }
        }
        let len = if meta.is_dir() { 0 } else { meta.len() };
        let offset = out.stream_position().map_err(|_| IO)?;
        if len > MAX_SIZE || offset + len + 30 + name.len() as u64 > MAX_SIZE {
            return Err("folder");
        }
        let mut header = Vec::new();
        u16le(&mut header, 20);
        u16le(&mut header, 1 << 11); // UTF-8
        u16le(&mut header, 0); // uncompressed
        u16le(&mut header, 0);
        u16le(&mut header, 33); // 1980-01-01
        u32le(&mut header, 0); // patched CRC
        u32le(&mut header, len as u32);
        u32le(&mut header, len as u32);
        u16le(&mut header, name.len() as u16);
        u16le(&mut header, 0);
        out.write_all(b"PK\x03\x04")
            .and_then(|_| out.write_all(&header))
            .and_then(|_| out.write_all(name.as_bytes()))
            .map_err(|_| IO)?;
        if meta.is_file() {
            let mut file = File::open(&path).map_err(|_| IO)?;
            let mut crc = Crc::new();
            let mut left = len;
            while left > 0 {
                job.check()?;
                let buf = &mut bytes[..left.min(CHUNK as u64) as usize];
                file.read_exact(buf).map_err(|_| "changed")?;
                crc.update(buf);
                out.write_all(buf).map_err(|_| IO)?;
                left -= buf.len() as u64;
            }
            if file.read(&mut bytes[..1]).map_err(|_| IO)? != 0
                || file.metadata().map_err(|_| IO)?.modified().ok() != meta.modified().ok()
            {
                return Err("changed");
            }
            let check = crc.sum().to_le_bytes();
            header[10..14].copy_from_slice(&check);
            out.seek(SeekFrom::Start(offset + 14))
                .and_then(|_| out.write_all(&check))
                .and_then(|_| out.seek(SeekFrom::End(0)))
                .map_err(|_| IO)?;
        }
        central.extend_from_slice(b"PK\x01\x02");
        u16le(&mut central, 20);
        central.extend_from_slice(&header);
        central.extend_from_slice(&[0; 6]);
        u32le(&mut central, if meta.is_dir() { 16 } else { 0 });
        u32le(&mut central, offset as u32);
        central.extend_from_slice(name.as_bytes());
    }
    let offset = out.stream_position().map_err(|_| IO)?;
    let size = central.len();
    if offset + size as u64 + 22 > MAX_SIZE {
        return Err("folder");
    }
    central.extend_from_slice(b"PK\x05\x06\0\0\0\0");
    u16le(&mut central, count);
    u16le(&mut central, count);
    u32le(&mut central, size as u32);
    u32le(&mut central, offset as u32);
    u16le(&mut central, 0);
    out.write_all(&central).map_err(|_| IO)
}

#[cfg(all(test, unix))]
mod tests {
    use super::*;
    #[test]
    fn folder_fidelity_and_link_rejection() {
        let d = std::env::temp_dir().join(format!("pilot-zip-test-{}", getrandom::u64().unwrap()));
        let src = d.join("示例");
        fs::create_dir_all(src.join("empty")).unwrap();
        fs::write(src.join("x.txt"), b"hello").unwrap();
        fs::write(src.join(".secret"), b"password").unwrap();
        let path = d.join("x.zip");
        let make = || pack(&Transfer::default(), &src, File::create(&path).unwrap());
        make().unwrap();
        let bytes = fs::read(&path).unwrap();
        assert_eq!(&bytes[..4], b"PK\x03\x04");
        assert_eq!(
            &bytes[bytes.len() - 12..bytes.len() - 10],
            &3u16.to_le_bytes()
        );
        assert!(!bytes.windows(8).any(|x| x == b"password"));
        if let Ok(status) = std::process::Command::new("unzip")
            .arg("-tqq")
            .arg(&path)
            .status()
        {
            assert!(status.success());
        }
        std::os::unix::fs::symlink(&path, src.join("link")).unwrap();
        assert_eq!(make(), Err("folder"));
        fs::remove_dir_all(d).unwrap();
    }
}
