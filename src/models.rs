//! The model files the application needs, and how to obtain them.

use std::fs::{self, File, OpenOptions};
use std::io::{self, Read, Write};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};

use anyhow::{Context as _, Result, bail, ensure};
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
const SPEAKER: &str = "speaker-embedding.onnx";
const TRANSLATION: &str = "nllb-200";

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
        path: SPEAKER,
        url: "https://github.com/k2-fsa/sherpa-onnx/releases/download/speaker-recongition-models/3dspeaker_speech_campplus_sv_zh_en_16k-common_advanced.onnx",
        size: 28_281_165,
        sha256: "53cab20ba8f2eb2f6e2d89ecc18e88ef3222169b61b4419cbc13666744a4574b",
    },
    ModelFile {
        path: "nllb-200/config.json",
        url: "https://huggingface.co/JustFrederik/nllb-200-distilled-600M-ct2-int8/resolve/main/config.json",
        size: 159,
        sha256: "0c2f6fa2057c7264d052fb4a62ba3476eeae70487acddfa8e779a53a00cbf44c",
    },
    ModelFile {
        path: "nllb-200/shared_vocabulary.txt",
        url: "https://huggingface.co/JustFrederik/nllb-200-distilled-600M-ct2-int8/resolve/main/shared_vocabulary.txt",
        size: 2_568_098,
        sha256: "a132a83330f45514c2476eb81d1d69b3c41762264d16ce0a7ea982e5d6c728e5",
    },
    ModelFile {
        path: "nllb-200/tokenizer.json",
        url: "https://huggingface.co/JustFrederik/nllb-200-distilled-600M-ct2-int8/resolve/main/tokenizer.json",
        size: 17_331_176,
        sha256: "e316b82de11d0f951f370943b3c438311629547285129b0b81dadabd01bca665",
    },
    ModelFile {
        path: "nllb-200/model.bin",
        url: "https://huggingface.co/JustFrederik/nllb-200-distilled-600M-ct2-int8/resolve/main/model.bin",
        size: 622_595_991,
        sha256: "ed1beaf75134de7505315a5223162f56acff397eff6b50638a500d3936fe707b",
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

    pub fn speaker(&self) -> PathBuf {
        self.root.join(SPEAKER)
    }

    pub fn translation(&self) -> PathBuf {
        self.root.join(TRANSLATION)
    }

    /// Whether every file is in place. Files only get their final name once
    /// their checksum was verified, so checking the size is enough here.
    pub fn is_complete(&self) -> bool {
        FILES.iter().all(|file| self.has(file))
    }

    /// The size of all models together, in bytes.
    pub fn total_size() -> u64 {
        FILES.iter().map(|file| file.size).sum()
    }

    fn has(&self, file: &ModelFile) -> bool {
        fs::metadata(self.root.join(file.path)).is_ok_and(|metadata| metadata.len() == file.size)
    }

    /// Downloads whatever is missing, continuing earlier partial downloads.
    ///
    /// `progress` receives the number of bytes in place, out of [`Self::total_size`].
    /// Returns early without an error once `cancelled` is set.
    pub fn download(&self, cancelled: &AtomicBool, mut progress: impl FnMut(u64)) -> Result<()> {
        let mut completed = 0;
        for file in FILES {
            if !self.has(file) {
                info!("downloading {}", file.path);
                self.fetch(file, cancelled, |bytes| progress(completed + bytes))
                    .with_context(|| format!("could not download {}", file.path))?;
            }
            if cancelled.load(Ordering::Relaxed) {
                return Ok(());
            }
            completed += file.size;
            progress(completed);
        }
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
    use std::thread;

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
    fn an_empty_directory_is_incomplete() {
        let store = ModelStore::new(std::env::temp_dir().join("tuuwa-does-not-exist"));
        assert!(!store.is_complete());
    }
}
