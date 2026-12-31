//! The main screen: choosing what to listen to and reading along.

use std::sync::mpsc;
use std::time::Instant;

use async_channel::{Receiver, Sender};
use gpui_kit::assets::IconName;
use gpui_kit::component::button::{Button, ButtonVariants as _};
use gpui_kit::component::input::{Input, InputEvent, InputState};
use gpui_kit::component::scroll::ScrollableElement as _;
use gpui_kit::component::select::{Select, SelectEvent, SelectState};
use gpui_kit::component::spinner::Spinner;
use gpui_kit::component::{
    ActiveTheme as _, Disableable as _, Sizable as _, StyledExt as _, h_flex, v_flex,
};
use gpui_kit::prelude::*;
use gpui_kit::{
    AnyElement, App, ClipboardItem, Context, Entity, FollowMode, FontWeight, Hsla, ListAlignment,
    ListState, SharedString, Subscription, Task, Window, div, hsla, list, px,
};
use tracing::{error, warn};

use super::large_emblem;
use super::pickers::{
    LanguageItems, SourceItems, source_items, spoken_languages, target_languages,
};
use crate::audio::{AudioEvent, AudioService, AudioSource, SourceId};
use crate::language::Language;
use crate::models::ModelStore;
use crate::settings::Settings;
use crate::speech::{self, Session, SpeakerId, SpeechEvent};
use crate::transcript::{Transcript, Translation, format_time};
use crate::translation::{self, Request, TranslationEvent};

pub struct Workspace {
    // `None` if PipeWire is unavailable, which `problem` then explains.
    audio: Option<AudioService>,
    sessions: Sender<Session>,
    requests: mpsc::Sender<Request>,

    settings: Settings,
    sources: Vec<AudioSource>,
    source: Option<AudioSource>,
    listening: Listening,
    speech_ready: bool,
    translation_ready: bool,
    forget_speakers: bool,
    problem: Option<SharedString>,

    transcript: Transcript,
    started: Option<Instant>,
    rows: ListState,
    renaming: Option<Renaming>,

    source_select: Entity<SelectState<SourceItems>>,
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

struct Renaming {
    speaker: SpeakerId,
    /// The row whose label was clicked.
    row: usize,
    input: Entity<InputState>,
    _subscription: Subscription,
}

impl Workspace {
    pub fn new(models: ModelStore, window: &mut Window, cx: &mut Context<Self>) -> Self {
        let (sessions, session_queue) = async_channel::unbounded();
        let (requests, request_queue) = mpsc::channel();
        let (audio_events, audio_updates) = async_channel::unbounded();
        let (speech_events, speech_updates) = async_channel::unbounded();
        let (translation_events, translation_updates) = async_channel::unbounded();

        let audio = AudioService::spawn(audio_events);
        let threads = speech::spawn(models.clone(), session_queue, speech_events)
            .and_then(|()| translation::spawn(models, request_queue, translation_events));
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
        let mut this = Self::build(sessions, requests, Settings::load(), window, cx);
        this.audio = audio.ok();
        this.problem = problem;
        this._tasks = tasks;
        this
    }

    /// Creates the view without the threads that do the work.
    fn build(
        sessions: Sender<Session>,
        requests: mpsc::Sender<Request>,
        settings: Settings,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let source_select =
            cx.new(|cx| SelectState::new(source_items(&[]), None, window, cx).searchable(true));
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
            cx.subscribe(&source_select, |this, _, event, cx| {
                let SelectEvent::Confirm(source) = event;
                this.select_source(*source, cx);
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
            sessions,
            requests,
            settings,
            sources: Vec::new(),
            source: None,
            listening: Listening::Stopped,
            speech_ready: false,
            translation_ready: false,
            forget_speakers: false,
            problem: None,
            transcript: Transcript::new(settings.target),
            started: None,
            rows,
            renaming: None,
            source_select,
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
            AudioEvent::Capturing if self.listening != Listening::Stopped => {
                self.listening = Listening::Active;
            }
            AudioEvent::SourceLost if self.listening != Listening::Stopped => {
                self.listening = Listening::Waiting;
            }
            AudioEvent::Capturing | AudioEvent::SourceLost => {}
            AudioEvent::CaptureFailed(message) => {
                self.stop();
                self.problem = Some(format!("Could not listen to this source: {message}").into());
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
    }

    fn on_speech_event(&mut self, event: SpeechEvent, _: &mut Window, _: &mut Context<Self>) {
        match event {
            SpeechEvent::Ready => self.speech_ready = true,
            SpeechEvent::Draft { text, language } => {
                let request = self.transcript.set_draft(text, language);
                self.request_translations(request);
                self.refresh_rows(self.transcript.entries().len());
            }
            SpeechEvent::Sentence {
                text,
                language,
                speaker,
            } => {
                let at = self
                    .started
                    .map(|started| started.elapsed())
                    .unwrap_or_default();
                let request = self.transcript.push(text, language, speaker, at);
                self.request_translations(request);
                self.refresh_rows(self.transcript.entries().len() - 1);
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
        _: &mut Context<Self>,
    ) {
        match event {
            TranslationEvent::Ready => self.translation_ready = true,
            TranslationEvent::Translated { request, text } => {
                if let Some(row) = self.transcript.translated(&request, text) {
                    self.rows.remeasure_items(row..row + 1);
                }
            }
            TranslationEvent::Failed(message) => {
                self.problem = Some(format!("Translation stopped: {message}").into());
            }
        }
    }

    fn request_translations(&self, requests: impl IntoIterator<Item = Request>) {
        for request in requests {
            if self.requests.send(request).is_err() {
                warn!("the translation thread is no longer running");
                return;
            }
        }
    }

    /// Tells the list that the rows from `first` on changed, appeared or vanished.
    fn refresh_rows(&mut self, first: usize) {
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
        self.transcript.entries().len() + usize::from(self.transcript.draft().is_some())
    }

    fn select_source(&mut self, id: Option<SourceId>, cx: &mut Context<Self>) {
        self.source = id.and_then(|id| self.sources.iter().find(|source| source.id == id).cloned());
        if self.listening != Listening::Stopped {
            self.start();
        }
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
        let requests = self.transcript.set_target(language);
        self.request_translations(requests);
        self.refresh_rows(0);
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
        if self.sessions.try_send(session).is_err() {
            self.problem = Some("Speech recognition is not running. Restart Tuuwa.".into());
            return;
        }
        // Replacing the capture closes the previous session's channel.
        audio.start(source.id, sink);
        self.listening = Listening::Connecting;
        self.started.get_or_insert_with(Instant::now);
    }

    fn stop(&mut self) {
        if let Some(audio) = &self.audio {
            audio.stop();
        }
        self.listening = Listening::Stopped;
    }

    fn clear(&mut self) {
        self.transcript.clear();
        self.renaming = None;
        self.rows.reset(self.row_count());
        self.started = None;
        self.forget_speakers = true;
        if self.listening != Listening::Stopped {
            self.start();
        }
    }

    fn start_renaming(
        &mut self,
        speaker: SpeakerId,
        row: usize,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let name = self.transcript.speaker_name(Some(speaker));
        let input = cx.new(|cx| InputState::new(window, cx).default_value(name));
        input.update(cx, |input, cx| input.focus(window, cx));
        let subscription = cx.subscribe(&input, |this, input, event, cx| {
            if matches!(event, InputEvent::PressEnter { .. } | InputEvent::Blur)
                && let Some(renaming) = this.renaming.take()
            {
                let name = input.read(cx).value();
                this.transcript.rename_speaker(renaming.speaker, &name);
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
            .child(field("Spoken", spoken).w(px(160.)))
            .child(field("Translate to", target).w(px(160.)))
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
        if self.transcript.is_empty() {
            return self.render_placeholder(cx).into_any_element();
        }
        let is_scrolled_up = !self.rows.is_following_tail();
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
        let (title, hint): (&str, String) = match (self.listening, &self.source) {
            (Listening::Stopped, None) => (
                "What do you want to follow?",
                "Choose an app, a microphone or everything playing on a device. \
                 Apps appear in the list once they play sound."
                    .into(),
            ),
            (Listening::Stopped, Some(source)) => {
                ("Ready", format!("Press Start to follow {}.", source.name))
            }
            _ => (
                "Listening",
                "Sentences appear here as soon as someone speaks.".into(),
            ),
        };
        v_flex()
            .size_full()
            .items_center()
            .justify_center()
            .gap_3()
            .child(large_emblem(cx))
            .child(div().text_lg().font_semibold().child(title.to_owned()))
            .child(
                div()
                    .max_w(px(400.))
                    .text_center()
                    .text_color(cx.theme().muted_foreground)
                    .child(hint),
            )
    }

    fn render_row(&mut self, row: usize, cx: &mut Context<Self>) -> AnyElement {
        match self.transcript.entries().get(row) {
            Some(_) => self.render_entry(row, cx).into_any_element(),
            None => self.render_draft(cx).into_any_element(),
        }
    }

    fn render_entry(&self, row: usize, cx: &mut Context<Self>) -> impl IntoElement + use<> {
        let entries = self.transcript.entries();
        let entry = &entries[row];
        // Consecutive sentences of one speaker share a label.
        let is_continuation = row
            .checked_sub(1)
            .is_some_and(|previous| entries[previous].speaker == entry.speaker);
        let details = match entry.language {
            Some(language) => format!("{}  {}", format_time(entry.at), language.name()),
            None => format_time(entry.at),
        };
        let translation = match &entry.translation {
            Translation::Done(text) => Some(text.clone()),
            Translation::Pending => Some("…".to_owned()),
            Translation::NotNeeded | Translation::Unavailable => None,
        };
        let label = (!is_continuation).then(|| {
            v_flex()
                .child(self.render_speaker(row, entry.speaker, cx))
                .child(
                    div()
                        .text_xs()
                        .text_color(cx.theme().muted_foreground)
                        .child(details),
                )
        });
        row_layout(
            label,
            speaker_color(entry.speaker, cx),
            render_text(entry.text.clone(), translation, cx),
        )
        .when(!is_continuation, |this| this.pt_4())
    }

    fn render_draft(&self, cx: &mut Context<Self>) -> impl IntoElement + use<> {
        let (text, translation) = self
            .transcript
            .draft()
            .map(|draft| (draft.text.clone(), draft.translation.clone()))
            .unwrap_or_default();
        let muted = cx.theme().muted_foreground;
        let label = h_flex()
            .gap_2()
            .text_sm()
            .text_color(muted)
            .child(Spinner::new().xsmall().color(muted))
            .child("Speaking");
        row_layout(Some(label), muted, render_text(text, translation, cx))
            .pt_4()
            .opacity(0.75)
    }

    fn render_speaker(
        &self,
        row: usize,
        speaker: Option<SpeakerId>,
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
        let name = self.transcript.speaker_name(speaker);
        let label = div()
            .text_sm()
            .truncate()
            .font_weight(FontWeight::SEMIBOLD)
            .text_color(speaker_color(speaker, cx))
            .child(name);
        match speaker {
            Some(speaker) => label
                .id(("speaker", row))
                .cursor_pointer()
                .hover(|style| style.underline())
                .tooltip(|window, cx| {
                    gpui_kit::component::tooltip::Tooltip::new("Rename").build(window, cx)
                })
                .on_click(cx.listener(move |this, _, window, cx| {
                    this.start_renaming(speaker, row, window, cx);
                }))
                .into_any_element(),
            None => label.into_any_element(),
        }
    }

    fn render_status(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let has_entries = !self.transcript.entries().is_empty();
        let is_busy = self.loading().is_some();
        let speakers = self.transcript.speaker_count();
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
                                let text = this.transcript.to_plain_text();
                                cx.write_to_clipboard(ClipboardItem::new_string(text));
                            })),
                    )
                    .child(
                        Button::new("clear")
                            .ghost()
                            .small()
                            .icon(IconName::Trash)
                            .label("Clear")
                            .tooltip("Clear the transcript and forget its speakers")
                            .disabled(!has_entries)
                            .on_click(cx.listener(|this, _, _, cx| {
                                this.clear();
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
        v_flex()
            .size_full()
            .child(self.render_toolbar(cx))
            .children(self.render_problem(cx))
            .child(div().flex_1().min_h_0().child(self.render_transcript(cx)))
            .child(self.render_status(cx))
    }
}

/// Places a label beside a text, with a line in the speaker's color in between.
fn row_layout(
    label: Option<impl IntoElement>,
    color: Hsla,
    text: impl IntoElement,
) -> gpui_kit::Div {
    h_flex()
        .items_stretch()
        .gap_3()
        .px_4()
        .pb_1()
        .child(div().w(px(132.)).flex_shrink_0().children(label))
        .child(div().w(px(2.)).flex_shrink_0().rounded_full().bg(color))
        .child(div().flex_1().min_w_0().child(text))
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
fn speaker_color(speaker: Option<SpeakerId>, cx: &App) -> Hsla {
    /// Steps by this fraction of the color wheel never come close to each other.
    const GOLDEN_RATIO: f32 = 0.618_034;
    const FIRST_HUE: f32 = 0.6;
    match speaker {
        Some(SpeakerId(index)) => {
            let hue = (FIRST_HUE + index as f32 * GOLDEN_RATIO).fract();
            let lightness = if cx.theme().is_dark() { 0.7 } else { 0.4 };
            hsla(hue, 0.65, lightness, 1.)
        }
        None => cx.theme().muted_foreground,
    }
}

#[cfg(test)]
mod tests {
    use std::sync::Arc;
    use std::time::Duration;

    use gpui_kit::component::{Theme, ThemeMode};
    use gpui_kit::test::TestWindowExt as _;
    use gpui_kit::{
        AnyWindowHandle, Bounds, HeadlessAppContext, Keystroke, MouseButton, MouseDownEvent,
        MouseUpEvent, PlatformInput, Point, TestAppContext, WindowBounds, WindowOptions, point,
        size,
    };

    use super::*;
    use crate::audio::SourceKind;
    use crate::translation::Subject;
    use crate::ui::Assets;

    fn language(code: &str) -> Language {
        Language::from_code(code).unwrap()
    }

    fn settings() -> Settings {
        Settings {
            target: language("en"),
            spoken: None,
        }
    }

    fn sentence(text: &str, code: &str, speaker: usize) -> SpeechEvent {
        SpeechEvent::Sentence {
            text: text.into(),
            language: Some(language(code)),
            speaker: Some(SpeakerId(speaker)),
        }
    }

    #[gpui_kit::test]
    fn sentences_are_shown_and_translated(cx: &mut TestAppContext) {
        cx.update(gpui_kit::init);
        let (sessions, _session_queue) = async_channel::unbounded();
        let (requests, request_queue) = mpsc::channel();
        let window = cx
            .add_window(|window, cx| Workspace::build(sessions, requests, settings(), window, cx));

        window
            .update(cx, |this, window, cx| {
                this.on_speech_event(
                    SpeechEvent::Draft {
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
        assert_eq!(request_queue.try_recv().unwrap().subject, Subject::Draft(0));
        let request = request_queue.try_recv().unwrap();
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
                    Translation::Done("Good day.".into())
                );
                this.clear();
                assert_eq!(this.rows.item_count(), 0);
                assert!(this.forget_speakers);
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
                    let workspace =
                        cx.new(|cx| Workspace::build(sessions, requests, settings(), window, cx));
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

    fn update(
        cx: &mut HeadlessAppContext,
        window: AnyWindowHandle,
        change: fn(&mut Workspace, &mut Window, &mut Context<Workspace>),
    ) {
        cx.update_window(window, |_, window, cx| {
            let workspace = window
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
                .expect("the workspace is open");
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
            (79, 2, "en", "Give him some time.", ""),
            (
                85,
                3,
                "de",
                "Alles hat ein Ende, nur die Wurst hat zwei.",
                "Everything has an end, except the sausage, which has two.",
            ),
        ] {
            this.started = Instant::now().checked_sub(Duration::from_secs(seconds));
            let position = this.transcript.entries().len();
            this.on_speech_event(sentence(text, code, speaker), window, cx);
            if !translation.is_empty() {
                translate(this, Subject::Sentence(position), translation, window, cx);
            }
        }
        let draft = SpeechEvent::Draft {
            text: "No te preocupes, ya lo tengo".into(),
            language: Some(language("es")),
        };
        this.on_speech_event(draft, window, cx);
        let position = this.transcript.entries().len();
        translate(
            this,
            Subject::Draft(position),
            "Don't worry, I've got it",
            window,
            cx,
        );
    }

    fn translate(
        this: &mut Workspace,
        subject: Subject,
        translation: &str,
        window: &mut Window,
        cx: &mut Context<Workspace>,
    ) {
        let request = Request {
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
