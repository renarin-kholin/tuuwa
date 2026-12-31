//! Downloading files that must be exactly what they should be.

use std::fs::{self, File, OpenOptions};
use std::io::{self, Read, Write};
use std::path::Path;
use std::sync::atomic::{AtomicBool, Ordering};

use anyhow::{Result, bail, ensure};
use sha2::{Digest, Sha256};

/// Where to find a file, and how to recognize it.
#[derive(Clone, Copy, Debug)]
pub struct RemoteFile<'a> {
    pub url: &'a str,
    pub size: u64,
    /// The checksum in lower-case hexadecimal digits.
    pub sha256: &'a str,
}

/// Downloads `remote` to `target`, continuing an earlier partial download.
///
/// `target` only appears once it is complete and its checksum was verified.
/// `progress` receives the number of bytes in place. Returns early without an error
/// once `cancelled` is set.
pub fn fetch(
    target: &Path,
    remote: RemoteFile<'_>,
    cancelled: &AtomicBool,
    mut progress: impl FnMut(u64),
) -> Result<()> {
    let partial = target.with_added_extension("part");
    if let Some(directory) = target.parent() {
        fs::create_dir_all(directory)?;
    }

    let mut hasher = Sha256::new();
    let mut written = hash_existing(&partial, &mut hasher)?;
    if written > remote.size {
        fs::remove_file(&partial)?;
        hasher = Sha256::new();
        written = 0;
    }

    if written < remote.size {
        let mut request = ureq::get(remote.url);
        if written > 0 {
            request = request.header("Range", format!("bytes={written}-"));
        }
        let response = request.call()?;
        let resumed = response.status() == 206;
        if !resumed {
            hasher = Sha256::new();
            written = 0;
        }
        let mut output = OpenOptions::new()
            .create(true)
            .write(true)
            .append(resumed)
            .truncate(!resumed)
            .open(&partial)?;
        // One extra byte is enough to notice a file that is too long.
        let mut body = response
            .into_body()
            .into_reader()
            .take(remote.size - written + 1);
        let mut buffer = vec![0; 256 * 1024];
        loop {
            if cancelled.load(Ordering::Relaxed) {
                return Ok(());
            }
            let count = match body.read(&mut buffer) {
                Ok(0) => break,
                Ok(count) => count,
                Err(error) if error.kind() == io::ErrorKind::Interrupted => continue,
                Err(error) => return Err(error.into()),
            };
            output.write_all(&buffer[..count])?;
            hasher.update(&buffer[..count]);
            written += count as u64;
            progress(written);
        }
        output.sync_all()?;
    }

    ensure!(
        written >= remote.size,
        "the connection closed early, try again to continue"
    );
    if format!("{:x}", hasher.finalize()) != remote.sha256 {
        fs::remove_file(&partial)?;
        bail!("the downloaded file is corrupt, try again");
    }
    fs::rename(&partial, target)?;
    Ok(())
}

/// Feeds an earlier partial download into `hasher` and returns its length.
fn hash_existing(path: &Path, hasher: &mut Sha256) -> Result<u64> {
    match File::open(path) {
        Ok(mut file) => Ok(io::copy(&mut file, hasher)?),
        Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(0),
        Err(error) => Err(error.into()),
    }
}

#[cfg(test)]
mod tests {
    use std::io::{BufRead as _, BufReader};
    use std::net::TcpListener;
    use std::path::PathBuf;
    use std::thread;

    use super::*;

    const CONTENT: &[u8] = b"0123456789";
    const CONTENT_SHA256: &str = "84d89877f0d4041efb6bf91a16f0248f2fd573e6af05c19f96bedb9f882f7882";

    /// Serves `CONTENT` once, honoring range requests. Returns its description.
    fn serve(sha256: &'static str) -> RemoteFile<'static> {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let url = format!("http://{}/model", listener.local_addr().unwrap());
        thread::spawn(move || {
            let (mut stream, _) = listener.accept().unwrap();
            let mut start = None;
            for line in BufReader::new(stream.try_clone().unwrap()).lines() {
                let line = line.unwrap().to_lowercase();
                if let Some(range) = line.strip_prefix("range: bytes=") {
                    start = range.trim_end_matches('-').parse::<usize>().ok();
                }
                if line.is_empty() {
                    break;
                }
            }
            let status = if start.is_some() {
                "206 Partial Content"
            } else {
                "200 OK"
            };
            let body = &CONTENT[start.unwrap_or(0)..];
            let length = body.len();
            write!(
                stream,
                "HTTP/1.1 {status}\r\nContent-Length: {length}\r\n\r\n"
            )
            .unwrap();
            stream.write_all(body).unwrap();
        });
        RemoteFile {
            url: url.leak(),
            size: CONTENT.len() as u64,
            sha256,
        }
    }

    /// A directory that is deleted afterwards.
    struct TemporaryDirectory(PathBuf);

    impl TemporaryDirectory {
        fn new(name: &str) -> Self {
            let name = format!("tuuwa-test-fetch-{name}-{}", std::process::id());
            Self(std::env::temp_dir().join(name))
        }
    }

    impl Drop for TemporaryDirectory {
        fn drop(&mut self) {
            let _ = fs::remove_dir_all(&self.0);
        }
    }

    #[test]
    fn interrupted_downloads_continue() {
        let directory = TemporaryDirectory::new("resume");
        fs::create_dir_all(&directory.0).unwrap();
        let target = directory.0.join("model");
        fs::write(directory.0.join("model.part"), &CONTENT[..4]).unwrap();

        let mut reported = Vec::new();
        let progress = |bytes| reported.push(bytes);
        fetch(
            &target,
            serve(CONTENT_SHA256),
            &AtomicBool::new(false),
            progress,
        )
        .unwrap();
        assert_eq!(fs::read(target).unwrap(), CONTENT);
        assert!(reported.iter().all(|bytes| *bytes > 4));
        assert_eq!(reported.last(), Some(&(CONTENT.len() as u64)));
    }

    #[test]
    fn corrupt_downloads_are_discarded() {
        let directory = TemporaryDirectory::new("corrupt");
        let target = directory.0.join("nested/model");
        let remote = serve("not the right checksum");
        let result = fetch(&target, remote, &AtomicBool::new(false), |_| {});
        assert!(result.unwrap_err().to_string().contains("corrupt"));
        assert!(!target.exists());
        assert!(!target.with_added_extension("part").exists());
    }
}
