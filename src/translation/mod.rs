//! Translating sentences in the context of their conversation.
//!
//! Many languages leave out what is clear from context. Japanese, for example,
//! rarely says who did something. A sentence can therefore only be translated well
//! together with what was said before it.

mod doubt;
mod server;

use std::sync::mpsc::{Receiver, RecvTimeoutError};
use std::thread;
use std::time::{Duration, Instant};

use anyhow::{Context as _, Result};
use async_channel::Sender;
use tracing::{error, warn};

use self::server::Server;
use crate::audio::Track;
use crate::language::Language;
use crate::models::ModelStore;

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

#[derive(Clone, Debug, PartialEq)]
pub enum TranslationEvent {
    /// The model is loaded.
    Ready,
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

/// Loads the model on a new thread, which then answers `requests`.
///
/// The thread ends when the `requests` channel closes.
pub fn spawn(
    models: ModelStore,
    requests: Receiver<Request>,
    events: Sender<TranslationEvent>,
) -> Result<()> {
    thread::Builder::new()
        .name("translation".into())
        .spawn(move || {
            if let Err(error) = run(&models, &requests, &events) {
                error!("translation failed: {error:#}");
                // Fails only while the application is shutting down.
                let _ = events.send_blocking(TranslationEvent::Failed(format!("{error:#}")));
            }
        })
        .context("could not start the translation thread")?;
    Ok(())
}

fn run(
    models: &ModelStore,
    requests: &Receiver<Request>,
    events: &Sender<TranslationEvent>,
) -> Result<()> {
    let mut translator = Translator::load(models)?;
    if events.send_blocking(TranslationEvent::Ready).is_err() {
        return Ok(());
    }
    let mut queue = Queue::default();
    let mut next_draft = Instant::now();
    let mut last_draft: Option<(Request, String)> = None;
    loop {
        for request in requests.try_iter() {
            queue.push(request);
        }
        let draft_delay = next_draft.saturating_duration_since(Instant::now());
        let Some(request) = queue.next(draft_delay.is_zero()) else {
            // Wait for the next request, but not past the time a draft is due.
            let received = if queue.is_empty() {
                requests.recv().map_err(|_| RecvTimeoutError::Disconnected)
            } else {
                requests.recv_timeout(draft_delay)
            };
            match received {
                Ok(request) => queue.push(request),
                Err(RecvTimeoutError::Timeout) => {}
                Err(RecvTimeoutError::Disconnected) => return Ok(()),
            }
            continue;
        };
        let text = match &last_draft {
            // The final wording is often the same as that of the last draft.
            Some((draft, text)) if draft.asks_the_same_as(&request) => text.clone(),
            _ => translator.translate(&request)?,
        };
        if matches!(request.subject, Subject::Draft(..)) {
            next_draft = Instant::now() + DRAFT_INTERVAL;
            last_draft = Some((request.clone(), text.clone()));
        }
        let event = TranslationEvent::Translated {
            request: request.clone(),
            text: text.clone(),
        };
        if events.send_blocking(event).is_err() {
            return Ok(());
        }
        // The user has the translation already, so this delays nothing but the next.
        if let Some(alternative) = translator.alternative(&request, &text)?
            && events
                .send_blocking(TranslationEvent::Ambiguous {
                    request,
                    alternative,
                })
                .is_err()
        {
            return Ok(());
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
    server: Server,
}

impl Translator {
    pub fn load(models: &ModelStore) -> Result<Self> {
        Ok(Self {
            models: models.clone(),
            server: Server::start(&models.llama_server(), &models.translation())?,
        })
    }

    pub fn translate(&mut self, request: &Request) -> Result<String> {
        self.ask(prompt(request))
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
        Ok(doubt::differs(text, &alternative).then_some(alternative))
    }

    fn ask(&mut self, prompt: Option<String>) -> Result<String> {
        let prompt = prompt.context("this language cannot be translated to")?;
        let answer = self.server.complete(&prompt).or_else(|error| {
            warn!("restarting the translation model: {error:#}");
            self.server = Server::start(&self.models.llama_server(), &self.models.translation())?;
            self.server.complete(&prompt)
        })?;
        Ok(answer.split_whitespace().collect::<Vec<_>>().join(" "))
    }
}

/// Phrases a request the way the model was trained to understand it.
fn prompt(request: &Request) -> Option<String> {
    let language = request.to.translation_name()?;
    let text = &request.text;
    if request.context.is_empty() {
        return Some(format!(
            "Translate the following text into {language}. Note that you should only output the \
             translated result without any additional explanation:\n\n{text}"
        ));
    }
    let context: Vec<_> = request
        .context
        .iter()
        .map(|line| format!("{}: {}", line.speaker, line.text))
        .collect();
    let context = context.join("\n");
    Some(format!(
        "[Background Information]\n{context}\n\nPlease translate the following text into \
         {language}, taking the provided background information into consideration.\n\n\
         [Source Text]\n{text}"
    ))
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
    fn prompts_contain_the_conversation() {
        let mut request = request(Subject::Sentence(1), "de");
        assert!(!prompt(&request).unwrap().contains("Background"));
        request.context.push(Line {
            speaker: "Ada".into(),
            text: "Hi!".into(),
        });
        let prompt = prompt(&request).unwrap();
        assert!(prompt.contains("Ada: Hi!"));
        assert!(prompt.contains("into German"));
        assert!(prompt.ends_with("Hello"));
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
