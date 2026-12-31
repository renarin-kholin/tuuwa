//! The main screen: choosing what to listen to and reading along.

use std::fs;
use std::path::PathBuf;
use std::sync::mpsc;
use std::time::{Duration, Instant};

use async_channel::{Receiver, Sender};
use gpui_kit::assets::IconName;
use gpui_kit::component::button::{Button, ButtonVariants as _};
use gpui_kit::component::input::{Input, InputEvent, InputState};
use gpui_kit::component::scroll::ScrollableElement as _;
use gpui_kit::component::select::{Select, SelectEvent, SelectState};
use gpui_kit::component::spinner::Spinner;
use gpui_kit::component::tooltip::Tooltip;
use gpui_kit::component::{ActiveTheme as _, Disableable as _, Icon, Sizable as _, h_flex, v_flex};
use gpui_kit::prelude::*;
use gpui_kit::{
    AnyElement, AnyWindowHandle, App, ClipboardItem, Context, Entity, FollowMode, FontWeight, Hsla,
    ListAlignment, ListState, SharedString, Subscription, Task, Window, div, hsla, list, px,
};
use jiff::Timestamp;
use tracing::{error, warn};

use super::captions::{self, Caption};
use super::guide;
use super::history::{History, HistoryEvent, describe_date};
use super::pickers::{
    LanguageItems, MicrophoneItems, SourceItems, microphone_items, source_items, spoken_languages,
    target_languages,
};
use super::settings::{SettingsEvent, SettingsPage};
use crate::audio::{AudioEvent, AudioService, AudioSource, SourceId, SourceKind, Track};
use crate::desktop;
use crate::history::{Conversation, ConversationId, Library};
use crate::language::Language;
use crate::models::{ModelChoice, ModelStore};
use crate::settings::{Purpose, Settings};
use crate::speech::{self, Session, Speaker, SpeechEvent};
use crate::transcript::{Draft, Transcript, Translation, format_time};
use crate::translation::{self, Request, TranslationEvent};
use crate::update::{self, Update};

/// How long to wait before saving changes, so that they are saved together.
const SAVE_DELAY: Duration = Duration::from_secs(2);
/// How long captions stay after they were spoken.
const CAPTION_DURATION: Duration = Duration::from_secs(8);
/// Finished sentences shown as captions at most.
const CAPTION_COUNT: usize = 2;

pub struct Workspace {
    // `None` if PipeWire is unavailable, which `problem` then explains.
    audio: Option<AudioService>,
    models: ModelStore,
    speech: Sender<speech::Command>,
    translator: mpsc::Sender<translation::Command>,

    settings: Settings,
    sources: Vec<AudioSource>,
    source: Option<AudioSource>,
    listening: Listening,
    speech_ready: bool,
    translation_ready: bool,
    forget_speakers: bool,
    problem: Option<SharedString>,

    /// The current conversation.
    transcript: Transcript,
    started: Option<Start>,
    /// The saved conversation shown in place of the current one, if any.
    opened: Option<Opened>,
    /// Rows of whichever conversation is shown.
    rows: ListState,
    renaming: Option<Renaming>,

    library: Library,
    history: Entity<History>,
    shows_history: bool,
    /// Saves the current conversation after a while.
    saving: Option<Task<()>>,
    captions: Option<AnyWindowHandle>,
    settings_page: Option<(Entity<SettingsPage>, Subscription)>,
    updating: Option<Updating>,

    source_select: Entity<SelectState<SourceItems>>,
    microphone_select: Entity<SelectState<MicrophoneItems>>,
    spoken_select: Entity<SelectState<LanguageItems<Option<Language>>>>,
    target_select: Entity<SelectState<LanguageItems<Language>>>,
    _subscriptions: Vec<Subscription>,
    _tasks: Vec<Task<()>>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Listening {
    Stopped,
    Connecting,
    Active,
    /// The source went away, for example because playback was paused.
    Waiting,
}

/// When the current conversation started.
#[derive(Clone, Copy)]
struct Start {
    /// For measuring how much time has passed.
    instant: Instant,
    /// For telling the user.
    timestamp: Timestamp,
}

impl Start {
    fn now() -> Self {
        Self {
            instant: Instant::now(),
            timestamp: Timestamp::now(),
        }
    }
}

/// How far an update has got.
enum Updating {
    Available(Update),
    /// The share of the download that is complete.
    Installing(Update, f32),
    /// The new version is used from the next start on.
    Installed(PathBuf),
}

struct Opened {
    id: ConversationId,
    conversation: Conversation,
    transcript: Transcript,
}

struct Renaming {
    speaker: Speaker,
    /// The row whose label was clicked.
    row: usize,
    input: Entity<InputState>,
    _subscription: Subscription,
}

impl Workspace {
    pub fn new(models: ModelStore, window: &mut Window, cx: &mut Context<Self>) -> Self {
        let (speech, speech_commands) = async_channel::unbounded();
        let (translator, translator_commands) = mpsc::channel();
        let (audio_events, audio_updates) = async_channel::unbounded();
        let (speech_events, speech_updates) = async_channel::unbounded();
        let (translation_events, translation_updates) = async_channel::unbounded();

        let audio = AudioService::spawn(audio_events);
        let settings = Settings::load();
        let choice = settings.models;
        let threads = speech::spawn(models.clone(), choice, speech_commands, speech_events)
            .and_then(|()| {
                let models = models.clone();
                translation::spawn(models, choice, translator_commands, translation_events)
            });
        let problem = audio
            .as_ref()
            .err()
            .or(threads.as_ref().err())
            .map(|error| format!("{error:#}").into());

        let tasks = vec![
            Self::handle(audio_updates, Self::on_audio_event, window, cx),
            Self::handle(speech_updates, Self::on_speech_event, window, cx),
            Self::handle(translation_updates, Self::on_translation_event, window, cx),
        ];
        let library = Library::open_default();
        let problem = problem.or(library
            .as_ref()
            .err()
            .map(|error| format!("{error:#}").into()));
        let library = library.unwrap_or_else(|_| Library::new(std::env::temp_dir()));
        let mut this = Self::build(speech, translator, settings, models, library, window, cx);
        this.audio = audio.ok();
        this.problem = problem;
        this._tasks = tasks;
        // Nobody who builds Tuuwa themselves needs to be told about releases.
        if this.settings.checks_for_updates && !cfg!(debug_assertions) {
            Self::check_for_updates(cx);
        }
        this
    }

    /// Creates the view without the threads that do the work.
    fn build(
        speech: Sender<speech::Command>,
        translator: mpsc::Sender<translation::Command>,
        settings: Settings,
        models: ModelStore,
        library: Library,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let history =
            cx.new(|cx| History::new(library.clone(), settings.saves_conversations, window, cx));
        let source_select =
            cx.new(|cx| SelectState::new(source_items(&[]), None, window, cx).searchable(true));
        let microphone_select = cx.new(|cx| {
            let items = microphone_items(&[]);
            let mut state = SelectState::new(items, None, window, cx);
            state.set_selected_value(&settings.microphone, window, cx);
            state
        });
        let spoken_select = cx.new(|cx| {
            let mut state = SelectState::new(spoken_languages(), None, window, cx).searchable(true);
            state.set_selected_value(&settings.spoken, window, cx);
            state
        });
        let target_select = cx.new(|cx| {
            let mut state = SelectState::new(target_languages(), None, window, cx).searchable(true);
            state.set_selected_value(&settings.target, window, cx);
            state
        });
        let subscriptions = vec![
            cx.subscribe(&history, |this, _, event, cx| {
                this.on_history_event(event, cx)
            }),
            // Whichever way the application ends, nothing must be lost.
            cx.on_release(|this, _| this.save()),
            cx.on_app_quit(|this, _| {
                this.save();
                async {}
            }),
            cx.subscribe(&source_select, |this, _, event, cx| {
                let SelectEvent::Confirm(source) = event;
                this.select_source(*source, cx);
            }),
            cx.subscribe(&microphone_select, |this, _, event, cx| {
                let SelectEvent::Confirm(name) = event;
                this.select_microphone(name.clone().flatten(), cx);
            }),
            cx.subscribe(&spoken_select, |this, _, event, cx| {
                let SelectEvent::Confirm(language) = event;
                this.select_spoken(language.flatten(), cx);
            }),
            cx.subscribe(&target_select, |this, _, event, cx| {
                if let SelectEvent::Confirm(Some(language)) = event {
                    this.select_target(*language, cx);
                }
            }),
        ];

        let rows = ListState::new(0, ListAlignment::Top, px(400.));
        rows.set_follow_mode(FollowMode::Tail);

        Self {
            audio: None,
            models,
            speech,
            translator,
            transcript: Transcript::new(settings.target),
            settings,
            sources: Vec::new(),
            source: None,
            listening: Listening::Stopped,
            speech_ready: false,
            translation_ready: false,
            forget_speakers: false,
            problem: None,
            started: None,
            opened: None,
            rows,
            renaming: None,
            library,
            history,
            shows_history: false,
            saving: None,
            captions: None,
            settings_page: None,
            updating: None,
            source_select,
            microphone_select,
            spoken_select,
            target_select,
            _subscriptions: subscriptions,
            _tasks: Vec::new(),
        }
    }

    /// Passes everything a background thread reports to `handler`.
    fn handle<E: 'static>(
        events: Receiver<E>,
        handler: fn(&mut Self, E, &mut Window, &mut Context<Self>),
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Task<()> {
        cx.spawn_in(window, async move |this, cx| {
            while let Ok(event) = events.recv().await {
                let update = this.update_in(cx, |this, window, cx| {
                    handler(this, event, window, cx);
                    cx.notify();
                });
                if update.is_err() {
                    return;
                }
            }
        })
    }

    fn on_audio_event(&mut self, event: AudioEvent, window: &mut Window, cx: &mut Context<Self>) {
        match event {
            AudioEvent::SourcesChanged(sources) => self.update_sources(sources, window, cx),
            AudioEvent::Capturing(Track::Conversation) if self.listening != Listening::Stopped => {
                self.listening = Listening::Active;
            }
            AudioEvent::SourceLost(Track::Conversation) if self.listening != Listening::Stopped => {
                self.listening = Listening::Waiting;
            }
            AudioEvent::Capturing(_) | AudioEvent::SourceLost(_) => {}
            AudioEvent::CaptureFailed(Track::Conversation, message) => {
                self.stop();
                self.problem = Some(format!("Could not listen to this source: {message}").into());
            }
            AudioEvent::CaptureFailed(Track::User, message) => {
                self.problem = Some(format!("Could not use your microphone: {message}").into());
            }
            AudioEvent::Disconnected(message) => {
                self.stop();
                self.audio = None;
                self.problem = Some(format!("Lost the connection to PipeWire: {message}").into());
            }
        }
    }

    fn update_sources(
        &mut self,
        sources: Vec<AudioSource>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.sources = sources;
        if let Some(selected) = &self.source {
            // Follow the source if it was restarted under a new identity.
            let current = self
                .sources
                .iter()
                .find(|source| source.id == selected.id)
                .or_else(|| {
                    self.sources
                        .iter()
                        .find(|source| source.is_successor_of(selected))
                });
            if let Some(current) = current {
                self.source = Some(current.clone());
            }
        }
        let selected = self.source.as_ref().map(|source| source.id);
        self.source_select.update(cx, |select, cx| {
            select.set_items(source_items(&self.sources), window, cx);
            match selected {
                Some(id) => select.set_selected_value(&id, window, cx),
                None => select.set_selected_index(None, window, cx),
            }
        });
        self.microphone_select.update(cx, |select, cx| {
            select.set_items(microphone_items(&self.sources), window, cx);
            select.set_selected_value(&self.settings.microphone, window, cx);
        });
    }

    /// The user's microphone, if it is wanted and connected.
    fn microphone(&self) -> Option<&AudioSource> {
        let name = self.settings.microphone.as_ref()?;
        let microphone = self
            .sources
            .iter()
            .find(|source| source.kind == SourceKind::Microphone && source.name == *name)?;
        // It must not be heard twice.
        let is_followed = self
            .source
            .as_ref()
            .is_some_and(|source| source.id == microphone.id);
        (!is_followed).then_some(microphone)
    }

    fn on_speech_event(&mut self, event: SpeechEvent, _: &mut Window, cx: &mut Context<Self>) {
        match event {
            SpeechEvent::Ready => self.speech_ready = true,
            SpeechEvent::ModelRejected { kept, reason } => {
                self.reject_model(|models| models.speech = kept, &reason, cx);
            }
            SpeechEvent::Draft {
                track,
                text,
                language,
            } => {
                let request = self.transcript.set_draft(track, text, language);
                self.request_translations(request);
                self.refresh_rows(self.transcript.entries().len());
            }
            SpeechEvent::Sentence {
                id,
                track,
                text,
                language,
                speaker,
            } => {
                let at = self
                    .started
                    .map(|started| started.instant.elapsed())
                    .unwrap_or_default();
                let request = self.transcript.push(id, track, text, language, speaker, at);
                self.request_translations(request);
                self.refresh_rows(self.transcript.entries().len() - 1);
                self.save_soon(cx);
            }
            SpeechEvent::SpeakerChanged { id, speaker } => {
                if self.transcript.set_speaker(id, speaker) {
                    // The label of the sentence after it may change as well.
                    self.refresh_rows(0);
                    self.save_soon(cx);
                }
            }
            SpeechEvent::Failed(message) => {
                self.stop();
                self.problem = Some(format!("Speech recognition stopped: {message}").into());
            }
        }
    }

    fn on_translation_event(
        &mut self,
        event: TranslationEvent,
        _: &mut Window,
        cx: &mut Context<Self>,
    ) {
        match event {
            TranslationEvent::Ready => self.translation_ready = true,
            TranslationEvent::ModelRejected { kept, reason } => {
                self.reject_model(|models| models.translation = kept, &reason, cx);
            }
            TranslationEvent::Unsupported(request) => {
                if let Some(row) = self.transcript.untranslatable(&request) {
                    self.refresh_row(row);
                }
            }
            TranslationEvent::Translated { request, text } => {
                if let Some(row) = self.transcript.translated(&request, text) {
                    self.refresh_row(row);
                    self.save_soon(cx);
                }
            }
            TranslationEvent::Ambiguous {
                request,
                alternative,
            } => {
                if let Some(row) = self.transcript.doubted(&request, alternative) {
                    self.refresh_row(row);
                    self.save_soon(cx);
                }
            }
            TranslationEvent::Failed(message) => {
                self.problem = Some(format!("Translation stopped: {message}").into());
            }
        }
    }

    fn request_translations(&self, requests: impl IntoIterator<Item = Request>) {
        for request in requests {
            if self
                .translator
                .send(translation::Command::Translate(request))
                .is_err()
            {
                warn!("the translation thread is no longer running");
                return;
            }
        }
    }

    /// The conversation on the screen.
    fn shown(&self) -> &Transcript {
        match &self.opened {
            Some(opened) => &opened.transcript,
            None => &self.transcript,
        }
    }

    /// Tells the list that a row of the current conversation changed.
    fn refresh_row(&self, row: usize) {
        if self.opened.is_none() {
            self.rows.remeasure_items(row..row + 1);
        }
    }

    /// Tells the list that the rows of the current conversation from `first` on
    /// changed, appeared or vanished.
    fn refresh_rows(&mut self, first: usize) {
        if self.opened.is_some() {
            return;
        }
        let count = self.row_count();
        let first = first.min(count);
        let known = self.rows.item_count();
        if count != known {
            let unchanged = first.min(known);
            self.rows.splice(unchanged..known, count - unchanged);
        } else {
            self.rows.remeasure_items(first..count);
        }
    }

    fn row_count(&self) -> usize {
        let shown = self.shown();
        shown.entries().len() + shown.drafts().len()
    }

    fn select_source(&mut self, id: Option<SourceId>, cx: &mut Context<Self>) {
        self.source = id.and_then(|id| self.sources.iter().find(|source| source.id == id).cloned());
        if self.listening != Listening::Stopped {
            self.start();
        }
        cx.notify();
    }

    fn select_microphone(&mut self, name: Option<String>, cx: &mut Context<Self>) {
        self.settings.microphone = name;
        self.save_settings();
        if self.listening != Listening::Stopped {
            self.start();
        }
        cx.notify();
    }

    fn select_purpose(&mut self, purpose: Purpose, cx: &mut Context<Self>) {
        self.settings.purpose = Some(purpose);
        self.save_settings();
        cx.notify();
    }

    fn select_spoken(&mut self, language: Option<Language>, cx: &mut Context<Self>) {
        self.settings.spoken = language;
        self.save_settings();
        if self.listening != Listening::Stopped {
            self.start();
        }
        cx.notify();
    }

    fn select_target(&mut self, language: Language, cx: &mut Context<Self>) {
        self.settings.target = language;
        self.save_settings();
        if !translation::supports(self.settings.models.translation, language) {
            self.problem = Some(
                format!(
                    "The chosen model cannot translate to {}. Choose another one in the settings.",
                    language.name()
                )
                .into(),
            );
        }
        let requests = self.transcript.set_target(language);
        self.request_translations(requests);
        self.refresh_rows(0);
        cx.notify();
    }

    fn check_for_updates(cx: &mut Context<Self>) {
        let check = cx.background_spawn(async { update::check() });
        cx.spawn(async move |this, cx| {
            match check.await {
                Ok(Some(update)) => {
                    // Fails only if the window was closed in the meantime.
                    let _ = this.update(cx, |this, cx| {
                        this.updating = Some(Updating::Available(update));
                        cx.notify();
                    });
                }
                Ok(None) => {}
                // There may be no connection, which is fine.
                Err(error) => warn!("{error:#}"),
            }
        })
        .detach();
    }

    fn install_update(&mut self, update: Update, cx: &mut Context<Self>) {
        self.updating = Some(Updating::Installing(update.clone(), 0.));
        let (progress, updates) = async_channel::bounded(1);
        let install = cx.background_spawn({
            let update = update.clone();
            async move {
                update.install(|share| {
                    // Skip updates while the interface is busy with the last one.
                    let _ = progress.try_send(share);
                })
            }
        });
        cx.spawn(async move |this, cx| {
            while let Ok(share) = updates.recv().await {
                let shown = this.update(cx, |this, cx| {
                    this.updating = Some(Updating::Installing(update.clone(), share));
                    cx.notify();
                });
                if shown.is_err() {
                    return;
                }
            }
            let result = install.await;
            // Fails only if the window was closed in the meantime.
            let _ = this.update(cx, |this, cx| {
                match result {
                    Ok(path) => this.updating = Some(Updating::Installed(path)),
                    Err(error) => {
                        this.updating = Some(Updating::Available(update));
                        this.problem = Some(format!("Could not update: {error:#}").into());
                    }
                }
                cx.notify();
            });
        })
        .detach();
        cx.notify();
    }

    fn render_update(&self, cx: &mut Context<Self>) -> Option<impl IntoElement + use<>> {
        let bar = h_flex()
            .gap_2()
            .px_4()
            .py_2()
            .bg(cx.theme().muted)
            .text_sm();
        let text = |text: String| div().flex_1().min_w_0().child(text);
        let button = |id: &'static str, label: &'static str| Button::new(id).small().label(label);
        Some(match self.updating.as_ref()? {
            Updating::Available(update) => {
                let page = update.page.clone();
                let bar = bar
                    .child(text(format!("Tuuwa {} is available.", update.version)))
                    .child(
                        button("news", "What is new")
                            .ghost()
                            .on_click(move |_, _, cx| cx.open_url(&page)),
                    )
                    .when(update.is_installable(), |this| {
                        let update = update.clone();
                        this.child(button("update", "Update").primary().on_click(cx.listener(
                            move |this, _, _, cx| this.install_update(update.clone(), cx),
                        )))
                    });
                bar.child(
                    Button::new("later")
                        .ghost()
                        .small()
                        .icon(IconName::X)
                        .tooltip("Not now")
                        .on_click(cx.listener(|this, _, _, cx| {
                            this.updating = None;
                            cx.notify();
                        })),
                )
            }
            Updating::Installing(update, share) => bar.child(text(format!(
                "Downloading Tuuwa {}: {:.0}%",
                update.version,
                share * 100.
            ))),
            Updating::Installed(path) => {
                let path = path.clone();
                bar.child(text("The update is installed.".into())).child(
                    button("restart", "Restart Tuuwa")
                        .primary()
                        .on_click(cx.listener(move |this, _, _, cx| {
                            this.save();
                            cx.set_restart_path(path.clone());
                            cx.restart();
                        })),
                )
            }
        })
    }

    pub fn settings(&self) -> &Settings {
        &self.settings
    }

    /// Changes settings that need nothing else to be done.
    pub fn change_settings(&mut self, change: impl FnOnce(&mut Settings), cx: &mut Context<Self>) {
        change(&mut self.settings);
        self.save_settings();
        if let Some((page, _)) = &self.settings_page {
            let settings = self.settings.clone();
            page.update(cx, |page, cx| page.sync(settings, cx));
        }
        cx.notify();
    }

    /// Takes over what the user chose on the settings page.
    fn apply_settings(&mut self, settings: Settings, window: &mut Window, cx: &mut Context<Self>) {
        let last = std::mem::replace(&mut self.settings, settings);
        self.save_settings();
        let settings = &self.settings;
        if (settings.appearance, settings.text_size) != (last.appearance, last.text_size) {
            super::apply_appearance(settings, window, cx);
        }
        if self.settings.shows_in_menu != last.shows_in_menu {
            let result = if self.settings.shows_in_menu {
                desktop::add_to_menu()
            } else {
                desktop::remove_from_menu()
            };
            if let Err(error) = result {
                self.problem = Some(format!("{error:#}").into());
            }
        }
        if self.settings.saves_conversations != last.saves_conversations {
            let is_saving = self.settings.saves_conversations;
            self.history
                .update(cx, |history, cx| history.set_saving(is_saving, cx));
            self.save();
        }
        self.use_models(last.models);
        cx.notify();
    }

    /// Switches from the `last` models to those in the settings.
    fn use_models(&mut self, last: ModelChoice) {
        let ModelChoice {
            speech,
            translation,
        } = self.settings.models;
        let mut is_running = true;
        if speech != last.speech {
            self.speech_ready = false;
            is_running &= self
                .speech
                .try_send(speech::Command::UseModel(speech))
                .is_ok();
            // The model can only be replaced between two sessions.
            if self.listening != Listening::Stopped {
                self.start();
            }
        }
        if translation != last.translation {
            self.translation_ready = false;
            is_running &= self
                .translator
                .send(translation::Command::UseModel(translation))
                .is_ok();
        }
        if !is_running {
            self.problem = Some("Restart Tuuwa to use the new model.".into());
        }
    }

    /// Goes back to the last model, as the new one could not be loaded.
    fn reject_model(
        &mut self,
        restore: impl FnOnce(&mut ModelChoice),
        reason: &str,
        cx: &mut Context<Self>,
    ) {
        self.change_settings(|settings| restore(&mut settings.models), cx);
        self.problem = Some(format!("Could not use the new model: {reason}").into());
    }

    fn open_settings(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let (models, settings) = (self.models.clone(), self.settings.clone());
        let page = cx.new(|_| SettingsPage::new(models, settings));
        let subscription = cx.subscribe_in(&page, window, |this, _, event, window, cx| {
            match event {
                SettingsEvent::Changed(settings) => {
                    this.apply_settings(settings.clone(), window, cx);
                }
                SettingsEvent::ShowConversations => {
                    let directory = this.library.directory();
                    // It only exists once something was saved.
                    if fs::create_dir_all(directory).is_ok() {
                        cx.open_with_system(directory);
                    }
                }
                SettingsEvent::Closed => this.settings_page = None,
            }
            cx.notify();
        });
        self.settings_page = Some((page, subscription));
        cx.notify();
    }

    fn save_settings(&self) {
        if let Err(error) = self.settings.save() {
            error!("{error:#}");
        }
    }

    /// Starts listening to the selected source, or switches over to it.
    fn start(&mut self) {
        let (Some(audio), Some(source)) = (&self.audio, &self.source) else {
            return;
        };
        self.problem = None;
        let (sink, samples) = async_channel::unbounded();
        let session = Session {
            audio: samples,
            language: self.settings.spoken,
            forget_speakers: std::mem::take(&mut self.forget_speakers),
        };
        if self
            .speech
            .try_send(speech::Command::Transcribe(session))
            .is_err()
        {
            self.problem = Some("Speech recognition is not running. Restart Tuuwa.".into());
            return;
        }
        // Replacing the capture closes the previous session's channel.
        let mut sources = vec![(Track::Conversation, source.id)];
        sources.extend(
            self.microphone()
                .map(|microphone| (Track::User, microphone.id)),
        );
        audio.start(sources, sink);
        self.listening = Listening::Connecting;
        self.started.get_or_insert_with(Start::now);
    }

    fn stop(&mut self) {
        if let Some(audio) = &self.audio {
            audio.stop();
        }
        self.listening = Listening::Stopped;
    }

    /// Begins a new conversation. The last one can be found in the history.
    fn start_over(&mut self, cx: &mut Context<Self>) {
        self.save();
        self.transcript.clear();
        self.renaming = None;
        self.started = None;
        self.forget_speakers = true;
        self.rows.reset(self.row_count());
        if self.listening != Listening::Stopped {
            self.start();
        }
        self.refresh_history(cx);
    }

    /// The current conversation as it should be saved, if it should be.
    fn to_save(&self) -> Option<(ConversationId, Conversation)> {
        let started = self.started?.timestamp;
        if !self.settings.saves_conversations || self.transcript.entries().is_empty() {
            return None;
        }
        let conversation =
            Conversation::new(started, self.source_name(), self.transcript.to_saved());
        Some((ConversationId::new(started), conversation))
    }

    fn save(&mut self) {
        self.saving = None;
        if let Some((id, conversation)) = self.to_save()
            && let Err(error) = self.library.save(&id, &conversation)
        {
            error!("{error:#}");
            self.problem = Some(format!("{error:#}").into());
        }
    }

    fn save_soon(&mut self, cx: &mut Context<Self>) {
        if self.saving.is_some() || !self.settings.saves_conversations {
            return;
        }
        self.saving = Some(cx.spawn(async move |this, cx| {
            cx.background_executor().timer(SAVE_DELAY).await;
            // Fails only if the window was closed, which saves as well.
            let _ = this.update(cx, |this, cx| {
                this.save();
                cx.notify();
            });
        }));
    }

    fn refresh_history(&self, cx: &mut Context<Self>) {
        if self.shows_history {
            let current = self.to_save().map(|(id, _)| id);
            self.history
                .update(cx, |history, cx| history.refresh(current, cx));
        }
    }

    fn toggle_history(&mut self, cx: &mut Context<Self>) {
        self.shows_history = !self.shows_history;
        self.refresh_history(cx);
        cx.notify();
    }

    fn on_history_event(&mut self, event: &HistoryEvent, cx: &mut Context<Self>) {
        match event {
            HistoryEvent::Open(id) => self.open(id.clone()),
            HistoryEvent::SavingChanged(is_saving) => {
                let is_saving = *is_saving;
                self.change_settings(|settings| settings.saves_conversations = is_saving, cx);
                self.save();
            }
        }
        cx.notify();
    }

    /// Shows a saved conversation, or the current one.
    fn open(&mut self, id: Option<ConversationId>) {
        self.renaming = None;
        self.opened = id.and_then(|id| match self.library.load(&id) {
            Ok(conversation) => Some(Opened {
                id,
                transcript: conversation.transcript.clone().into(),
                conversation,
            }),
            Err(error) => {
                self.problem = Some(format!("{error:#}").into());
                None
            }
        });
        self.rows.reset(self.row_count());
        if self.opened.is_none() {
            self.rows.set_follow_mode(FollowMode::Tail);
            self.rows.scroll_to_end();
        } else {
            self.rows.set_follow_mode(FollowMode::Normal);
        }
    }

    /// Lets the user choose where to store the shown conversation as a text file.
    fn export(&mut self, cx: &mut Context<Self>) {
        let conversation = match &self.opened {
            Some(opened) => opened.conversation.clone(),
            None => Conversation::new(
                self.started
                    .map_or_else(Timestamp::now, |start| start.timestamp),
                self.source_name(),
                self.transcript.to_saved(),
            ),
        };
        let text = self.shown().to_plain_text();
        let directory = dirs::document_dir()
            .or_else(dirs::home_dir)
            .unwrap_or_default();
        let path = cx.prompt_for_new_path(&directory, Some(&conversation.file_name()));
        cx.spawn(async move |this, cx| {
            let result = match path.await {
                Ok(Ok(Some(path))) => fs::write(path, text).map_err(Into::into),
                Ok(Err(error)) => Err(error),
                // The user changed their mind.
                Ok(Ok(None)) | Err(_) => Ok(()),
            };
            if let Err(error) = result {
                // Fails only if the window was closed in the meantime.
                let _ = this.update(cx, |this, cx| {
                    this.problem = Some(format!("Could not export: {error:#}").into());
                    cx.notify();
                });
            }
        })
        .detach();
    }

    fn source_name(&self) -> String {
        self.source
            .as_ref()
            .map_or_else(|| "Conversation".to_owned(), |source| source.name.clone())
    }

    /// What was just said in the current conversation, the latest last.
    pub fn captions(&self) -> Vec<Caption> {
        let now = self
            .started
            .map(|started| started.instant.elapsed())
            .unwrap_or_default();
        let transcript = &self.transcript;
        let entries = transcript.entries();
        let latest = &entries[entries.len().saturating_sub(CAPTION_COUNT)..];
        let finished = latest
            .iter()
            .filter(|entry| now.saturating_sub(entry.at) < CAPTION_DURATION)
            .map(|entry| Caption {
                speaker: entry.speaker.map(|speaker| transcript.resolve(speaker)),
                name: transcript.speaker_name(entry.speaker),
                text: match &entry.translation {
                    Translation::Done {
                        text,
                        alternative: Some(other),
                    } if self.settings.shows_alternatives => format!("{text} (or: {other})"),
                    _ => entry.readable().to_owned(),
                },
                is_draft: false,
            });
        let drafts = transcript.drafts().iter().map(|draft| Caption {
            speaker: None,
            name: match draft.track {
                Track::Conversation => "…".to_owned(),
                Track::User => transcript.speaker_name(Some(Speaker::User)),
            },
            text: draft.readable().to_owned(),
            is_draft: true,
        });
        finished.chain(drafts).collect()
    }

    fn open_captions(&mut self, window: &Window, cx: &mut Context<Self>) {
        let workspace = cx.entity();
        // Show them on the screen the user is looking at.
        let display = window.display(cx).or_else(|| cx.primary_display());
        let screen = captions::Screen {
            display: display.as_ref().map(|display| display.id()),
            size: display.map_or(window.viewport_size(), |display| display.bounds().size),
        };
        cx.spawn(async move |this, cx| {
            let window = captions::open(workspace, screen, cx).await;
            // Fails only if the main window was closed in the meantime.
            let _ = this.update(cx, |this, cx| {
                match window {
                    Ok(window) => this.captions = Some(window),
                    Err(error) => {
                        this.problem = Some(format!("Could not show captions: {error:#}").into());
                    }
                }
                cx.notify();
            });
        })
        .detach();
    }

    pub fn close_captions(&mut self, cx: &mut Context<Self>) {
        if let Some(captions) = self.captions.take() {
            // The captions themselves may have asked for this.
            cx.defer(move |cx| {
                // Fails only if they were closed already.
                let _ = captions.update(cx, |_, window, _| window.remove_window());
            });
        }
        cx.notify();
    }

    fn start_renaming(
        &mut self,
        speaker: Speaker,
        row: usize,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let name = self.shown().speaker_name(Some(speaker));
        let input = cx.new(|cx| InputState::new(window, cx).default_value(name));
        input.update(cx, |input, cx| input.focus(window, cx));
        let subscription = cx.subscribe(&input, |this, input, event, cx| {
            if matches!(event, InputEvent::PressEnter { .. } | InputEvent::Blur)
                && let Some(renaming) = this.renaming.take()
            {
                let name = input.read(cx).value();
                this.rename_speaker(renaming.speaker, &name, cx);
                cx.notify();
            }
        });
        self.renaming = Some(Renaming {
            speaker,
            row,
            input,
            _subscription: subscription,
        });
        cx.notify();
    }

    fn rename_speaker(&mut self, speaker: Speaker, name: &str, cx: &mut Context<Self>) {
        let Some(opened) = &mut self.opened else {
            self.transcript.rename_speaker(speaker, name);
            self.save_soon(cx);
            return;
        };
        opened.transcript.rename_speaker(speaker, name);
        opened.conversation.transcript = opened.transcript.to_saved();
        if let Err(error) = self.library.save(&opened.id, &opened.conversation) {
            self.problem = Some(format!("{error:#}").into());
        }
    }

    /// Says which saved conversation is shown, and leads back to the current one.
    fn render_opened(&self, cx: &mut Context<Self>) -> Option<impl IntoElement + use<>> {
        let opened = self.opened.as_ref()?;
        let Conversation {
            source, started, ..
        } = &opened.conversation;
        Some(
            h_flex()
                .justify_between()
                .gap_3()
                .px_4()
                .py_2()
                .bg(cx.theme().muted)
                .text_sm()
                .child(
                    div()
                        .min_w_0()
                        .truncate()
                        .child(format!("{source}, {}", describe_date(*started))),
                )
                .child(
                    Button::new("back")
                        .outline()
                        .small()
                        .icon(IconName::Radio)
                        .label("Current conversation")
                        .on_click(cx.listener(|this, _, _, cx| {
                            this.open(None);
                            this.history.update(cx, |history, cx| history.deselect(cx));
                            cx.notify();
                        })),
                ),
        )
    }

    fn render_toolbar(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let is_stopped = self.listening == Listening::Stopped;
        let field = |label: &'static str, control: AnyElement| {
            v_flex()
                .gap_1()
                .min_w_0()
                .child(
                    div()
                        .text_xs()
                        .text_color(cx.theme().muted_foreground)
                        .child(label),
                )
                .child(control)
        };
        let source = Select::new(&self.source_select)
            .placeholder("Choose an app or device")
            .search_placeholder("Search")
            .accessibility_label("Listen to")
            .menu_width(px(420.))
            .into_any_element();
        let microphone = Select::new(&self.microphone_select)
            .placeholder("Not included")
            .accessibility_label("Your microphone")
            .menu_width(px(320.))
            .into_any_element();
        let spoken = Select::new(&self.spoken_select)
            .search_placeholder("Search")
            .accessibility_label("Spoken language")
            .into_any_element();
        let target = Select::new(&self.target_select)
            .search_placeholder("Search")
            .accessibility_label("Translate to")
            .into_any_element();

        h_flex()
            .items_end()
            .gap_3()
            .px_4()
            .py_3()
            .border_b_1()
            .border_color(cx.theme().border)
            .child(field("Listen to", source).flex_1())
            .child(field("Your voice", microphone).w(px(170.)))
            .child(field("Spoken", spoken).w(px(140.)))
            .child(field("Translate to", target).w(px(140.)))
            .child(if is_stopped {
                Button::new("start")
                    .primary()
                    .icon(IconName::Play)
                    .label("Start")
                    .disabled(self.source.is_none() || self.audio.is_none())
                    .on_click(cx.listener(|this, _, _, cx| {
                        this.start();
                        cx.notify();
                    }))
            } else {
                Button::new("stop")
                    .icon(IconName::Square)
                    .label("Stop")
                    .on_click(cx.listener(|this, _, _, cx| {
                        this.stop();
                        cx.notify();
                    }))
            })
    }

    fn render_problem(&self, cx: &mut Context<Self>) -> Option<impl IntoElement + use<>> {
        let problem = self.problem.clone()?;
        Some(
            h_flex()
                .gap_3()
                .justify_between()
                .px_4()
                .py_2()
                .bg(cx.theme().danger.opacity(0.12))
                .text_sm()
                .child(div().min_w_0().child(problem))
                .child(
                    Button::new("dismiss")
                        .ghost()
                        .small()
                        .icon(IconName::X)
                        .tooltip("Dismiss")
                        .on_click(cx.listener(|this, _, _, cx| {
                            this.problem = None;
                            cx.notify();
                        })),
                ),
        )
    }

    fn render_transcript(&self, cx: &mut Context<Self>) -> AnyElement {
        if self.shown().is_empty() {
            return self.render_placeholder(cx).into_any_element();
        }
        let is_scrolled_up = self.opened.is_none() && !self.rows.is_following_tail();
        div()
            .relative()
            .size_full()
            .child(
                list(
                    self.rows.clone(),
                    cx.processor(|this, row, _, cx| this.render_row(row, cx)),
                )
                .size_full()
                .py_3(),
            )
            .vertical_scrollbar(&self.rows)
            .when(is_scrolled_up, |this| {
                this.child(
                    h_flex()
                        .absolute()
                        .bottom_3()
                        .w_full()
                        .justify_center()
                        .child(
                            Button::new("latest")
                                .primary()
                                .small()
                                .icon(IconName::ArrowDown)
                                .label("Jump to latest")
                                .on_click(cx.listener(|this, _, _, cx| {
                                    this.rows.set_follow_mode(FollowMode::Tail);
                                    this.rows.scroll_to_end();
                                    cx.notify();
                                })),
                        ),
                )
            })
            .into_any_element()
    }

    fn render_placeholder(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let purpose = self.settings.purpose.unwrap_or_default();
        let progress = guide::Progress {
            source: self.source.as_ref().map(|source| source.name.clone()),
            has_microphone: self.microphone().is_some(),
            is_listening: self.listening != Listening::Stopped,
        };
        let this = cx.entity();
        v_flex()
            .size_full()
            .items_center()
            .justify_center()
            .gap_6()
            .p_4()
            .child(guide::purposes(purpose, cx, move |purpose, cx| {
                this.update(cx, |this, cx| this.select_purpose(purpose, cx));
            }))
            .child(guide::checklist(purpose, &progress, cx))
    }

    fn render_row(&mut self, row: usize, cx: &mut Context<Self>) -> AnyElement {
        let sentences = self.shown().entries().len();
        if row < sentences {
            return self.render_entry(row, cx).into_any_element();
        }
        match self.shown().drafts().get(row - sentences) {
            Some(draft) => render_draft(draft, cx).into_any_element(),
            None => div().into_any_element(),
        }
    }

    fn render_entry(&self, row: usize, cx: &mut Context<Self>) -> impl IntoElement + use<> {
        let transcript = self.shown();
        let entries = transcript.entries();
        let entry = &entries[row];
        // Consecutive sentences of one speaker share a label.
        let is_continuation = row.checked_sub(1).is_some_and(|previous| {
            let resolve =
                |speaker: Option<Speaker>| speaker.map(|speaker| transcript.resolve(speaker));
            resolve(entries[previous].speaker) == resolve(entry.speaker)
        });
        let speaker = entry.speaker.map(|speaker| transcript.resolve(speaker));
        let details = match entry.language {
            Some(language) => format!("{}  {}", format_time(entry.at), language.name()),
            None => format_time(entry.at),
        };
        let (translation, alternative) = match &entry.translation {
            Translation::Done { text, alternative } => (Some(text.clone()), alternative.clone()),
            Translation::Pending => (Some("…".to_owned()), None),
            Translation::NotNeeded | Translation::Unavailable => (None, None),
        };
        let label = (!is_continuation).then(|| {
            v_flex().child(self.render_speaker(row, speaker, cx)).child(
                div()
                    .text_xs()
                    .text_color(cx.theme().muted_foreground)
                    .child(details),
            )
        });
        row_layout(
            label,
            speaker_color(speaker, cx.theme().is_dark()),
            v_flex()
                .child(render_text(entry.text.clone(), translation, cx))
                .children(
                    alternative
                        .filter(|_| self.settings.shows_alternatives)
                        .map(|text| render_alternative(row, &text, cx)),
                ),
        )
        .when(!is_continuation, |this| this.pt_4())
    }

    fn render_speaker(
        &self,
        row: usize,
        speaker: Option<Speaker>,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        if let Some(renaming) = &self.renaming
            && renaming.row == row
        {
            return Input::new(&renaming.input)
                .xsmall()
                .aria_label("Speaker name")
                .into_any_element();
        }
        let name = self.shown().speaker_name(speaker);
        let label = div()
            .text_sm()
            .truncate()
            .font_weight(FontWeight::SEMIBOLD)
            .text_color(speaker_color(speaker, cx.theme().is_dark()))
            .child(name);
        match speaker {
            Some(speaker) => label
                .id(("speaker", row))
                .cursor_pointer()
                .hover(|style| style.underline())
                .tooltip(|window, cx| {
                    Tooltip::new("Rename. Two speakers with the same name become one.")
                        .build(window, cx)
                })
                .on_click(cx.listener(move |this, _, window, cx| {
                    this.start_renaming(speaker, row, window, cx);
                }))
                .into_any_element(),
            None => label.into_any_element(),
        }
    }

    fn render_status(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let has_entries = !self.shown().entries().is_empty();
        let is_busy = self.loading().is_some();
        let speakers = self.shown().speaker_count();
        h_flex()
            .justify_between()
            .gap_3()
            .px_4()
            .py_1()
            .border_t_1()
            .border_color(cx.theme().border)
            .text_sm()
            .text_color(cx.theme().muted_foreground)
            .child(
                h_flex()
                    .min_w_0()
                    .gap_2()
                    .child(
                        Button::new("history")
                            .ghost()
                            .small()
                            .icon(IconName::PanelLeft)
                            .label("History")
                            .tooltip("Show saved conversations")
                            .toggled(self.shows_history)
                            .on_click(cx.listener(|this, _, _, cx| this.toggle_history(cx))),
                    )
                    .child(
                        Button::new("captions")
                            .ghost()
                            .small()
                            .icon(IconName::Captions)
                            .label("Captions")
                            .tooltip("Show captions above all other windows")
                            .toggled(self.captions.is_some())
                            .on_click(cx.listener(|this, _, window, cx| {
                                if this.captions.is_some() {
                                    this.close_captions(cx);
                                } else {
                                    this.open_captions(window, cx);
                                }
                            })),
                    )
                    .child(
                        Button::new("settings")
                            .ghost()
                            .small()
                            .icon(IconName::Settings)
                            .label("Settings")
                            .on_click(cx.listener(|this, _, window, cx| {
                                this.open_settings(window, cx);
                            })),
                    )
                    .when(is_busy, |this| this.child(Spinner::new().xsmall()))
                    .when(!is_busy && self.listening == Listening::Active, |this| {
                        this.child(div().size_2().rounded_full().bg(cx.theme().success))
                    })
                    .child(div().truncate().child(self.status())),
            )
            .child(
                h_flex()
                    .flex_shrink_0()
                    .gap_1()
                    .when(speakers > 0, |this| {
                        let noun = if speakers == 1 { "speaker" } else { "speakers" };
                        this.child(div().px_2().child(format!("{speakers} {noun}")))
                    })
                    .child(
                        Button::new("copy")
                            .ghost()
                            .small()
                            .icon(IconName::Copy)
                            .label("Copy")
                            .tooltip("Copy the whole transcript")
                            .disabled(!has_entries)
                            .on_click(cx.listener(|this, _, _, cx| {
                                let text = this.shown().to_plain_text();
                                cx.write_to_clipboard(ClipboardItem::new_string(text));
                            })),
                    )
                    .child(
                        Button::new("export")
                            .ghost()
                            .small()
                            .icon(IconName::FileDown)
                            .label("Export")
                            .tooltip("Store the transcript as a text file")
                            .disabled(!has_entries)
                            .on_click(cx.listener(|this, _, _, cx| this.export(cx))),
                    )
                    .child(
                        Button::new("new")
                            .ghost()
                            .small()
                            .icon(IconName::Plus)
                            .label("New")
                            .tooltip(if self.settings.saves_conversations {
                                "Start a new conversation. This one stays in the history."
                            } else {
                                "Start a new conversation. This one is not saved."
                            })
                            .disabled(self.transcript.is_empty() || self.opened.is_some())
                            .on_click(cx.listener(|this, _, _, cx| {
                                this.start_over(cx);
                                cx.notify();
                            })),
                    ),
            )
    }

    /// What is still being loaded, unless that failed.
    fn loading(&self) -> Option<&'static str> {
        match (self.speech_ready, self.translation_ready) {
            _ if self.problem.is_some() => None,
            (false, _) => Some("Loading speech recognition"),
            (true, false) => Some("Loading translation"),
            (true, true) => None,
        }
    }

    fn status(&self) -> String {
        let source = self
            .source
            .as_ref()
            .map_or("the source", |source| source.name.as_str());
        if let Some(loading) = self.loading() {
            return loading.into();
        }
        match self.listening {
            Listening::Stopped => "Not listening".into(),
            Listening::Connecting => format!("Connecting to {source}"),
            Listening::Active => format!("Listening to {source}"),
            Listening::Waiting => format!("Waiting for {source} to play sound again"),
        }
    }
}

impl Render for Workspace {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        if let Some((page, _)) = &self.settings_page {
            return page.clone().into_any_element();
        }
        v_flex()
            .size_full()
            .child(self.render_toolbar(cx))
            .children(self.render_update(cx))
            .children(self.render_problem(cx))
            .child(
                h_flex()
                    .flex_1()
                    .min_h_0()
                    .items_stretch()
                    .when(self.shows_history, |this| this.child(self.history.clone()))
                    .child(
                        v_flex()
                            .flex_1()
                            .min_w_0()
                            .children(self.render_opened(cx))
                            .child(div().flex_1().min_h_0().child(self.render_transcript(cx))),
                    ),
            )
            .child(self.render_status(cx))
            .into_any_element()
    }
}

/// Places a label beside a text, with a line in the speaker's color in between.
fn row_layout(
    label: Option<impl IntoElement>,
    color: Hsla,
    text: impl IntoElement,
) -> gpui_kit::Div {
    h_flex()
        // Without a definite width, long sentences would not wrap.
        .w_full()
        .items_stretch()
        .gap_3()
        .px_4()
        .pb_1()
        .child(div().w(px(132.)).flex_shrink_0().children(label))
        .child(div().w(px(2.)).flex_shrink_0().rounded_full().bg(color))
        .child(div().flex_1().min_w_0().child(text))
}

fn render_draft(draft: &Draft, cx: &App) -> impl IntoElement + use<> {
    let muted = cx.theme().muted_foreground;
    let label = h_flex()
        .gap_2()
        .text_sm()
        .text_color(muted)
        .child(Spinner::new().xsmall().color(muted))
        .child(match draft.track {
            Track::Conversation => "Speaking",
            Track::User => "You",
        });
    let text = render_text(draft.text.clone(), draft.translation.clone(), cx);
    row_layout(Some(label), muted, text).pt_4().opacity(0.75)
}

/// Warns that a remark depends on context, and says how else it could be meant.
fn render_alternative(row: usize, text: &str, cx: &App) -> impl IntoElement + use<> {
    const EXPLANATION: &str = "Short remarks like this one depend on the context, \
                               so the translation may be wrong.";
    h_flex()
        .id(("alternative", row))
        .gap_1()
        .text_sm()
        .text_color(cx.theme().warning)
        .items_start()
        .child(
            Icon::new(IconName::CircleQuestionMark)
                .xsmall()
                .flex_shrink_0()
                .mt_1(),
        )
        .child(
            div()
                .flex_1()
                .min_w_0()
                .child(format!("Could also mean: {text}")),
        )
        .tooltip(|window, cx| Tooltip::new(EXPLANATION).build(window, cx))
}

/// Shows text with its translation below. Whichever the user can read stands out.
fn render_text(text: String, translation: Option<String>, cx: &App) -> impl IntoElement + use<> {
    let is_translated = translation.is_some();
    v_flex()
        .child(
            div()
                .when(is_translated, |this| {
                    this.text_sm().text_color(cx.theme().muted_foreground)
                })
                .child(text),
        )
        .when_some(translation, |this, translation| {
            this.child(div().child(translation))
        })
}

/// Picks a distinct color for each speaker, however many there are.
pub fn speaker_color(speaker: Option<Speaker>, is_dark: bool) -> Hsla {
    /// Steps by this fraction of the color wheel never come close to each other.
    const GOLDEN_RATIO: f32 = 0.618_034;
    const FIRST_HUE: f32 = 0.6;
    match speaker {
        Some(Speaker::User) => hsla(0., 0., if is_dark { 0.98 } else { 0.04 }, 1.),
        Some(Speaker::Other(index)) => {
            let hue = (FIRST_HUE + index as f32 * GOLDEN_RATIO).fract();
            let lightness = if is_dark { 0.7 } else { 0.4 };
            hsla(hue, 0.65, lightness, 1.)
        }
        None => hsla(0., 0., if is_dark { 0.63 } else { 0.45 }, 1.),
    }
}

#[cfg(test)]
mod tests {
    use std::sync::Arc;
    use std::sync::atomic::{AtomicU64, Ordering};
    use std::time::Duration;

    use gpui_kit::component::{Theme, ThemeMode};
    use gpui_kit::test::TestWindowExt as _;
    use gpui_kit::{
        AnyWindowHandle, Bounds, HeadlessAppContext, Keystroke, MouseButton, MouseDownEvent,
        MouseUpEvent, PlatformInput, Point, TestAppContext, WindowBounds, WindowOptions, point,
        size,
    };

    use super::*;
    use crate::models::SpeechModel;
    use crate::settings::{Appearance, CaptionPlace, TextSize};
    use crate::speech::SentenceId;
    use crate::translation::Subject;
    use crate::ui::Assets;

    fn language(code: &str) -> Language {
        Language::from_code(code).unwrap()
    }

    fn settings() -> Settings {
        Settings {
            target: language("en"),
            spoken: None,
            microphone: None,
            purpose: None,
            saves_conversations: true,
            checks_for_updates: false,
            shows_in_menu: false,
            shows_alternatives: true,
            models: ModelChoice::default(),
            appearance: Appearance::System,
            text_size: TextSize::Medium,
            caption_place: CaptionPlace::default(),
            caption_size: TextSize::Medium,
        }
    }

    fn models() -> ModelStore {
        ModelStore::new("/nonexistent")
    }

    /// Takes the next translation request, skipping nothing.
    fn next_request(queue: &mpsc::Receiver<translation::Command>) -> Request {
        match queue.try_recv() {
            Ok(translation::Command::Translate(request)) => request,
            _ => panic!("nothing is to be translated"),
        }
    }

    /// A library in a directory that is new for each test.
    fn library() -> Library {
        static NEXT: AtomicU64 = AtomicU64::new(0);
        let number = NEXT.fetch_add(1, Ordering::Relaxed);
        let directory = concat!(env!("CARGO_MANIFEST_DIR"), "/target/test-conversations");
        Library::new(format!("{directory}/{}-{number}", std::process::id()))
    }

    fn sentence(text: &str, code: &str, speaker: usize) -> SpeechEvent {
        static NEXT: AtomicU64 = AtomicU64::new(0);
        SpeechEvent::Sentence {
            id: SentenceId(NEXT.fetch_add(1, Ordering::Relaxed)),
            track: Track::Conversation,
            text: text.into(),
            language: Some(language(code)),
            speaker: Some(match speaker {
                USER => Speaker::User,
                index => Speaker::Other(index),
            }),
        }
    }

    /// Stands for the user in test conversations.
    const USER: usize = usize::MAX;

    #[gpui_kit::test]
    fn sentences_are_shown_and_translated(cx: &mut TestAppContext) {
        cx.update(gpui_kit::init);
        let (sessions, _session_queue) = async_channel::unbounded();
        let (requests, request_queue) = mpsc::channel();
        let window = cx.add_window(|window, cx| {
            Workspace::build(
                sessions,
                requests,
                settings(),
                models(),
                library(),
                window,
                cx,
            )
        });

        window
            .update(cx, |this, window, cx| {
                this.on_speech_event(
                    SpeechEvent::Draft {
                        track: Track::Conversation,
                        text: "Guten".into(),
                        language: Some(language("de")),
                    },
                    window,
                    cx,
                );
                assert_eq!(this.rows.item_count(), 1);
                this.on_speech_event(sentence("Guten Tag.", "de", 0), window, cx);
                this.on_speech_event(sentence("Hello.", "en", 1), window, cx);
                assert_eq!(this.rows.item_count(), 2);
            })
            .unwrap();

        // The English sentence needs no translation.
        assert_eq!(
            next_request(&request_queue).subject,
            Subject::Draft(Track::Conversation, 0)
        );
        let request = next_request(&request_queue);
        assert_eq!(request.subject, Subject::Sentence(0));
        assert!(request_queue.try_recv().is_err());

        window
            .update(cx, |this, window, cx| {
                let event = TranslationEvent::Translated {
                    request,
                    text: "Good day.".into(),
                };
                this.on_translation_event(event, window, cx);
                assert_eq!(
                    this.transcript.entries()[0].translation,
                    Translation::Done {
                        text: "Good day.".into(),
                        alternative: None
                    }
                );
                this.start_over(cx);
                assert_eq!(this.rows.item_count(), 0);
                assert!(this.forget_speakers);
            })
            .unwrap();
    }

    #[gpui_kit::test]
    fn conversations_are_saved_and_reopened(cx: &mut TestAppContext) {
        cx.update(gpui_kit::init);
        let (sessions, _session_queue) = async_channel::unbounded();
        let (requests, _request_queue) = mpsc::channel();
        let library = library();
        let window = cx.add_window(|window, cx| {
            Workspace::build(
                sessions,
                requests,
                settings(),
                models(),
                library.clone(),
                window,
                cx,
            )
        });
        window
            .update(cx, |this, window, cx| {
                this.started = Some(Start::now());
                this.on_speech_event(sentence("First.", "en", 0), window, cx);
            })
            .unwrap();
        // Changes are saved after a while, without anybody asking for it.
        assert!(library.list().unwrap().is_empty());
        cx.executor().advance_clock(SAVE_DELAY * 2);
        cx.run_until_parked();
        let saved = library.list().unwrap();
        assert_eq!(saved[0].preview, "First.");

        window
            .update(cx, |this, window, cx| {
                this.start_over(cx);
                this.on_speech_event(sentence("Second.", "en", 0), window, cx);
                this.open(Some(saved[0].id.clone()));
                assert_eq!(this.shown().entries()[0].text, "First.");
                assert_eq!(this.rows.item_count(), 1);

                // The current conversation goes on in the meantime.
                this.on_speech_event(sentence("Third.", "en", 0), window, cx);
                assert_eq!(this.rows.item_count(), 1);
                this.rename_speaker(Speaker::Other(0), "Ada", cx);
                this.open(None);
                assert_eq!(this.rows.item_count(), 2);
                assert_eq!(
                    this.shown().speaker_name(Some(Speaker::Other(0))),
                    "Speaker 1"
                );
            })
            .unwrap();
        let renamed: Transcript = library.load(&saved[0].id).unwrap().transcript.into();
        assert_eq!(renamed.speaker_name(Some(Speaker::Other(0))), "Ada");
    }

    #[gpui_kit::test]
    fn nothing_is_saved_against_the_users_will(cx: &mut TestAppContext) {
        cx.update(gpui_kit::init);
        let (sessions, _session_queue) = async_channel::unbounded();
        let (requests, _request_queue) = mpsc::channel();
        let library = library();
        let settings = Settings {
            saves_conversations: false,
            ..settings()
        };
        let window = cx.add_window(|window, cx| {
            Workspace::build(
                sessions,
                requests,
                settings,
                models(),
                library.clone(),
                window,
                cx,
            )
        });
        window
            .update(cx, |this, window, cx| {
                this.started = Some(Start::now());
                this.on_speech_event(sentence("Secret.", "en", 0), window, cx);
                this.start_over(cx);
            })
            .unwrap();
        cx.executor().advance_clock(SAVE_DELAY * 2);
        cx.run_until_parked();
        assert!(library.list().unwrap().is_empty());
    }

    #[gpui_kit::test]
    fn models_are_switched_between_sessions(cx: &mut TestAppContext) {
        cx.update(gpui_kit::init);
        let (sessions, session_queue) = async_channel::unbounded();
        let (requests, request_queue) = mpsc::channel();
        let window = cx.add_window(|window, cx| {
            Workspace::build(
                sessions,
                requests,
                settings(),
                models(),
                library(),
                window,
                cx,
            )
        });
        window
            .update(cx, |this, _, cx| {
                (this.speech_ready, this.translation_ready) = (true, true);
                let last = this.settings.models;
                this.settings.models.speech = SpeechModel::WhisperSmall;
                this.use_models(last);
                assert_eq!(this.loading(), Some("Loading speech recognition"));
                assert!(matches!(
                    session_queue.try_recv(),
                    Ok(speech::Command::UseModel(SpeechModel::WhisperSmall))
                ));
                assert!(request_queue.try_recv().is_err());

                this.reject_model(|models| *models = last, "too large", cx);
                assert_eq!(this.settings.models, last);
                assert!(this.problem.is_some());
            })
            .unwrap();
    }

    #[gpui_kit::test]
    fn captions_show_what_was_just_said(cx: &mut TestAppContext) {
        cx.update(gpui_kit::init);
        let (sessions, _session_queue) = async_channel::unbounded();
        let (requests, _request_queue) = mpsc::channel();
        let window = cx.add_window(|window, cx| {
            Workspace::build(
                sessions,
                requests,
                settings(),
                models(),
                library(),
                window,
                cx,
            )
        });
        window
            .update(cx, |this, window, cx| {
                assert!(this.captions().is_empty());
                converse(this, window, cx);
                let captions = this.captions();
                assert_eq!(captions.len(), CAPTION_COUNT + 1);
                assert_eq!(captions[0].text, "No, thank you. (or: That's fine.)");
                assert!(captions[2].is_draft);

                // Only the sentence being spoken stays after a while.
                let start = this.started.as_mut().unwrap();
                start.instant = start.instant.checked_sub(CAPTION_DURATION).unwrap();
                assert_eq!(this.captions().len(), 1);
            })
            .unwrap();
    }

    /// Renders the main states to the directory in `TUUWA_SCREENSHOTS`.
    #[test]
    #[ignore = "needs a GPU and writes files"]
    fn screenshots() {
        let directory = std::env::var("TUUWA_SCREENSHOTS").expect("TUUWA_SCREENSHOTS is set");
        for (mode, name) in [(ThemeMode::Light, "light"), (ThemeMode::Dark, "dark")] {
            let mut cx = HeadlessAppContext::with_platform(
                gpui_kit::platform::current_platform(true).text_system(),
                Arc::new(Assets),
                gpui_kit::platform::current_headless_renderer,
            );
            cx.update(gpui_kit::init);
            cx.update(|cx| Theme::change(mode, None, cx));
            let (sessions, _session_queue) = async_channel::unbounded();
            let (requests, _request_queue) = mpsc::channel();
            let opening = cx.update(|cx| {
                let options = WindowOptions {
                    window_bounds: Some(WindowBounds::Windowed(Bounds {
                        origin: Point::default(),
                        size: size(px(900.), px(600.)),
                    })),
                    ..WindowOptions::default()
                };
                gpui_kit::open_window(options, cx, |window, cx| {
                    let workspace = cx.new(|cx| {
                        Workspace::build(
                            sessions,
                            requests,
                            settings(),
                            models(),
                            library(),
                            window,
                            cx,
                        )
                    });
                    cx.new(|_| crate::ui::Tuuwa::with_workspace(workspace))
                })
            });
            cx.run_until_parked();
            let window = cx.update(|cx| cx.windows()[0]);
            drop(opening);

            let capture = |cx: &mut HeadlessAppContext, state: &str| {
                cx.run_until_parked();
                cx.capture_screenshot(window)
                    .unwrap()
                    .save(format!("{directory}/{name}-{state}.png"))
                    .unwrap();
            };
            capture(&mut cx, "empty");
            update(&mut cx, window, converse);
            capture(&mut cx, "conversation");
            capture_captions(&mut cx, window, &format!("{directory}/{name}-captions.png"));
            update(&mut cx, window, talk_at_length);
            capture(&mut cx, "long");
            update(&mut cx, window, browse);
            cx.run_until_parked();
            capture(&mut cx, "history");
            update(&mut cx, window, |this, window, cx| {
                this.toggle_history(cx);
                this.open_settings(window, cx);
            });
            capture(&mut cx, "settings");
            update(&mut cx, window, |this, _, _| this.settings_page = None);
            cx.update_window(window, |_, window, cx| {
                let position = point(px(200.), px(85.));
                let button = MouseButton::Left;
                window.dispatch_event(
                    PlatformInput::MouseDown(MouseDownEvent {
                        button,
                        position,
                        click_count: 1,
                        ..MouseDownEvent::default()
                    }),
                    cx,
                );
                window.dispatch_event(
                    PlatformInput::MouseUp(MouseUpEvent {
                        button,
                        position,
                        click_count: 1,
                        ..MouseUpEvent::default()
                    }),
                    cx,
                );
            })
            .unwrap();
            for _ in 0..5 {
                // The menu fades in over a few frames.
                cx.update_window(window, |_, window, cx| window.render_frame(cx))
                    .unwrap();
                cx.advance_clock(Duration::from_millis(100));
                cx.run_until_parked();
            }
            capture(&mut cx, "sources");
            cx.update_window(window, |_, window, cx| {
                for key in ["down", "enter"] {
                    window.dispatch_keystroke(Keystroke::parse(key).unwrap(), cx);
                    window.render_frame(cx);
                }
            })
            .unwrap();
            cx.run_until_parked();
            update(&mut cx, window, |this, _, _| {
                let source = this.source.as_ref().expect("a source is selected");
                assert_eq!(source.name, "Discord");
            });
        }
    }

    /// Renders the captions of the workspace in `window`, which always look the same.
    fn capture_captions(cx: &mut HeadlessAppContext, window: AnyWindowHandle, path: &str) {
        let workspace = cx
            .update_window(window, |_, window, cx| workspace_of(window, cx))
            .unwrap();
        let captions = cx
            .open_window(size(px(960.), px(240.)), |_, cx| {
                cx.new(|cx| captions::Captions::new(workspace, captions::Kind::Popup, cx))
            })
            .unwrap();
        cx.run_until_parked();
        cx.capture_screenshot(captions.into())
            .unwrap()
            .save(path)
            .unwrap();
        cx.update_window(captions.into(), |_, window, _| window.remove_window())
            .unwrap();
    }

    fn workspace_of(window: &Window, cx: &App) -> Entity<Workspace> {
        window
            .root::<gpui_kit::base::Root>()
            .flatten()
            .and_then(|root| {
                root.read(cx)
                    .view()
                    .clone()
                    .downcast::<crate::ui::Tuuwa>()
                    .ok()
            })
            .and_then(|tuuwa| tuuwa.read(cx).workspace())
            .expect("the workspace is open")
    }

    fn update(
        cx: &mut HeadlessAppContext,
        window: AnyWindowHandle,
        change: fn(&mut Workspace, &mut Window, &mut Context<Workspace>),
    ) {
        cx.update_window(window, |_, window, cx| {
            let workspace = workspace_of(window, cx);
            workspace.update(cx, |this, cx| {
                change(this, window, cx);
                cx.notify();
            });
        })
        .unwrap();
    }

    fn converse(this: &mut Workspace, window: &mut Window, cx: &mut Context<Workspace>) {
        let source = |id, kind, name: &str, detail: Option<&str>| AudioSource {
            id: SourceId::new(id),
            kind,
            name: name.into(),
            detail: detail.map(str::to_owned),
        };
        let sources = vec![
            source(1, SourceKind::Application, "Firefox", Some("Team meeting")),
            source(2, SourceKind::Application, "Discord", None),
            source(3, SourceKind::Microphone, "Desk microphone", None),
            source(4, SourceKind::Output, "Headphones", None),
        ];
        this.source = sources.first().cloned();
        this.settings.microphone = Some("Desk microphone".into());
        this.on_audio_event(AudioEvent::SourcesChanged(sources), window, cx);
        this.speech_ready = true;
        this.translation_ready = true;
        this.listening = Listening::Active;

        for (seconds, speaker, code, text, translation) in [
            (
                64,
                0,
                "ja",
                "新人の佐藤くん、どう?",
                "What do you think of the new guy, Sato-kun?",
            ),
            (
                67,
                1,
                "ja",
                "真面目だけど、ちょっと抜けてる。",
                "He's serious, but a bit scatterbrained.",
            ),
            (
                71,
                0,
                "ja",
                "昨日も遅刻したらしいね。",
                "Looks like he was late again yesterday.",
            ),
            (
                74,
                0,
                "ja",
                "辞めないといいけど。",
                "I hope he doesn't quit.",
            ),
            (79, USER, "en", "Should I have a word with him?", ""),
            (82, 1, "ja", "結構です。", "No, thank you."),
            (
                85,
                2,
                "de",
                "Alles hat ein Ende, nur die Wurst hat zwei.",
                "Everything has an end, except the sausage, which has two.",
            ),
        ] {
            this.started = Instant::now()
                .checked_sub(Duration::from_secs(seconds))
                .map(|instant| Start {
                    instant,
                    ..Start::now()
                });
            let position = this.transcript.entries().len();
            this.on_speech_event(sentence(text, code, speaker), window, cx);
            if !translation.is_empty() {
                translate(this, Subject::Sentence(position), translation, window, cx);
            }
        }
        let doubtful = Request {
            track: Track::Conversation,
            subject: Subject::Sentence(5),
            text: String::new(),
            context: Vec::new(),
            to: language("en"),
            generation: 0,
        };
        let alternative = "That's fine.".into();
        let event = TranslationEvent::Ambiguous {
            request: doubtful,
            alternative,
        };
        this.on_translation_event(event, window, cx);
        let draft = SpeechEvent::Draft {
            track: Track::Conversation,
            text: "No te preocupes, ya lo tengo".into(),
            language: Some(language("es")),
        };
        this.on_speech_event(draft, window, cx);
        let position = this.transcript.entries().len();
        translate(
            this,
            Subject::Draft(Track::Conversation, position as u64),
            "Don't worry, I've got it",
            window,
            cx,
        );
    }

    /// Fills the history and opens a conversation from it.
    fn browse(this: &mut Workspace, _: &mut Window, cx: &mut Context<Workspace>) {
        let english = language("en");
        let mut first = None;
        for (hours, source, text) in [
            (3, "Discord", "Shall we play another round after dinner?"),
            (26, "Firefox", "Welcome everyone, let's get started."),
            (
                75,
                "Desk microphone",
                "The appointment is on Tuesday at ten.",
            ),
        ] {
            let mut transcript = Transcript::new(english);
            for (index, text) in [text, "That sounds good to me."].into_iter().enumerate() {
                let _ = transcript.push(
                    SentenceId(index as u64),
                    Track::Conversation,
                    text.into(),
                    Some(english),
                    Some(Speaker::Other(index)),
                    Duration::from_secs(index as u64 * 4),
                );
            }
            let started = Timestamp::now() - Duration::from_secs(hours * 3600);
            let conversation = Conversation::new(started, source.into(), transcript.to_saved());
            let id = ConversationId::new(started);
            this.library.save(&id, &conversation).unwrap();
            first.get_or_insert(id);
        }
        this.toggle_history(cx);
        this.history
            .update(cx, |history, cx| history.open(first, cx));
    }

    /// Adds sentences that need several lines, both finished and as a draft.
    fn talk_at_length(this: &mut Workspace, window: &mut Window, cx: &mut Context<Workspace>) {
        const TEXT: &str = "This was eight dollars, and somehow that includes the parts and the \
                            chip inside, the research and development, the certification costs \
                            and the middlemen involved in getting it from the factory to me.";
        let position = this.transcript.entries().len();
        this.on_speech_event(sentence(TEXT, "de", 0), window, cx);
        translate(this, Subject::Sentence(position), TEXT, window, cx);
        let event = TranslationEvent::Ambiguous {
            request: Request {
                track: Track::Conversation,
                subject: Subject::Sentence(position),
                text: String::new(),
                context: Vec::new(),
                to: language("en"),
                generation: 0,
            },
            alternative: TEXT.into(),
        };
        this.on_translation_event(event, window, cx);
        let draft = SpeechEvent::Draft {
            track: Track::Conversation,
            text: TEXT.into(),
            language: Some(language("en")),
        };
        this.on_speech_event(draft, window, cx);
    }

    fn translate(
        this: &mut Workspace,
        subject: Subject,
        translation: &str,
        window: &mut Window,
        cx: &mut Context<Workspace>,
    ) {
        let request = Request {
            track: Track::Conversation,
            subject,
            text: String::new(),
            context: Vec::new(),
            to: language("en"),
            generation: 0,
        };
        let text = translation.into();
        this.on_translation_event(TranslationEvent::Translated { request, text }, window, cx);
    }
}
