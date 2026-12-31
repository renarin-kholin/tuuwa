//! Translating sentences in the context of their conversation.
//!
//! Many languages leave out what is clear from context. Japanese, for example,
//! rarely says who did something. A sentence can therefore only be translated well
//! together with what was said before it.

mod doubt;
mod prompt;
mod server;

use std::sync::mpsc::{Receiver, RecvTimeoutError};
use std::thread;
use std::time::{Duration, Instant};

use anyhow::{Context as _, Result, anyhow};
use async_channel::Sender;
use tracing::{error, warn};

pub use self::prompt::supports;
use self::server::Server;
use crate::audio::Track;
use crate::language::Language;
use crate::models::{Model, ModelChoice, ModelStore, TranslationModel};

/// Pause between translations of drafts, which leaves the GPU to speech recognition.
const DRAFT_INTERVAL: Duration = Duration::from_millis(600);
/// More waiting sentences than this are a backlog that can wait for the draft.
const MAX_LIVE_SENTENCES: usize = 3;

/// What a translation belongs to.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Subject {
    /// The sentence being spoken on a track. Only the latest request matters.
    Draft(Track, u64),
    /// A finished sentence, by its position in the transcript.
    Sentence(usize),
}

/// Something that was said earlier in the conversation.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Line {
    pub speaker: String,
    pub text: String,
}

#[derive(Clone, Debug, PartialEq)]
pub struct Request {
    pub track: Track,
    pub subject: Subject,
    pub text: String,
    /// What was said before, oldest first.
    pub context: Vec<Line>,
    pub to: Language,
    /// Identifies the transcript, so results for a cleared one can be told apart.
    pub generation: u64,
}

impl Request {
    fn asks_the_same_as(&self, other: &Self) -> bool {
        (&self.text, &self.context, self.to) == (&other.text, &other.context, other.to)
    }
}

/// Something for the translation thread to do.
pub enum Command {
    Translate(Request),
    /// Use another model from now on.
    UseModel(TranslationModel),
}

#[derive(Clone, Debug, PartialEq)]
pub enum TranslationEvent {
    /// The model is loaded.
    Ready,
    /// Another model could not be loaded, so `kept` remains in use.
    ModelRejected {
        kept: TranslationModel,
        reason: String,
    },
    /// The model does not know the language to translate to.
    Unsupported(Request),
    Translated {
        request: Request,
        text: String,
    },
    /// A translated sentence means something else if the context is ignored, so the
    /// translation relies on the context having been understood.
    Ambiguous {
        request: Request,
        alternative: String,
    },
    Failed(String),
}

/// Loads the model on a new thread, which then works through `commands`.
///
/// The thread ends when the `commands` channel closes.
pub fn spawn(
    models: ModelStore,
    choice: ModelChoice,
    commands: Receiver<Command>,
    events: Sender<TranslationEvent>,
) -> Result<()> {
    thread::Builder::new()
        .name("translation".into())
        .spawn(move || {
            if let Err(error) = run(models, choice.translation, &commands, &events) {
                error!("translation failed: {error:#}");
                // Fails only while the application is shutting down.
                let _ = events.send_blocking(TranslationEvent::Failed(format!("{error:#}")));
            }
        })
        .context("could not start the translation thread")?;
    Ok(())
}

fn run(
    models: ModelStore,
    model: TranslationModel,
    commands: &Receiver<Command>,
    events: &Sender<TranslationEvent>,
) -> Result<()> {
    // Sending fails only while the application is shutting down.
    let emit = |event| {
        let _ = events.send_blocking(event);
    };
    let mut translator = Translator::load(models, model)?;
    emit(TranslationEvent::Ready);
    let mut queue = Queue::default();
    let mut next_draft = Instant::now();
    let mut last_draft: Option<(Request, String)> = None;
    loop {
        let draft_delay = next_draft.saturating_duration_since(Instant::now());
        let command = commands.try_recv().ok();
        let request = match command {
            Some(_) => None,
            None => queue.next(draft_delay.is_zero()),
        };
        let Some(request) = request else {
            let command = match command {
                Some(command) => Ok(command),
                None if queue.is_empty() => {
                    commands.recv().map_err(|_| RecvTimeoutError::Disconnected)
                }
                // Wait for something new, but not past the time a draft is due.
                None => commands.recv_timeout(draft_delay),
            };
            match command {
                Ok(Command::Translate(request)) => queue.push(request),
                Ok(Command::UseModel(model)) => {
                    let kept = translator.model;
                    if let Err(error) = translator.use_model(model) {
                        let reason = format!("{error:#}");
                        translator.use_model(kept)?;
                        emit(TranslationEvent::ModelRejected { kept, reason });
                    }
                    last_draft = None;
                    emit(TranslationEvent::Ready);
                }
                Err(RecvTimeoutError::Timeout) => {}
                Err(RecvTimeoutError::Disconnected) => return Ok(()),
            }
            continue;
        };

        let text = match &last_draft {
            // The final wording is often the same as that of the last draft.
            Some((draft, text)) if draft.asks_the_same_as(&request) => Some(text.clone()),
            _ => translator.translate(&request)?,
        };
        let Some(text) = text else {
            emit(TranslationEvent::Unsupported(request));
            continue;
        };
        if matches!(request.subject, Subject::Draft(..)) {
            next_draft = Instant::now() + DRAFT_INTERVAL;
            last_draft = Some((request.clone(), text.clone()));
        }
        emit(TranslationEvent::Translated {
            request: request.clone(),
            text: text.clone(),
        });
        // The user has the translation already, so this delays nothing but the next.
        if let Some(alternative) = translator.alternative(&request, &text)? {
            emit(TranslationEvent::Ambiguous {
                request,
                alternative,
            });
        }
    }
}

/// Orders requests by how much the user is waiting for them.
#[derive(Default)]
struct Queue {
    /// At most one for each track.
    drafts: Vec<Request>,
    /// Ordered by position in the transcript.
    sentences: Vec<Request>,
}

impl Queue {
    fn push(&mut self, request: Request) {
        // Requests made before the language or the transcript changed are obsolete.
        self.sentences
            .retain(|queued| queued.to == request.to && queued.generation == request.generation);
        match request.subject {
            Subject::Draft(track, _) => {
                self.forget_draft(track);
                self.drafts.push(request);
            }
            Subject::Sentence(position) => {
                // A finished sentence replaces the draft it grew out of.
                self.forget_draft(request.track);
                let index = self.sentences.partition_point(
                    |queued| matches!(queued.subject, Subject::Sentence(other) if other < position),
                );
                self.sentences.insert(index, request);
            }
        }
    }

    fn forget_draft(&mut self, track: Track) {
        self.drafts.retain(|draft| draft.track != track);
    }

    fn is_empty(&self) -> bool {
        self.drafts.is_empty() && self.sentences.is_empty()
    }

    /// Takes what was just said first, then the draft if it is due, then older
    /// sentences, starting with those closest to what the user is reading.
    fn next(&mut self, is_draft_due: bool) -> Option<Request> {
        let is_live = !self.sentences.is_empty() && self.sentences.len() <= MAX_LIVE_SENTENCES;
        if is_live {
            return Some(self.sentences.remove(0));
        }
        if is_draft_due && !self.drafts.is_empty() {
            return Some(self.drafts.remove(0));
        }
        self.sentences.pop()
    }
}

/// The loaded translation model.
pub struct Translator {
    models: ModelStore,
    model: TranslationModel,
    /// `None` only while switching to another model.
    server: Option<Server>,
}

impl Translator {
    pub fn load(models: ModelStore, model: TranslationModel) -> Result<Self> {
        let mut translator = Self {
            models,
            model,
            server: None,
        };
        translator.use_model(model)?;
        Ok(translator)
    }

    fn use_model(&mut self, model: TranslationModel) -> Result<()> {
        // There may not be enough memory for both, so unload the last one first.
        self.server = None;
        let path = self.models.path(Model::Translation(model));
        self.server = Some(Server::start(&self.models.llama_server(), &path)?);
        self.model = model;
        Ok(())
    }

    /// Returns `None` if the model does not know the language to translate to.
    pub fn translate(&mut self, request: &Request) -> Result<Option<String>> {
        let Some(prompt) = prompt::prompt(self.model, request) else {
            return Ok(None);
        };
        let answer = match &self.server {
            Some(server) => server.complete(&prompt),
            None => Err(anyhow!("it is not running")),
        };
        let answer = answer.or_else(|error| {
            warn!("restarting the translation model: {error:#}");
            self.use_model(self.model)?;
            let server = self.server.as_ref().context("it did not start")?;
            server.complete(&prompt)
        })?;
        Ok(Some(
            answer.split_whitespace().collect::<Vec<_>>().join(" "),
        ))
    }

    /// Finds a different way to understand a finished sentence, if there is one.
    fn alternative(&mut self, request: &Request, text: &str) -> Result<Option<String>> {
        let is_finished = matches!(request.subject, Subject::Sentence(_));
        if !is_finished || request.context.is_empty() || !doubt::is_terse(&request.text) {
            return Ok(None);
        }
        let without_context = Request {
            context: Vec::new(),
            ..request.clone()
        };
        let alternative = self.translate(&without_context)?;
        Ok(alternative.filter(|alternative| doubt::differs(text, alternative)))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn request(subject: Subject, to: &str) -> Request {
        Request {
            track: Track::Conversation,
            subject,
            text: "Hello".into(),
            context: Vec::new(),
            to: Language::from_code(to).unwrap(),
            generation: 0,
        }
    }

    fn next(queue: &mut Queue, is_draft_due: bool) -> Option<Subject> {
        queue.next(is_draft_due).map(|request| request.subject)
    }

    #[test]
    fn finished_sentences_replace_drafts() {
        let mut queue = Queue::default();
        queue.push(request(Subject::Draft(Track::Conversation, 0), "de"));
        queue.push(request(Subject::Sentence(0), "de"));
        assert_eq!(next(&mut queue, true), Some(Subject::Sentence(0)));
        assert!(queue.is_empty());
    }

    #[test]
    fn new_sentences_come_first_and_in_order() {
        let mut queue = Queue::default();
        queue.push(request(Subject::Sentence(1), "de"));
        queue.push(request(Subject::Sentence(0), "de"));
        queue.push(request(Subject::Draft(Track::Conversation, 2), "de"));
        assert_eq!(next(&mut queue, true), Some(Subject::Sentence(0)));
        assert_eq!(next(&mut queue, true), Some(Subject::Sentence(1)));
        assert_eq!(next(&mut queue, false), None);
        assert!(!queue.is_empty());
        assert_eq!(
            next(&mut queue, true),
            Some(Subject::Draft(Track::Conversation, 2))
        );
    }

    #[test]
    fn tracks_do_not_disturb_each_other() {
        let mut queue = Queue::default();
        let own = Request {
            track: Track::User,
            ..request(Subject::Draft(Track::User, 0), "de")
        };
        queue.push(own);
        queue.push(request(Subject::Draft(Track::Conversation, 0), "de"));
        queue.push(request(Subject::Sentence(0), "de"));
        assert_eq!(next(&mut queue, true), Some(Subject::Sentence(0)));
        assert_eq!(next(&mut queue, true), Some(Subject::Draft(Track::User, 0)));
        assert!(queue.is_empty());
    }

    #[test]
    fn drafts_come_before_the_backlog() {
        let mut queue = Queue::default();
        for position in 0..20 {
            queue.push(request(Subject::Sentence(position), "de"));
        }
        queue.push(request(Subject::Draft(Track::Conversation, 20), "de"));
        assert_eq!(
            next(&mut queue, true),
            Some(Subject::Draft(Track::Conversation, 20))
        );
        assert_eq!(next(&mut queue, true), Some(Subject::Sentence(19)));
    }

    #[test]
    fn changing_the_language_drops_queued_work() {
        let mut queue = Queue::default();
        queue.push(request(Subject::Sentence(0), "de"));
        queue.push(request(Subject::Sentence(1), "fr"));
        assert_eq!(next(&mut queue, true), Some(Subject::Sentence(1)));
        assert!(queue.is_empty());
    }
}
