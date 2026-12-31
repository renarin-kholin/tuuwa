//! PipeWire backend. All PipeWire objects live on one dedicated thread.

use std::cell::RefCell;
use std::collections::HashMap;
use std::io::Cursor;
use std::rc::Rc;
use std::thread::{self, JoinHandle};

use anyhow::{Context as _, Result};
use async_channel::Sender;
use pipewire as pw;
use pw::core::{CoreRc, PW_ID_CORE};
use pw::node::{Node, NodeListener};
use pw::properties::properties;
use pw::spa;
use pw::stream::{StreamFlags, StreamListener, StreamRc, StreamState};
use pw::types::ObjectType;
use spa::param::ParamType;
use spa::param::audio::{AudioFormat, AudioInfoRaw};
use spa::pod::{Object, Pod, Value, serialize::PodSerializer};
use tracing::{debug, error, warn};

use super::{AudioEvent, AudioSource, Chunk, SAMPLE_RATE, SourceId, SourceKind, Track};

enum Command {
    Start {
        sources: Vec<(Track, SourceId)>,
        sink: Sender<Chunk>,
    },
    Stop,
    Quit,
}

/// Handle to the PipeWire thread. Dropping it stops capture and joins the thread.
pub struct AudioService {
    commands: pw::channel::Sender<Command>,
    thread: Option<JoinHandle<()>>,
}

impl AudioService {
    /// Connects to PipeWire and starts reporting sources to `events`.
    pub fn spawn(events: Sender<AudioEvent>) -> Result<Self> {
        let (commands, receiver) = pw::channel::channel();
        let thread = thread::Builder::new()
            .name("audio".into())
            .spawn(move || {
                let outcome = run(receiver, events.clone());
                if let Err(error) = outcome {
                    error!("audio thread failed: {error:#}");
                    emit(&events, AudioEvent::Disconnected(format!("{error:#}")));
                }
            })
            .context("could not start the audio thread")?;
        Ok(Self {
            commands,
            thread: Some(thread),
        })
    }

    /// Captures `sources` into `sink`, replacing any earlier capture.
    pub fn start(&self, sources: Vec<(Track, SourceId)>, sink: Sender<Chunk>) {
        self.send(Command::Start { sources, sink });
    }

    /// Stops capturing and drops the sink, which ends the speech pipeline.
    pub fn stop(&self) {
        self.send(Command::Stop);
    }

    fn send(&self, command: Command) {
        if self.commands.send(command).is_err() {
            warn!("the audio thread is no longer running");
        }
    }
}

impl Drop for AudioService {
    fn drop(&mut self) {
        self.send(Command::Quit);
        if let Some(thread) = self.thread.take()
            && thread.join().is_err()
        {
            error!("the audio thread panicked");
        }
    }
}

fn run(commands: pw::channel::Receiver<Command>, events: Sender<AudioEvent>) -> Result<()> {
    pw::init();
    let main_loop = pw::main_loop::MainLoopRc::new(None)?;
    let context = pw::context::ContextRc::new(&main_loop, None)?;
    let core = context
        .connect_rc(None)
        .context("could not connect to PipeWire. Is it running?")?;
    let registry = core.get_registry_rc()?;
    let state = Rc::new(RefCell::new(State::new(core.clone(), events.clone())));

    let _core_listener = core
        .add_listener_local()
        .error({
            let main_loop = main_loop.downgrade();
            move |id, _, code, message| {
                warn!("PipeWire error on object {id}: {message} ({code})");
                // Errors on other objects are routine, for example when a node
                // disappears while it is being inspected.
                if id == PW_ID_CORE && code == -libc_epipe() {
                    emit(&events, AudioEvent::Disconnected(message.to_owned()));
                    if let Some(main_loop) = main_loop.upgrade() {
                        main_loop.quit();
                    }
                }
            }
        })
        .register();

    let _registry_listener = registry
        .add_listener_local()
        .global({
            let state = Rc::clone(&state);
            let registry = registry.downgrade();
            move |global| {
                let is_source = global.type_ == ObjectType::Node
                    && global
                        .props
                        .as_ref()
                        .and_then(|props| props.get("media.class"))
                        .and_then(SourceKind::from_media_class)
                        .is_some();
                let Some(registry) = registry.upgrade().filter(|_| is_source) else {
                    return;
                };
                match registry.bind::<Node, _>(global) {
                    Ok(node) => State::watch(&state, global.id, node),
                    Err(error) => warn!("could not inspect node {}: {error}", global.id),
                }
            }
        })
        .global_remove({
            let state = Rc::clone(&state);
            move |id| state.borrow_mut().remove(id)
        })
        .register();

    let _commands = commands.attach(main_loop.loop_(), {
        let main_loop = main_loop.downgrade();
        let state = Rc::clone(&state);
        move |command| match command {
            Command::Start { sources, sink } => state.borrow_mut().start(sources, &sink),
            Command::Stop => state.borrow_mut().captures.clear(),
            Command::Quit => {
                if let Some(main_loop) = main_loop.upgrade() {
                    main_loop.quit();
                }
            }
        }
    });

    main_loop.run();
    // Break the reference cycle between the state and the listeners it owns.
    state.borrow_mut().shut_down();
    Ok(())
}

/// `EPIPE`, which PipeWire reports when the server closes the connection.
const fn libc_epipe() -> i32 {
    32
}

struct WatchedNode {
    source: Option<AudioSource>,
    // Held so that updates keep arriving. The listener must go before its node.
    _listener: NodeListener,
    _node: Node,
}

struct Capture {
    track: Track,
    source: AudioSource,
    sink: Sender<Chunk>,
    stream: Option<CaptureStream>,
}

struct CaptureStream {
    // The listener must go before the stream it listens to.
    _listener: StreamListener<()>,
    _stream: StreamRc,
}

struct State {
    core: CoreRc,
    events: Sender<AudioEvent>,
    nodes: HashMap<u32, WatchedNode>,
    published: Vec<AudioSource>,
    captures: Vec<Capture>,
}

impl State {
    fn new(core: CoreRc, events: Sender<AudioEvent>) -> Self {
        Self {
            core,
            events,
            nodes: HashMap::new(),
            published: Vec::new(),
            captures: Vec::new(),
        }
    }

    /// Follows a node's properties. The registry only announces a subset of them,
    /// which lacks the title of what an application is playing.
    fn watch(this: &Rc<RefCell<Self>>, id: u32, node: Node) {
        let state = Rc::downgrade(this);
        let listener = node
            .add_listener_local()
            .info(move |info| {
                let Some(state) = state.upgrade() else { return };
                let source = info
                    .props()
                    .and_then(|props| AudioSource::from_properties(|key| props.get(key)));
                state.borrow_mut().update(id, source);
            })
            .register();
        this.borrow_mut().nodes.insert(
            id,
            WatchedNode {
                source: None,
                _listener: listener,
                _node: node,
            },
        );
    }

    fn update(&mut self, id: u32, source: Option<AudioSource>) {
        // Updates without properties only report state changes.
        let (Some(node), Some(source)) = (self.nodes.get_mut(&id), source) else {
            return;
        };
        node.source = Some(source.clone());
        self.publish();
        self.resume(&source);
    }

    fn remove(&mut self, id: u32) {
        let Some(node) = self.nodes.remove(&id) else {
            return;
        };
        self.publish();

        let lost = node.source.map(|source| source.id);
        for index in 0..self.captures.len() {
            let capture = &mut self.captures[index];
            if Some(capture.source.id) != lost {
                continue;
            }
            debug!("lost {}", capture.source.name);
            capture.stream = None;
            emit(&self.events, AudioEvent::SourceLost(capture.track));
            let successor = self
                .published
                .iter()
                .find(|source| source.is_successor_of(&capture.source))
                .cloned();
            if let Some(successor) = successor {
                self.resume(&successor);
            }
        }
    }

    /// Continues interrupted captures if `source` is what they were waiting for.
    fn resume(&mut self, source: &AudioSource) {
        let is_waiting = |capture: &mut Capture| {
            capture.stream.is_none() && source.is_successor_of(&capture.source)
        };
        let waiting: Vec<_> = self.captures.extract_if(.., is_waiting).collect();
        for capture in waiting {
            self.connect(capture.track, source.clone(), capture.sink);
        }
    }

    fn start(&mut self, sources: Vec<(Track, SourceId)>, sink: &Sender<Chunk>) {
        self.captures.clear();
        for (track, id) in sources {
            match self.published.iter().find(|source| source.id == id) {
                Some(source) => self.connect(track, source.clone(), sink.clone()),
                None => emit(
                    &self.events,
                    AudioEvent::CaptureFailed(track, "it is no longer available".into()),
                ),
            }
        }
    }

    fn connect(&mut self, track: Track, source: AudioSource, sink: Sender<Chunk>) {
        match open_stream(
            &self.core,
            track,
            &source,
            sink.clone(),
            self.events.clone(),
        ) {
            Ok(stream) => {
                debug!("listening to {} ({})", source.name, source.id);
                self.captures.push(Capture {
                    track,
                    source,
                    sink,
                    stream: Some(stream),
                });
            }
            Err(error) => emit(
                &self.events,
                AudioEvent::CaptureFailed(track, format!("{error:#}")),
            ),
        }
    }

    fn publish(&mut self) {
        let mut sources: Vec<_> = self
            .nodes
            .values()
            .filter_map(|node| node.source.clone())
            .collect();
        sources.sort_by(|a, b| {
            (a.kind, a.name.to_lowercase(), a.id.0).cmp(&(b.kind, b.name.to_lowercase(), b.id.0))
        });
        if sources != self.published {
            self.published.clone_from(&sources);
            emit(&self.events, AudioEvent::SourcesChanged(sources));
        }
    }

    fn shut_down(&mut self) {
        self.captures.clear();
        self.nodes.clear();
    }
}

fn open_stream(
    core: &CoreRc,
    track: Track,
    source: &AudioSource,
    sink: Sender<Chunk>,
    events: Sender<AudioEvent>,
) -> Result<CaptureStream> {
    let mut properties = properties! {
        *pw::keys::MEDIA_TYPE => "Audio",
        *pw::keys::MEDIA_CATEGORY => "Capture",
        *pw::keys::MEDIA_ROLE => "Communication",
        *pw::keys::TARGET_OBJECT => source.id.to_string(),
        // Without these the session manager would fall back to the default
        // microphone when the source disappears, recording what nobody asked for.
        "node.dont-reconnect" => "true",
        "node.dont-fallback" => "true",
        "node.latency" => "1024/48000",
    };
    if source.kind == SourceKind::Output {
        properties.insert(*pw::keys::STREAM_CAPTURE_SINK, "true");
    }

    let stream = StreamRc::new(core.clone(), "tuuwa", properties)?;
    let listener = stream
        .add_local_listener::<()>()
        .state_changed(move |_, (), _, state| match state {
            StreamState::Streaming => emit(&events, AudioEvent::Capturing(track)),
            StreamState::Error(message) => {
                emit(&events, AudioEvent::CaptureFailed(track, message));
            }
            _ => {}
        })
        .process(move |stream, ()| {
            while let Some(mut buffer) = stream.dequeue_buffer() {
                let Some(data) = buffer.datas_mut().first_mut() else {
                    continue;
                };
                let (offset, size) = (data.chunk().offset() as usize, data.chunk().size() as usize);
                let Some(bytes) = data
                    .data()
                    .and_then(|bytes| bytes.get(offset..offset.checked_add(size)?))
                else {
                    continue;
                };
                let (samples, _) = bytes.as_chunks();
                let samples = samples.iter().copied().map(f32::from_le_bytes).collect();
                // Fails only while the session is shutting down.
                let _ = sink.try_send(Chunk { track, samples });
            }
        })
        .register()?;

    // PipeWire converts whatever the source produces to this format.
    let mut format = AudioInfoRaw::new();
    format.set_format(AudioFormat::F32LE);
    format.set_rate(SAMPLE_RATE);
    format.set_channels(1);
    let pod = PodSerializer::serialize(
        Cursor::new(Vec::new()),
        &Value::Object(Object {
            type_: spa::utils::SpaTypes::ObjectParamFormat.as_raw(),
            id: ParamType::EnumFormat.as_raw(),
            properties: format.into(),
        }),
    )
    .context("could not describe the audio format")?
    .0
    .into_inner();
    let pod = Pod::from_bytes(&pod).context("could not describe the audio format")?;

    stream.connect(
        spa::utils::Direction::Input,
        None,
        // Without `RT_PROCESS`, callbacks run on this thread and may allocate.
        StreamFlags::AUTOCONNECT | StreamFlags::MAP_BUFFERS,
        &mut [pod],
    )?;
    Ok(CaptureStream {
        _listener: listener,
        _stream: stream,
    })
}

fn emit(events: &Sender<AudioEvent>, event: AudioEvent) {
    // Fails only while the application is shutting down.
    let _ = events.try_send(event);
}
