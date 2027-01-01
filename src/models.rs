//! The model files the application needs, and how to obtain them.

use std::fs::{self, File};
use std::io::Read;
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, Ordering};

use anyhow::{Context as _, Result};
use bzip2::read::BzDecoder;
#[cfg(not(target_os = "windows"))]
use flate2::read::GzDecoder;
use serde::{Deserialize, Serialize};
use tracing::info;

use crate::fetch::{RemoteFile, fetch};

/// Overrides where models are stored.
const DIRECTORY_VARIABLE: &str = "TUUWA_MODELS_DIR";

struct ModelFile {
    path: &'static str,
    url: &'static str,
    size: u64,
    sha256: &'static str,
}

const VOICE_ACTIVITY: &str = "silero-vad.onnx";
/// The model that tells speakers apart, and its archive.
const SPEAKERS: &str = "sherpa-onnx-nemotron-3-diarization-int8-2026-12-21";
const SPEAKERS_ARCHIVE: &str = "sherpa-onnx-nemotron-3-diarization-int8.tar.bz2";
/// The llama.cpp release that runs the translation model, and its archive.
const LLAMA: &str = "llama-b13870";
#[cfg(target_os = "linux")]
const LLAMA_ARCHIVE: ModelFile = ModelFile {
    path: "llama-b13870.tar.gz",
    url: "https://github.com/ggml-org/llama.cpp/releases/download/b13870/llama-b13870-bin-ubuntu-vulkan-x64.tar.gz",
    size: 33_146_214,
    sha256: "c5e8799cfecb7e3fa076fb75a57bf6193a3c26d29310ee4872edb5c12a35fc5e",
};
#[cfg(target_os = "windows")]
const LLAMA_ARCHIVE: ModelFile = ModelFile {
    path: "llama-b13870.zip",
    url: "https://github.com/ggml-org/llama.cpp/releases/download/b13870/llama-b13870-bin-win-vulkan-x64.zip",
    size: 31_271_441,
    sha256: "ce28eebea560b5de814cd3903dda94706b51c78361637384a6e1835f89f674ff",
};
#[cfg(target_os = "macos")]
const LLAMA_ARCHIVE: ModelFile = ModelFile {
    path: "llama-b13870.tar.gz",
    url: "https://github.com/ggml-org/llama.cpp/releases/download/b13870/llama-b13870-bin-macos-arm64.tar.gz",
    size: 17_997_380,
    sha256: "553fb70d69e2736aaf976ddadfcd1872d8d01bbd1059b525c0afd45767988c27",
};

/// What is needed whichever models the user chooses.
static COMMON_FILES: &[ModelFile] = &[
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
    LLAMA_ARCHIVE,
];

/// The models that turn speech into text.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum SpeechModel {
    #[default]
    WhisperTurbo,
    WhisperLarge,
    WhisperSmall,
}

impl SpeechModel {
    pub const ALL: [Self; 3] = [Self::WhisperTurbo, Self::WhisperLarge, Self::WhisperSmall];

    fn file(self) -> &'static ModelFile {
        match self {
            Self::WhisperTurbo => &ModelFile {
                path: "whisper-large-v3-turbo-q5_0.bin",
                url: "https://huggingface.co/ggerganov/whisper.cpp/resolve/main/ggml-large-v3-turbo-q5_0.bin",
                size: 574_041_195,
                sha256: "394221709cd5ad1f40c46e6031ca61bce88931e6e088c188294c6d5a55ffa7e2",
            },
            Self::WhisperLarge => &ModelFile {
                path: "whisper-large-v3-q5_0.bin",
                url: "https://huggingface.co/ggerganov/whisper.cpp/resolve/main/ggml-large-v3-q5_0.bin",
                size: 1_081_140_203,
                sha256: "d75795ecff3f83b5faa89d1900604ad8c780abd5739fae406de19f23ecd98ad1",
            },
            Self::WhisperSmall => &ModelFile {
                path: "whisper-small-q5_1.bin",
                url: "https://huggingface.co/ggerganov/whisper.cpp/resolve/main/ggml-small-q5_1.bin",
                size: 190_085_487,
                sha256: "ae85e4a935d7a567bd102fe55afc16bb595bdb618e11b2fc7591bc08120411bb",
            },
        }
    }
}

/// The models that translate.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum TranslationModel {
    #[default]
    HyMt7b,
    HyMt2b,
    Plamo8b,
    Plamo2b,
}

impl TranslationModel {
    pub const ALL: [Self; 4] = [Self::HyMt7b, Self::Plamo8b, Self::Plamo2b, Self::HyMt2b];

    fn file(self) -> &'static ModelFile {
        match self {
            Self::HyMt7b => &ModelFile {
                path: "hy-mt3-7b-q4_k_m.gguf",
                url: "https://huggingface.co/tencent/Hy-MT3-7B-GGUF/resolve/main/Hy-MT3-7B-Q4_K_M.gguf",
                size: 5_145_531_232,
                sha256: "e08a5098918c6615e1a84fbe714637237bfdc832e17761bdde4bb65878eb17c9",
            },
            Self::HyMt2b => &ModelFile {
                path: "hy-mt3-1.8b-q4_k_m.gguf",
                url: "https://huggingface.co/tencent/Hy-MT3-1.8B-GGUF/resolve/main/Hy-MT3-1.8B-Q4_K_M.gguf",
                size: 1_348_432_160,
                sha256: "bae6e591103654ff43ef0de7d1492f6e6df1f955505f6bb2cc52e86fc399a942",
            },
            Self::Plamo8b => &ModelFile {
                path: "plamo-3-translate-8b-q4_k_m.gguf",
                url: "https://huggingface.co/pfnet/plamo-3-translate-8b-GGUF/resolve/main/plamo-3-translate-8b-Q4_K_M.gguf",
                size: 5_280_445_728,
                sha256: "94e5d3f91b421f7c8900ddaac27b11a19f7441426c954bbb25a2fd60a1640187",
            },
            Self::Plamo2b => &ModelFile {
                path: "plamo-3-translate-2b-q4_k_m.gguf",
                url: "https://huggingface.co/pfnet/plamo-3-translate-2b-GGUF/resolve/main/plamo-3-translate-2b-Q4_K_M.gguf",
                size: 1_807_203_040,
                sha256: "1ffd9073afcc70e35ccc942428aa2b73d7aa2b9ea779bf504b775369e0276c13",
            },
        }
    }
}

/// One of the models the user can choose.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Model {
    Speech(SpeechModel),
    Translation(TranslationModel),
}

impl Model {
    pub fn size(self) -> u64 {
        self.file().size
    }

    fn file(self) -> &'static ModelFile {
        match self {
            Self::Speech(model) => model.file(),
            Self::Translation(model) => model.file(),
        }
    }
}

/// The models to use together.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct ModelChoice {
    pub speech: SpeechModel,
    pub translation: TranslationModel,
}

impl ModelChoice {
    fn files(self) -> impl Iterator<Item = &'static ModelFile> {
        COMMON_FILES
            .iter()
            .chain([self.speech.file(), self.translation.file()])
    }
}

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

    pub fn path(&self, model: Model) -> PathBuf {
        self.root.join(model.file().path)
    }

    pub fn voice_activity(&self) -> PathBuf {
        self.root.join(VOICE_ACTIVITY)
    }

    pub fn speakers(&self) -> PathBuf {
        self.root
            .join(SPEAKERS)
            .join("nemotron-3-diarization.int8.onnx")
    }

    /// The program that runs the translation model.
    pub fn llama_server(&self) -> PathBuf {
        self.root
            .join(LLAMA)
            .join("llama-server")
            .with_extension(std::env::consts::EXE_EXTENSION)
    }

    /// Whether everything for `choice` is in place. Files only get their final name
    /// once their checksum was verified, so checking the size is enough here.
    pub fn is_complete(&self, choice: ModelChoice) -> bool {
        self.missing_size(choice) == 0 && self.llama_server().exists() && self.speakers().exists()
    }

    pub fn is_installed(&self, model: Model) -> bool {
        self.has(model.file())
    }

    /// Frees the space a model takes. It can be downloaded again.
    pub fn remove(&self, model: Model) -> Result<()> {
        fs::remove_file(self.path(model)).context("could not remove the model")
    }

    /// The number of bytes that still need to be downloaded for `choice`.
    pub fn missing_size(&self, choice: ModelChoice) -> u64 {
        choice
            .files()
            .filter(|file| !self.has(file))
            .map(|file| file.size)
            .sum()
    }

    fn has(&self, file: &ModelFile) -> bool {
        fs::metadata(self.root.join(file.path)).is_ok_and(|metadata| metadata.len() == file.size)
    }

    /// Downloads whatever is missing for `choice`, continuing earlier partial downloads.
    ///
    /// `progress` receives how many of the initially missing bytes are in place.
    /// Returns early without an error once `cancelled` is set.
    pub fn download(
        &self,
        choice: ModelChoice,
        cancelled: &AtomicBool,
        mut progress: impl FnMut(u64),
    ) -> Result<()> {
        fs::create_dir_all(&self.root)?;
        // A cancelled download may take a moment to stop. Two of them writing to
        // the same file would corrupt it.
        let lock = File::create(self.root.join(".lock"))?;
        lock.lock()?;

        let mut completed = 0;
        for file in choice.files().filter(|file| !self.has(file)) {
            info!("downloading {}", file.path);
            let remote = RemoteFile {
                url: file.url,
                size: file.size,
                sha256: file.sha256,
            };
            let target = self.root.join(file.path);
            fetch(&target, remote, cancelled, |bytes| {
                progress(completed + bytes)
            })
            .with_context(|| format!("could not download {}", file.path))?;
            if cancelled.load(Ordering::Relaxed) {
                return Ok(());
            }
            completed += file.size;
            progress(completed);
        }
        if !self.llama_server().exists() {
            self.unpack_llama()?;
        }
        if !self.speakers().exists() {
            let archive = File::open(self.root.join(SPEAKERS_ARCHIVE))?;
            self.unpack(BzDecoder::new(archive), SPEAKERS)?;
        }
        Ok(())
    }

    #[cfg(not(target_os = "windows"))]
    fn unpack_llama(&self) -> Result<()> {
        let archive = File::open(self.root.join(LLAMA_ARCHIVE.path))?;
        self.unpack(GzDecoder::new(archive), LLAMA)
    }

    #[cfg(target_os = "windows")]
    fn unpack_llama(&self) -> Result<()> {
        let archive = File::open(self.root.join(LLAMA_ARCHIVE.path))?;
        let temporary = self.fresh_directory()?;
        // Unlike the others, this archive has no directory of its own.
        zip::ZipArchive::new(archive)?
            .extract(&temporary)
            .with_context(|| format!("could not unpack {LLAMA}"))?;
        fs::rename(temporary, self.root.join(LLAMA))?;
        Ok(())
    }

    /// Where to unpack archives first, so that an interruption leaves nothing half done.
    fn fresh_directory(&self) -> Result<PathBuf> {
        let directory = self.root.join("unpacking");
        if directory.exists() {
            fs::remove_dir_all(&directory)?;
        }
        Ok(directory)
    }

    /// Unpacks an archive that contains a single `directory`.
    fn unpack(&self, archive: impl Read, directory: &str) -> Result<()> {
        let temporary = self.fresh_directory()?;
        tar::Archive::new(archive)
            .unpack(&temporary)
            .with_context(|| format!("could not unpack {directory}"))?;
        fs::rename(temporary.join(directory), self.root.join(directory))?;
        fs::remove_dir_all(&temporary)?;
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use std::collections::HashSet;
    #[cfg(unix)]
    use std::os::unix::fs::PermissionsExt as _;

    #[cfg(unix)]
    use flate2::{Compression, write::GzEncoder};

    use super::*;

    #[test]
    fn manifest_is_well_formed() {
        let speech = SpeechModel::ALL.map(SpeechModel::file);
        let translation = TranslationModel::ALL.map(TranslationModel::file);
        let mut paths = HashSet::new();
        for file in COMMON_FILES.iter().chain(speech).chain(translation) {
            assert!(paths.insert(file.path), "{} is not unique", file.path);
            assert!(file.url.starts_with("https://"), "{}", file.path);
            assert_eq!(file.sha256.len(), 64, "{}", file.path);
            assert!(file.size > 0, "{}", file.path);
        }
    }

    #[cfg(unix)]
    const CONTENT: &[u8] = b"0123456789";

    /// A store in a fresh directory that is deleted afterwards.
    #[cfg(unix)]
    struct TemporaryStore(ModelStore);

    #[cfg(unix)]
    impl TemporaryStore {
        fn new(name: &str) -> Self {
            let id = std::process::id();
            let root = std::env::temp_dir().join(format!("tuuwa-test-{name}-{id}"));
            fs::create_dir_all(root.join("nested")).unwrap();
            Self(ModelStore::new(root))
        }
    }

    #[cfg(unix)]
    impl Drop for TemporaryStore {
        fn drop(&mut self) {
            let _ = fs::remove_dir_all(&self.0.root);
        }
    }

    #[cfg(unix)]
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
        assert!(!store.is_complete(ModelChoice::default()));
        assert!(!store.is_installed(Model::Speech(SpeechModel::default())));
    }
}
