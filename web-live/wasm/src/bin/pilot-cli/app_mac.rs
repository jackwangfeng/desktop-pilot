// stdin/stdout for the background app instance. LaunchServices needs paths,
// so use two owner-only pipes instead of storing task data in regular files.
use std::{
    fs::{self, DirBuilder, OpenOptions},
    io::{self, BufRead, BufReader, Write},
    os::unix::fs::DirBuilderExt,
    path::PathBuf,
    process::Command,
    sync::mpsc,
    time::Duration,
};

struct Pipes(PathBuf);
impl Drop for Pipes {
    fn drop(&mut self) {
        for p in ["in", "out"] {
            let _ = fs::remove_file(self.0.join(p));
        }
        let _ = fs::remove_dir(&self.0);
    }
}

pub fn run(args: &[String]) -> io::Result<()> {
    if super::native_pool::writable(args).is_err()
        && !matches!(args,[a] if a=="list_windows")
        && !matches!(args,[a,tail @ ..] if matches!(a.as_str(),"auto"|"web-only") && matches!(super::web_script::parse_args(tail),Ok((_,_,false))))
        && !matches!(args,[a,..] if a=="web" && super::web_script::parse_args(&args[1..]).is_ok())
    {
        return Err(io::Error::other(
            "expected --app list_windows or --app web XID [--write] session|script",
        ));
    }
    let exe = std::env::current_exe()?;
    let app = exe
        .ancestors()
        .nth(3)
        .filter(|p| {
            p.extension().is_some_and(|s| s == "app") && exe.ends_with("Contents/MacOS/pilot-cli")
        })
        .ok_or_else(|| io::Error::other("--app requires the bundled pilot-cli"))?;
    let mut nonce = [0; 16];
    getrandom::fill(&mut nonce).map_err(|_| io::Error::other("entropy_unavailable"))?;
    let dir = std::env::temp_dir().join(format!("dp-{:032x}", u128::from_ne_bytes(nonce)));
    DirBuilder::new().mode(0o700).create(&dir)?;
    let pipes = Pipes(dir);
    let input = pipes.0.join("in");
    let output = pipes.0.join("out");
    if !Command::new("/usr/bin/mkfifo")
        .args(["-m", "600"])
        .arg(&input)
        .arg(&output)
        .status()?
        .success()
    {
        return Err(io::Error::other("pipe_create_failed"));
    }
    let pin = OpenOptions::new().read(true).write(true).open(&input)?;
    let pout = OpenOptions::new().read(true).write(true).open(&output)?;
    let mut sink = OpenOptions::new().write(true).open(&input)?;
    let mut source = BufReader::new(fs::File::open(&output)?);
    let mut launch = Command::new("/usr/bin/open")
        .args(["-n", "-g", "-W", "--stdin"])
        .arg(input)
        .arg("--stdout")
        .arg(output)
        .arg(app)
        .args(["--args", "--pilot-web"])
        .args(args)
        .spawn()?;
    let (tx, rx) = mpsc::channel();
    std::thread::spawn(move || {
        let mut ready = String::new();
        if source.read_line(&mut ready).is_ok() && ready == "pilot-web-ready\n" {
            let _ = tx.send(source);
        }
    });
    let mut source = rx
        .recv_timeout(Duration::from_secs(10))
        .map_err(|_| io::Error::other("app_start_failed"))?;
    drop((pin, pout, pipes));
    std::thread::spawn(move || {
        let _ = io::copy(&mut io::stdin().lock(), &mut sink);
    });
    let mut line = String::new();
    let mut received = false;
    while source.read_line(&mut line)? != 0 {
        received = true;
        let mut out = io::stdout().lock();
        out.write_all(line.as_bytes())?;
        out.flush()?;
        line.clear();
    }
    if !launch.wait()?.success() || !received {
        return Err(io::Error::other("app_session_closed"));
    }
    Ok(())
}
