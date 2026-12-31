//! Translating sentences with NLLB on the CPU.

use std::path::Path;
use std::thread;

use anyhow::{Context as _, Result};
use async_channel::{Receiver, Sender};
use ct2rs::tokenizers::hf::Tokenizer;
use ct2rs::{Config, TranslationOptions, Translator as Model};
use tracing::error;

use crate::language::Language;
use crate::models::ModelStore;

/// More threads than this do not make a single sentence any faster.
const MAX_THREADS: usize = 4;
/// Alternatives considered at each word. With fewer, short remarks such as "Okay."
/// are often translated to something unrelated, while the time saved is minor.
const BEAM_SIZE: usize = 4;
/// Sentences translated at once while catching up on older text.
const BATCH: usize = 8;

/// What a translation belongs to.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Subject {
    /// The sentence being spoken, which will take this position in the transcript.
    /// Only the latest request matters.
    Draft(usize),
    /// A finished sentence, by its position in the transcript.
    Sentence(usize),
}

#[derive(Clone, Debug, PartialEq)]
pub struct Request {
    pub subject: Subject,
    pub text: String,
    pub from: Language,
    pub to: Language,
    /// Identifies the transcript, so results for a cleared one can be told apart.
    pub generation: u64,
}

#[derive(Clone, Debug, PartialEq)]
pub enum TranslationEvent {
    Translated { request: Request, text: String },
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
    let translator = Translator::load(&models.translation())?;
    let mut queue = Queue::default();
    loop {
        if queue.is_empty() {
            match requests.recv_blocking() {
                Ok(request) => queue.push(request),
                Err(_) => return Ok(()),
            }
        }
        while let Ok(request) = requests.try_recv() {
            queue.push(request);
        }
        let batch = queue.next_batch();
        let texts = translator.translate(&batch)?;
        for (request, text) in batch.into_iter().zip(texts) {
            let event = TranslationEvent::Translated { request, text };
            if events.send_blocking(event).is_err() {
                return Ok(());
            }
        }
    }
}

/// Orders requests by how much the user is waiting for them.
#[derive(Default)]
struct Queue {
    draft: Option<Request>,
    sentences: Vec<Request>,
}

impl Queue {
    fn push(&mut self, request: Request) {
        // Requests made before the language or the transcript changed are obsolete.
        self.sentences
            .retain(|queued| queued.to == request.to && queued.generation == request.generation);
        match request.subject {
            Subject::Draft(_) => self.draft = Some(request),
            Subject::Sentence(_) => {
                // A finished sentence replaces the draft it grew out of.
                self.draft = None;
                self.sentences.push(request);
            }
        }
    }

    fn is_empty(&self) -> bool {
        self.draft.is_none() && self.sentences.is_empty()
    }

    /// Takes the newest sentence first, then the draft, then older sentences.
    fn next_batch(&mut self) -> Vec<Request> {
        self.sentences.sort_by_key(|request| match request.subject {
            Subject::Draft(position) | Subject::Sentence(position) => position,
        });
        if self.sentences.len() <= 1
            && let Some(sentence) = self.sentences.pop()
        {
            return vec![sentence];
        }
        if let Some(draft) = self.draft.take() {
            return vec![draft];
        }
        let start = self.sentences.len().saturating_sub(BATCH);
        self.sentences.split_off(start)
    }
}

pub struct Translator(Model<Tokenizer>);

impl Translator {
    pub fn load(model: &Path) -> Result<Self> {
        let threads = thread::available_parallelism().map_or(4, |threads| threads.get() / 2);
        let mut tokenizer = Tokenizer::new(model)?;
        // The tokenizer would mark every text as English. The markers are added below.
        tokenizer.disable_spacial_token();
        let config = Config {
            num_threads_per_replica: threads.clamp(1, MAX_THREADS),
            ..Config::default()
        };
        Model::with_tokenizer(model, tokenizer, &config)
            .map(Self)
            .context("could not load the translation model")
    }

    /// Translates `requests`, returning the results in the same order.
    pub fn translate(&self, requests: &[Request]) -> Result<Vec<String>> {
        let texts: Vec<_> = requests
            .iter()
            .map(|request| format!("{}{END_OF_SENTENCE}", request.text))
            .collect();
        let from: Vec<_> = requests
            .iter()
            .map(|request| vec![request.from.nllb_code()])
            .collect();
        let to: Vec<_> = requests
            .iter()
            .map(|request| vec![request.to.nllb_code()])
            .collect();
        let options = TranslationOptions {
            beam_size: BEAM_SIZE,
            // Keeps the model from getting stuck on a phrase.
            no_repeat_ngram_size: 4,
            ..TranslationOptions::default()
        };
        let results = self
            .0
            .translate_batch_with_source_and_target_prefix(&texts, &from, &to, &options, None)?;
        Ok(results
            .into_iter()
            .zip(requests)
            .map(|((text, _), request)| without_added_dash(&text, &request.text).to_owned())
            .collect())
    }
}

/// The model learned from film subtitles, where a dash introduces a speaker.
fn without_added_dash<'a>(translation: &'a str, original: &str) -> &'a str {
    let translation = translation.trim();
    match translation.strip_prefix("- ") {
        Some(rest) if !original.trim_start().starts_with('-') => rest.trim_start(),
        _ => translation,
    }
}

/// NLLB expects this token after the text.
const END_OF_SENTENCE: &str = "</s>";

#[cfg(test)]
mod tests {
    use super::*;

    fn request(subject: Subject, to: &str) -> Request {
        Request {
            subject,
            text: "Hello".into(),
            from: Language::from_code("en").unwrap(),
            to: Language::from_code(to).unwrap(),
            generation: 0,
        }
    }

    fn subjects(batch: &[Request]) -> Vec<Subject> {
        batch.iter().map(|request| request.subject).collect()
    }

    #[test]
    fn subtitle_dashes_are_removed() {
        assert_eq!(without_added_dash(" - Ja.", "Yes."), "Ja.");
        assert_eq!(without_added_dash("- Ja.", "- Yes."), "- Ja.");
        assert_eq!(without_added_dash("-5 Grad", "-5 degrees"), "-5 Grad");
    }

    #[test]
    fn finished_sentences_replace_drafts() {
        let mut queue = Queue::default();
        queue.push(request(Subject::Draft(9), "de"));
        queue.push(request(Subject::Sentence(0), "de"));
        assert_eq!(subjects(&queue.next_batch()), [Subject::Sentence(0)]);
        assert!(queue.is_empty());
    }

    #[test]
    fn drafts_come_before_the_backlog() {
        let mut queue = Queue::default();
        for index in 0..20 {
            queue.push(request(Subject::Sentence(index), "de"));
        }
        queue.push(request(Subject::Draft(9), "de"));
        assert_eq!(subjects(&queue.next_batch()), [Subject::Draft(9)]);
        let newest: Vec<_> = (12..20).map(Subject::Sentence).collect();
        assert_eq!(subjects(&queue.next_batch()), newest);
    }

    #[test]
    fn changing_the_language_drops_queued_work() {
        let mut queue = Queue::default();
        queue.push(request(Subject::Sentence(0), "de"));
        queue.push(request(Subject::Sentence(1), "fr"));
        assert_eq!(subjects(&queue.next_batch()), [Subject::Sentence(1)]);
        assert!(queue.is_empty());
    }
}
