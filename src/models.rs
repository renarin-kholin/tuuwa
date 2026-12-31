//! The model files the application needs, and how to obtain them.

use std::fs::{self, File, OpenOptions};
use std::io::{self, Read, Write};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};

use anyhow::{Context as _, Result, bail, ensure};
use bzip2::read::BzDecoder;
use flate2::read::GzDecoder;
use sha2::{Digest, Sha256};
use tracing::info;

/// Overrides where models are stored.
const DIRECTORY_VARIABLE: &str = "TUUWA_MODELS_DIR";

struct ModelFile {
    path: &'static str,
    url: &'static str,
    size: u64,
    sha256: &'static str,
}

const WHISPER: &str = "whisper-large-v3-turbo-q5_0.bin";
const VOICE_ACTIVITY: &str = "silero-vad.onnx";
/// The model that tells speakers apart, and its archive.
const SPEAKERS: &str = "sherpa-onnx-nemotron-3-diarization-int8-2026-12-21";
const SPEAKERS_ARCHIVE: &str = "sherpa-onnx-nemotron-3-diarization-int8.tar.bz2";
const TRANSLATION: &str = "hy-mt3-7b-q4_k_m.gguf";
/// The llama.cpp release that runs the translation model, and its archive.
const LLAMA: &str = "llama-b13870";
const LLAMA_ARCHIVE: &str = "llama-b13870.tar.gz";

static FILES: &[ModelFile] = &[
    ModelFile {
        path: WHISPER,
        url: "https://huggingface.co/ggerganov/whisper.cpp/resolve/main/ggml-large-v3-turbo-q5_0.bin",
        size: 574_041_195,
        sha256: "394221709cd5ad1f40c46e6031ca61bce88931e6e088c188294c6d5a55ffa7e2",
    },
    ModelFile {
        path: VOICE_ACTIVITY,
        url: "https://github.com/k2-fsa/sherpa-onnx/releases/download/asr-models/silero_vad.onnx",
        size: 643_854,
        sha256: "9e2449e1087496d8d4caba907f23e0bd3f78d91fa552479bb9c23ac09cbb1fd6",
    },
    ModelFile {
        path: SPEAKERS_ARCHIVE,
        url: "https://github.com/k2-fsa/sherpa-onnx/releases/download/speaker-segmentation-models/sherpa-onnx-nemotron-3-diarization-int8-2026-12-21.tar.bz2",
        size: 67_813_246,
        sha256: "cbc655c4bead88b20d4b229b84db6084631a1699170d3c8c5ea38bfa3e5ccf53",
    },
    ModelFile {
        path: LLAMA_ARCHIVE,
        url: "https://github.com/ggml-org/llama.cpp/releases/download/b13870/llama-b13870-bin-ubuntu-vulkan-x64.tar.gz",
        size: 33_146_214,
        sha256: "c5e8799cfecb7e3fa076fb75a57bf6193a3c26d29310ee4872edb5c12a35fc5e",
    },
    ModelFile {
        path: TRANSLATION,
        url: "https://huggingface.co/tencent/Hy-MT3-7B-GGUF/resolve/main/Hy-MT3-7B-Q4_K_M.gguf",
        size: 5_145_531_232,
        sha256: "e08a5098918c6615e1a84fbe714637237bfdc832e17761bdde4bb65878eb17c9",
    },
];

/// A directory holding the model files.
#[derive(Clone, Debug)]
pub struct ModelStore {
    root: PathBuf,
}

impl ModelStore {
    /// Uses the user's data directory, or `TUUWA_MODELS_DIR` if it is set.
    pub fn open_default() -> Result<Self> {
        let root = match std::env::var_os(DIRECTORY_VARIABLE) {
            Some(root) => root.into(),
            None => dirs::data_local_dir()
                .context("could not find the user's data directory")?
                .join("tuuwa/models"),
        };
        Ok(Self::new(root))
    }

    pub fn new(root: impl Into<PathBuf>) -> Self {
        Self { root: root.into() }
    }

    pub fn whisper(&self) -> PathBuf {
        self.root.join(WHISPER)
    }

    pub fn voice_activity(&self) -> PathBuf {
        self.root.join(VOICE_ACTIVITY)
    }

    pub fn speakers(&self) -> PathBuf {
        self.root
            .join(SPEAKERS)
            .join("nemotron-3-diarization.int8.onnx")
    }

    pub fn translation(&self) -> PathBuf {
        self.root.join(TRANSLATION)
    }

    /// The program that runs the translation model.
    pub fn llama_server(&self) -> PathBuf {
        self.root.join(LLAMA).join("llama-server")
    }

    /// Whether everything is in place. Files only get their final name once their
    /// checksum was verified, so checking the size is enough here.
    pub fn is_complete(&self) -> bool {
        self.missing_size() == 0 && self.llama_server().exists() && self.speakers().exists()
    }

    /// The number of bytes that still need to be downloaded.
    pub fn missing_size(&self) -> u64 {
        FILES
            .iter()
            .filter(|file| !self.has(file))
            .map(|file| file.size)
            .sum()
    }

    fn has(&self, file: &ModelFile) -> bool {
        fs::metadata(self.root.join(file.path)).is_ok_and(|metadata| metadata.len() == file.size)
    }

    /// Downloads whatever is missing, continuing earlier partial downloads.
    ///
    /// `progress` receives how many of the initially missing bytes are in place.
    /// Returns early without an error once `cancelled` is set.
    pub fn download(&self, cancelled: &AtomicBool, mut progress: impl FnMut(u64)) -> Result<()> {
        fs::create_dir_all(&self.root)?;
        // A cancelled download may take a moment to stop. Two of them writing to
        // the same file would corrupt it.
        let lock = File::create(self.root.join(".lock"))?;
        lock.lock()?;

        let mut completed = 0;
        for file in FILES.iter().filter(|file| !self.has(file)) {
            info!("downloading {}", file.path);
            self.fetch(file, cancelled, |bytes| progress(completed + bytes))
                .with_context(|| format!("could not download {}", file.path))?;
            if cancelled.load(Ordering::Relaxed) {
                return Ok(());
            }
            completed += file.size;
            progress(completed);
        }
        if !self.llama_server().exists() {
            let archive = File::open(self.root.join(LLAMA_ARCHIVE))?;
            self.unpack(GzDecoder::new(archive), LLAMA)?;
        }
        if !self.speakers().exists() {
            let archive = File::open(self.root.join(SPEAKERS_ARCHIVE))?;
            self.unpack(BzDecoder::new(archive), SPEAKERS)?;
        }
        Ok(())
    }

    /// Unpacks an archive that contains a single `directory`.
    fn unpack(&self, archive: impl Read, directory: &str) -> Result<()> {
        // Unpack elsewhere first, so that an interruption leaves nothing half done.
        let temporary = self.root.join("unpacking");
        if temporary.exists() {
            fs::remove_dir_all(&temporary)?;
        }
        tar::Archive::new(archive)
            .unpack(&temporary)
            .with_context(|| format!("could not unpack {directory}"))?;
        fs::rename(temporary.join(directory), self.root.join(directory))?;
        fs::remove_dir_all(&temporary)?;
        Ok(())
    }

    fn fetch(
        &self,
        file: &ModelFile,
        cancelled: &AtomicBool,
        mut progress: impl FnMut(u64),
    ) -> Result<()> {
        let target = self.root.join(file.path);
        let partial = target.with_added_extension("part");
        fs::create_dir_all(target.parent().unwrap_or(&self.root))?;

        let mut hasher = Sha256::new();
        let mut written = hash_existing(&partial, &mut hasher)?;
        if written > file.size {
            fs::remove_file(&partial)?;
            hasher = Sha256::new();
            written = 0;
        }

        if written < file.size {
            let mut request = ureq::get(file.url);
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
                .take(file.size - written + 1);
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
            written >= file.size,
            "the connection closed early, try again to continue"
        );
        if format!("{:x}", hasher.finalize()) != file.sha256 {
            fs::remove_file(&partial)?;
            bail!("the downloaded file is corrupt, try again");
        }
        fs::rename(&partial, &target)?;
        Ok(())
    }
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
    use std::os::unix::fs::PermissionsExt as _;
    use std::thread;

    use flate2::Compression;
    use flate2::write::GzEncoder;

    use super::*;

    #[test]
    fn manifest_is_well_formed() {
        for file in FILES {
            assert!(file.url.starts_with("https://"), "{}", file.path);
            assert_eq!(file.sha256.len(), 64, "{}", file.path);
            assert!(file.size > 0, "{}", file.path);
        }
    }

    const CONTENT: &[u8] = b"0123456789";
    const CONTENT_SHA256: &str = "84d89877f0d4041efb6bf91a16f0248f2fd573e6af05c19f96bedb9f882f7882";

    /// Serves `CONTENT` once, honoring range requests. Returns its description.
    fn serve(sha256: &'static str) -> ModelFile {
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
        ModelFile {
            path: "nested/model",
            url: url.leak(),
            size: CONTENT.len() as u64,
            sha256,
        }
    }

    /// A store in a fresh directory that is deleted afterwards.
    struct TemporaryStore(ModelStore);

    impl TemporaryStore {
        fn new(name: &str) -> Self {
            let id = std::process::id();
            let root = std::env::temp_dir().join(format!("tuuwa-test-{name}-{id}"));
            fs::create_dir_all(root.join("nested")).unwrap();
            Self(ModelStore::new(root))
        }
    }

    impl Drop for TemporaryStore {
        fn drop(&mut self) {
            let _ = fs::remove_dir_all(&self.0.root);
        }
    }

    #[test]
    fn interrupted_downloads_continue() {
        let store = TemporaryStore::new("resume");
        let file = serve(CONTENT_SHA256);
        fs::write(store.0.root.join("nested/model.part"), &CONTENT[..4]).unwrap();

        let mut reported = Vec::new();
        store
            .0
            .fetch(&file, &AtomicBool::new(false), |bytes| reported.push(bytes))
            .unwrap();
        assert!(store.0.has(&file));
        assert_eq!(fs::read(store.0.root.join(file.path)).unwrap(), CONTENT);
        assert!(reported.iter().all(|bytes| *bytes > 4));
        assert_eq!(reported.last(), Some(&file.size));
    }

    #[test]
    fn corrupt_downloads_are_discarded() {
        let store = TemporaryStore::new("corrupt");
        let file = serve("not the right checksum");
        let result = store.0.fetch(&file, &AtomicBool::new(false), |_| {});
        assert!(result.unwrap_err().to_string().contains("corrupt"));
        assert!(!store.0.has(&file));
        assert!(!store.0.root.join("nested/model.part").exists());
    }

    #[test]
    fn llama_is_unpacked_ready_to_run() {
        let store = TemporaryStore::new("unpack");
        let mut builder = tar::Builder::new(GzEncoder::new(Vec::new(), Compression::fast()));
        let mut header = tar::Header::new_gnu();
        header.set_size(CONTENT.len() as u64);
        header.set_mode(0o755);
        builder
            .append_data(&mut header, format!("{LLAMA}/llama-server"), CONTENT)
            .unwrap();
        let archive = builder.into_inner().unwrap().finish().unwrap();
        // Left behind by an earlier attempt that was interrupted.
        fs::create_dir_all(store.0.root.join("unpacking").join(LLAMA)).unwrap();

        let archive = GzDecoder::new(archive.as_slice());
        store.0.unpack(archive, LLAMA).unwrap();
        let mode = fs::metadata(store.0.llama_server()).unwrap().permissions();
        assert_eq!(mode.mode() & 0o111, 0o111);
        assert!(!store.0.root.join("unpacking").exists());
    }

    #[test]
    fn an_empty_directory_is_incomplete() {
        let store = ModelStore::new(std::env::temp_dir().join("tuuwa-does-not-exist"));
        assert!(!store.is_complete());
    }
}
