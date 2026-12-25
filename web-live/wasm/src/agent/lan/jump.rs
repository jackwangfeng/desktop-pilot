//! One OpenSSH stdio forward per TLS connection. No listening port,
//! shell command, shared ControlMaster, or credentials in process arguments.
use super::{Duration, SocketAddrV4, io};
use std::{
    io::{Read, Write},
    os::{fd::OwnedFd, unix::net::UnixStream},
    process::{Child, Command, Stdio},
};

pub(super) struct Jump {
    pipe: UnixStream,
    child: Child,
}
impl Jump {
    pub(super) fn open(alias: &str, addr: SocketAddrV4, timeout: Duration) -> io::Result<Self> {
        if alias.is_empty()
            || alias.starts_with('-')
            || alias.len() > 255
            || !alias
                .bytes()
                .all(|b| b.is_ascii_alphanumeric() || b"._-".contains(&b))
        {
            return Err(io::Error::other("expected a trusted SSH host alias"));
        }
        let (pipe, peer) = UnixStream::pair()?;
        pipe.set_read_timeout(Some(timeout))?;
        pipe.set_write_timeout(Some(timeout))?;
        let child = Command::new("ssh")
            .args([
                "-T",
                "-S",
                "none",
                "-oBatchMode=yes",
                "-oStrictHostKeyChecking=yes",
                "-oForwardAgent=no",
                "-oConnectTimeout=5",
                "-oServerAliveInterval=3",
                "-oServerAliveCountMax=2",
                "-oExitOnForwardFailure=yes",
                "-W",
            ])
            .arg(addr.to_string())
            .arg(alias)
            .stdin(Stdio::from(OwnedFd::from(peer.try_clone()?)))
            .stdout(Stdio::from(OwnedFd::from(peer)))
            .spawn()?;
        Ok(Self { pipe, child })
    }
}
impl Read for Jump {
    fn read(&mut self, b: &mut [u8]) -> io::Result<usize> {
        self.pipe.read(b)
    }
}
impl Write for Jump {
    fn write(&mut self, b: &[u8]) -> io::Result<usize> {
        self.pipe.write(b)
    }
    fn flush(&mut self) -> io::Result<()> {
        self.pipe.flush()
    }
}
impl Drop for Jump {
    fn drop(&mut self) {
        let _ = self.child.kill();
        let _ = self.child.wait();
    }
}
