//! Conversations saved on this computer.
//!
//! Every conversation is a file of its own that only the user can read.

use std::fs::{self, DirBuilder, OpenOptions};
use std::io::{self, Write as _};
#[cfg(unix)]
use std::os::unix::fs::{DirBuilderExt as _, OpenOptionsExt as _};
use std::path::{Path, PathBuf};

use anyhow::{Context as _, Result, ensure};
use jiff::Timestamp;
use jiff::tz::TimeZone;
use serde::{Deserialize, Serialize};
use tracing::warn;

use crate::transcript::SavedTranscript;

/// Changes whenever older versions could not read new files anymore.
const VERSION: u32 = 1;
const EXTENSION: &str = "json";

/// Identifies a saved conversation by the name of its file.
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub struct ConversationId(String);

/// A conversation as it is stored.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Conversation {
    version: u32,
    pub started: Timestamp,
    /// The name of the app or device it was heard from.
    pub source: String,
    pub transcript: SavedTranscript,
}

/// What a list of conversations shows.
#[derive(Clone, Debug, PartialEq)]
pub struct Summary {
    pub id: ConversationId,
    pub started: Timestamp,
    pub source: String,
    /// The beginning of the conversation, in the user's language if possible.
    pub preview: String,
    /// Everything to search in, in lower case.
    text: String,
}

/// The directory that conversations are saved in.
#[derive(Clone, Debug)]
pub struct Library {
    directory: PathBuf,
}

impl ConversationId {
    /// Names a conversation after the time it started, in the user's time zone.
    pub fn new(started: Timestamp) -> Self {
        let local = started.to_zoned(TimeZone::system());
        Self(local.strftime("%Y-%m-%d %H-%M-%S%.3f").to_string())
    }
}

impl Conversation {
    pub fn new(started: Timestamp, source: String, transcript: SavedTranscript) -> Self {
        Self {
            version: VERSION,
            started,
            source,
            transcript,
        }
    }

    /// Suggests a file name for exporting the conversation.
    pub fn file_name(&self) -> String {
        let source: String = self
            .source
            .chars()
            .map(|char| if char.is_alphanumeric() { char } else { ' ' })
            .collect();
        let date = self
            .started
            .to_zoned(TimeZone::system())
            .strftime("%Y-%m-%d %H-%M");
        format!("{date} {}.txt", source.trim())
    }
}

impl Summary {
    fn new(id: ConversationId, conversation: &Conversation) -> Self {
        let texts = conversation.transcript.texts();
        Self {
            id,
            started: conversation.started,
            source: conversation.source.clone(),
            preview: conversation.transcript.preview().to_owned(),
            text: format!("{}\n{texts}", conversation.source).to_lowercase(),
        }
    }

    /// Whether the conversation contains all words of `query`.
    pub fn matches(&self, query: &str) -> bool {
        query
            .to_lowercase()
            .split_whitespace()
            .all(|word| self.text.contains(word))
    }
}

impl Library {
    pub fn open_default() -> Result<Self> {
        let data = dirs::data_dir().context("could not find the user's data directory")?;
        Ok(Self::new(data.join("tuuwa/conversations")))
    }

    pub fn new(directory: impl Into<PathBuf>) -> Self {
        Self {
            directory: directory.into(),
        }
    }

    pub fn directory(&self) -> &Path {
        &self.directory
    }

    /// Lists all conversations, the latest first.
    pub fn list(&self) -> Result<Vec<Summary>> {
        let files = match fs::read_dir(&self.directory) {
            Ok(files) => files,
            Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(Vec::new()),
            Err(error) => return Err(error).context("could not read the saved conversations"),
        };
        let mut summaries = Vec::new();
        for file in files {
            let path = file?.path();
            if path
                .extension()
                .is_none_or(|extension| extension != EXTENSION)
            {
                continue;
            }
            let Some(name) = path.file_stem().and_then(|name| name.to_str()) else {
                continue;
            };
            let id = ConversationId(name.to_owned());
            match self.load(&id) {
                Ok(conversation) => summaries.push(Summary::new(id, &conversation)),
                // One damaged file must not hide all others.
                Err(error) => warn!("ignoring {}: {error:#}", path.display()),
            }
        }
        summaries.sort_by_key(|summary| std::cmp::Reverse(summary.started));
        Ok(summaries)
    }

    pub fn load(&self, id: &ConversationId) -> Result<Conversation> {
        let json = fs::read(self.path(id)).context("could not read the conversation")?;
        let conversation: Conversation =
            serde_json::from_slice(&json).context("the conversation is damaged")?;
        ensure!(
            conversation.version <= VERSION,
            "it was saved by a newer version of Tuuwa"
        );
        Ok(conversation)
    }

    pub fn save(&self, id: &ConversationId, conversation: &Conversation) -> Result<()> {
        let write = || -> Result<()> {
            let mut directory = DirBuilder::new();
            let mut options = OpenOptions::new();
            // On Windows, the user's own directories are private already.
            #[cfg(unix)]
            {
                directory.mode(0o700);
                options.mode(0o600);
            }
            directory.recursive(true).create(&self.directory)?;
            // Replace the file in one step, so that it is never half written.
            let path = self.path(id);
            let temporary = path.with_extension("tmp");
            let mut file = options
                .create(true)
                .write(true)
                .truncate(true)
                .open(&temporary)?;
            file.write_all(&serde_json::to_vec(conversation)?)?;
            drop(file);
            fs::rename(temporary, path)?;
            Ok(())
        };
        write().context("could not save the conversation")
    }

    pub fn delete(&self, id: &ConversationId) -> Result<()> {
        match fs::remove_file(self.path(id)) {
            Err(error) if error.kind() != io::ErrorKind::NotFound => {
                Err(error).context("could not delete the conversation")
            }
            _ => Ok(()),
        }
    }

    fn path(&self, id: &ConversationId) -> PathBuf {
        self.directory.join(format!("{}.{EXTENSION}", id.0))
    }
}

#[cfg(test)]
mod tests {
    use std::time::Duration;

    use super::*;
    use crate::audio::Track;
    use crate::language::Language;
    use crate::speech::{SentenceId, Speaker};
    use crate::transcript::Transcript;

    struct TemporaryLibrary(Library);

    impl TemporaryLibrary {
        fn new(name: &str) -> Self {
            let name = format!("tuuwa-test-history-{name}-{}", std::process::id());
            Self(Library::new(std::env::temp_dir().join(name)))
        }
    }

    impl Drop for TemporaryLibrary {
        fn drop(&mut self) {
            let _ = fs::remove_dir_all(&self.0.directory);
        }
    }

    fn conversation(second: i64, text: &str) -> Conversation {
        let english = Language::from_code("en").unwrap();
        let mut transcript = Transcript::new(english);
        let _ = transcript.push(
            SentenceId(0),
            Track::Conversation,
            text.into(),
            Some(english),
            Some(Speaker::Other(0)),
            Duration::from_secs(3),
        );
        let started = Timestamp::from_second(second).unwrap();
        Conversation::new(started, "Firefox".into(), transcript.to_saved())
    }

    #[test]
    fn conversations_are_kept_privately() {
        let library = TemporaryLibrary::new("keep");
        let library = &library.0;
        assert_eq!(library.list().unwrap(), []);

        let first = conversation(1_000, "Hello there");
        let id = ConversationId::new(first.started);
        library.save(&id, &first).unwrap();
        assert_eq!(library.load(&id).unwrap(), first);
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt as _;
            let permissions = fs::metadata(library.path(&id)).unwrap().permissions();
            assert_eq!(permissions.mode() & 0o777, 0o600);
        }

        let second = conversation(2_000, "Good evening");
        let other = ConversationId::new(second.started);
        library.save(&other, &second).unwrap();
        fs::write(library.directory.join("broken.json"), "{").unwrap();
        let summaries = library.list().unwrap();
        assert_eq!(summaries.len(), 2);
        assert_eq!(summaries[0].preview, "Good evening");

        library.delete(&other).unwrap();
        library.delete(&other).unwrap();
        assert_eq!(library.list().unwrap().len(), 1);
    }

    #[test]
    fn searching_finds_all_words_in_any_order() {
        let conversation = conversation(0, "The train leaves at eight");
        let summary = Summary::new(ConversationId::new(conversation.started), &conversation);
        assert!(summary.matches("EIGHT train"));
        assert!(summary.matches("firefox"));
        assert!(summary.matches(""));
        assert!(!summary.matches("train nine"));
    }

    #[test]
    fn conversations_from_the_future_are_refused() {
        let library = TemporaryLibrary::new("future");
        let mut conversation = conversation(0, "Hi");
        conversation.version = VERSION + 1;
        let id = ConversationId::new(conversation.started);
        library.0.save(&id, &conversation).unwrap();
        assert!(library.0.load(&id).is_err());
    }
}
