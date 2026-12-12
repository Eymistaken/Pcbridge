//! Continuous PipeWire streams for the screen history (stage V1).
//!
//! The on-demand source in `pipewire_source.rs` attaches for one frame and
//! lets go. This one keeps a stream per monitor open and hands every frame to
//! a [`FrameSink`] while the producer's buffer is still mapped. The sink only
//! compares and copies (`recorder`); compression runs on a thread of its own.
//!
//! Like the on-demand source, every PipeWire object lives on one loop thread
//! of its own. The owner sends `Start` and `Stop` to it; no PipeWire object
//! crosses a thread boundary.
//!
//! ## What a stream asks for
//!
//! - **`SPA_META_Header`**, for the presentation time. Metadata is negotiated:
//!   a consumer that does not name it gets none (measured in V0).
//! - **4 buffers.** Unasked, each stream holds 16 buffers of 8.3 MB on a
//!   full-HD monitor; 4 lost no frame (V0).
//! - **A maximum frame rate** when the caller gives one. Mutter delivers less
//!   than it is asked for; `recorder::ask_for` knows by how much.
//!
//! ## Never disconnect inside a callback
//!
//! Disconnecting a stream inside its own process callback crashed libpipewire
//! 1.6.9 right after the callback returned (measured for the on-demand
//! source). A stream that fails therefore only tells the sink and posts a
//! `Stop` for its own generation to the loop; the loop disconnects it after
//! the callback has returned.

use std::cell::{Cell, RefCell};
use std::fmt;
use std::io::Cursor;
use std::rc::Rc;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex, mpsc};
use std::thread::{self, JoinHandle};
use std::time::Duration;

use pcbridge_core::frame::{FrameSpec, PixelFormat};
use pipewire as pw;
use pw::properties::properties;
use pw::spa;
use spa::buffer::ChunkFlags;
use spa::buffer::meta::{MetaHeader, MetaHeaderFlags};
use spa::param::video::{VideoFormat, VideoInfoRaw};
use spa::pod::{ChoiceValue, Object, Pod, Property, PropertyFlags, Value};
use spa::utils::{Choice, ChoiceEnum, ChoiceFlags, Fraction, Id};

use crate::platform::linux::capture::{CaptureError, pixel_format_from_spa};
use crate::recorder::{ContinuousSource, FrameSink, FrameView, frame_time, monotonic_ns, wall_ms};

const CONTROL_TIMEOUT: Duration = Duration::from_secs(2);
const STARTUP_TIMEOUT: Duration = Duration::from_secs(8);

/// Buffers per stream (V0: 4 lost no frame; 16 are the default).
const BUFFERS: i32 = 4;

#[derive(Clone, Copy, Debug)]
struct NegotiatedFormat {
    format: PixelFormat,
    width: u32,
    height: u32,
}

enum Command {
    Start {
        generation: u64,
        nodes: Vec<u32>,
        max_fps: u32,
        sink: Box<dyn FrameSink>,
        reply: mpsc::Sender<Result<(), CaptureError>>,
    },
    /// From the owner, or posted by the loop itself for a generation whose
    /// stream failed. Only that generation stops: a stop that arrives after
    /// a newer start leaves the newer one running.
    Stop {
        generation: u64,
    },
    Shutdown {
        reply: mpsc::Sender<()>,
    },
}

struct Inner {
    commands: pw::channel::Sender<Command>,
    generation: AtomicU64,
    thread: Mutex<Option<JoinHandle<()>>>,
}

impl Drop for Inner {
    fn drop(&mut self) {
        let (reply, received) = mpsc::channel();
        let _ = self.commands.send(Command::Shutdown { reply });
        let _ = received.recv_timeout(CONTROL_TIMEOUT);
        if let Some(thread) = self
            .thread
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .take()
        {
            let _ = thread.join();
        }
    }
}

/// The PipeWire transport of the screen history.
#[derive(Clone)]
pub struct PipeWireContinuous {
    inner: Arc<Inner>,
}

impl fmt::Debug for PipeWireContinuous {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter
            .debug_struct("PipeWireContinuous")
            .field("generation", &self.inner.generation.load(Ordering::Relaxed))
            .finish_non_exhaustive()
    }
}

impl PipeWireContinuous {
    pub fn new() -> Result<Self, CaptureError> {
        let (commands, command_receiver) = pw::channel::channel();
        let (startup_sender, startup) = mpsc::channel();
        let own = commands.clone();
        let thread = thread::Builder::new()
            .name(format!("pcbridge-continuous-{}", std::process::id()))
            .spawn(move || run_loop(command_receiver, own, &startup_sender))
            .map_err(|error| CaptureError::Unavailable(error.to_string()))?;
        match startup.recv_timeout(STARTUP_TIMEOUT) {
            Ok(Ok(())) => Ok(Self {
                inner: Arc::new(Inner {
                    commands,
                    generation: AtomicU64::new(0),
                    thread: Mutex::new(Some(thread)),
                }),
            }),
            Ok(Err(error)) => {
                let _ = thread.join();
                Err(error)
            }
            Err(_) => {
                let (reply, received) = mpsc::channel();
                let _ = commands.send(Command::Shutdown { reply });
                let _ = received.recv_timeout(CONTROL_TIMEOUT);
                let _ = thread.join();
                Err(CaptureError::Unavailable(
                    "PipeWire loop did not start before its deadline".to_owned(),
                ))
            }
        }
    }
}

impl ContinuousSource for PipeWireContinuous {
    fn start(
        &self,
        nodes: &[u32],
        max_fps: u32,
        sink: Box<dyn FrameSink>,
    ) -> Result<u64, CaptureError> {
        let generation = self.inner.generation.fetch_add(1, Ordering::AcqRel) + 1;
        let (reply, received) = mpsc::channel();
        self.inner
            .commands
            .send(Command::Start {
                generation,
                nodes: nodes.to_vec(),
                max_fps,
                sink,
                reply,
            })
            .map_err(|_| CaptureError::Unavailable("PipeWire loop stopped".to_owned()))?;
        match received.recv_timeout(CONTROL_TIMEOUT) {
            Ok(result) => result.map(|()| generation),
            Err(_) => {
                // The loop may still start it: stop it there, once it has.
                let _ = self.inner.commands.send(Command::Stop { generation });
                Err(CaptureError::Unavailable(
                    "PipeWire start timed out".to_owned(),
                ))
            }
        }
    }

    fn stop(&self, generation: u64) {
        let _ = self.inner.commands.send(Command::Stop { generation });
    }
}

/// What the streams of one start share.
struct Shared {
    generation: u64,
    sink: RefCell<Box<dyn FrameSink>>,
    /// Failed or being stopped: deliver nothing more.
    over: Cell<bool>,
    commands: pw::channel::Sender<Command>,
}

impl Shared {
    /// Tell the sink once, and have the loop disconnect the streams after
    /// this callback has returned.
    fn fail(&self, reason: &str) {
        if self.over.replace(true) {
            return;
        }
        if let Ok(mut sink) = self.sink.try_borrow_mut() {
            sink.failed(reason);
        }
        let _ = self.commands.send(Command::Stop {
            generation: self.generation,
        });
    }
}

struct StreamData {
    index: usize,
    format: Option<NegotiatedFormat>,
    shared: Rc<Shared>,
}

struct ActiveStream {
    // Fields drop in declaration order: the listener goes before its stream.
    _listener: pw::stream::StreamListener<StreamData>,
    stream: pw::stream::StreamRc,
}

struct Running {
    shared: Rc<Shared>,
    streams: Vec<ActiveStream>,
}

impl Running {
    /// Outside every stream callback: from the loop's command handler.
    fn stop(self) {
        self.shared.over.set(true);
        for active in &self.streams {
            let _ = active.stream.disconnect();
        }
    }
}

fn run_loop(
    commands: pw::channel::Receiver<Command>,
    own: pw::channel::Sender<Command>,
    startup: &mpsc::Sender<Result<(), CaptureError>>,
) {
    let result = (|| -> Result<(), CaptureError> {
        pw::init();
        let mainloop = pw::main_loop::MainLoopRc::new(None)
            .map_err(|error| CaptureError::Unavailable(error.to_string()))?;
        let context = pw::context::ContextRc::new(&mainloop, None)
            .map_err(|error| CaptureError::Unavailable(error.to_string()))?;
        let core = context
            .connect_rc(None)
            .map_err(|error| CaptureError::Unavailable(error.to_string()))?;
        // Declared after `core`, so it is dropped first.
        let running: Rc<RefCell<Option<Running>>> = Rc::new(RefCell::new(None));

        let command_running = Rc::clone(&running);
        let command_loop = mainloop.clone();
        let _commands = commands.attach(mainloop.loop_(), move |command| match command {
            Command::Start {
                generation,
                nodes,
                max_fps,
                sink,
                reply,
            } => {
                stop_running(&command_running, None);
                let shared = Rc::new(Shared {
                    generation,
                    sink: RefCell::new(sink),
                    over: Cell::new(false),
                    commands: own.clone(),
                });
                let result = start_streams(&core, &shared, &nodes, max_fps);
                let _ = reply.send(result.map(|streams| {
                    *command_running.borrow_mut() = Some(Running { shared, streams });
                }));
            }
            Command::Stop { generation } => stop_running(&command_running, Some(generation)),
            Command::Shutdown { reply } => {
                stop_running(&command_running, None);
                let _ = reply.send(());
                command_loop.quit();
            }
        });

        startup
            .send(Ok(()))
            .map_err(|_| CaptureError::Unavailable("PipeWire owner disappeared".to_owned()))?;
        mainloop.run();
        stop_running(&running, None);
        Ok(())
    })();
    if let Err(error) = result {
        let _ = startup.send(Err(error));
    }
}

/// Stop what runs (a new start, the shutdown), or only the generation named.
fn stop_running(running: &RefCell<Option<Running>>, generation: Option<u64>) {
    let current = {
        let mut slot = running.borrow_mut();
        let matches = slot.as_ref().is_some_and(|current| {
            generation.is_none_or(|wanted| current.shared.generation == wanted)
        });
        if matches { slot.take() } else { None }
    };
    if let Some(current) = current {
        current.stop();
    }
}

/// One stream per node. A start that fails half-way disconnects what it
/// connected.
fn start_streams(
    core: &pw::core::CoreRc,
    shared: &Rc<Shared>,
    nodes: &[u32],
    max_fps: u32,
) -> Result<Vec<ActiveStream>, CaptureError> {
    let format = format_parameter(max_fps)?;
    let mut streams = Vec::with_capacity(nodes.len());
    for (index, node) in nodes.iter().enumerate() {
        match connect_stream(core, shared, index, *node, &format) {
            Ok(stream) => streams.push(stream),
            Err(error) => {
                shared.over.set(true);
                for active in &streams {
                    let _ = active.stream.disconnect();
                }
                return Err(error);
            }
        }
    }
    Ok(streams)
}

fn connect_stream(
    core: &pw::core::CoreRc,
    shared: &Rc<Shared>,
    index: usize,
    node: u32,
    format: &[u8],
) -> Result<ActiveStream, CaptureError> {
    let stream = pw::stream::StreamRc::new(
        core.clone(),
        "pcbridge-history",
        properties! {
            *pw::keys::MEDIA_TYPE => "Video",
            *pw::keys::MEDIA_CATEGORY => "Capture",
            *pw::keys::MEDIA_ROLE => "Screen",
            // A stream whose node went away (the share stopped) must end,
            // not wait for another node to link to.
            "node.dont-reconnect" => "true",
        },
    )
    .map_err(|error| CaptureError::Unavailable(error.to_string()))?;
    let data = StreamData {
        index,
        format: None,
        shared: Rc::clone(shared),
    };
    let listener = stream
        .add_local_listener_with_user_data(data)
        .state_changed(|_, data, _, new| {
            if data.shared.over.get() {
                return;
            }
            match new {
                pw::stream::StreamState::Error(message) => {
                    data.shared.fail(&format!("the stream failed: {message}"));
                }
                // Not after our own stop (`over` is set first): the node is
                // gone, as when the share is stopped from outside.
                pw::stream::StreamState::Unconnected => {
                    data.shared.fail("the stream was disconnected");
                }
                _ => {}
            }
        })
        .param_changed(|stream, data, id, param| {
            if id != spa::param::ParamType::Format.as_raw() {
                return;
            }
            let Some(param) = param else {
                data.format = None;
                return;
            };
            match parse_format(param) {
                Ok(format) => data.format = Some(format),
                Err(error) => {
                    data.format = None;
                    data.shared.fail(&error.to_string());
                    return;
                }
            }
            if let Err(error) = request_buffers(stream) {
                data.shared.fail(&error.to_string());
            }
        })
        .process(|stream, data| {
            let arrival_ns = monotonic_ns();
            let wall = wall_ms();
            // Dequeued and given back even when nothing is delivered: a
            // buffer kept here is one the compositor waits for.
            let Some(mut buffer) = stream.dequeue_buffer() else {
                return;
            };
            let (Some(format), false) = (data.format, data.shared.over.get()) else {
                return;
            };
            let pts_ns = match buffer.find_meta::<MetaHeader>() {
                Some(header) if header.flags().contains(MetaHeaderFlags::CORRUPTED) => return,
                Some(header) => Some(header.pts()),
                None => None,
            };
            let Some(plane) = buffer.datas_mut().first_mut() else {
                return;
            };
            let chunk = plane.chunk();
            // Mutter sends empty buffers when only the pointer moved and it
            // is not drawn into the picture.
            if chunk.size() == 0 || chunk.flags().contains(ChunkFlags::CORRUPTED) {
                return;
            }
            let Ok(stride) = u32::try_from(chunk.stride()) else {
                return;
            };
            let spec = FrameSpec {
                format: format.format,
                width: format.width,
                height: format.height,
                stride,
                offset: chunk.offset(),
                size: chunk.size(),
            };
            let Some(bytes) = plane.data() else {
                data.shared.fail("the PipeWire buffer is not CPU-mappable");
                return;
            };
            let view = FrameView {
                spec,
                data: bytes,
                at: frame_time(pts_ns, arrival_ns, wall),
            };
            if let Ok(mut sink) = data.shared.sink.try_borrow_mut() {
                sink.frame(data.index, &view);
            }
        })
        .register()
        .map_err(|error| CaptureError::Unavailable(error.to_string()))?;

    let pod = Pod::from_bytes(format)
        .ok_or_else(|| CaptureError::Unavailable("invalid SPA format parameter".to_owned()))?;
    let mut params = [pod];
    // A fresh stream per node, never reused for another: see `ActiveStream`
    // in `pipewire_source.rs`.
    stream
        .connect(
            spa::utils::Direction::Input,
            Some(node),
            pw::stream::StreamFlags::AUTOCONNECT | pw::stream::StreamFlags::MAP_BUFFERS,
            &mut params,
        )
        .map_err(|error| CaptureError::Stream(error.to_string()))?;
    Ok(ActiveStream {
        _listener: listener,
        stream,
    })
}

fn serialize(value: &Value) -> Result<Vec<u8>, CaptureError> {
    spa::pod::serialize::PodSerializer::serialize(Cursor::new(Vec::new()), value)
        .map(|(cursor, _)| cursor.into_inner())
        .map_err(|error| {
            CaptureError::Unavailable(format!("SPA parameter serialization failed: {error:?}"))
        })
}

const fn property(key: u32, value: Value) -> Property {
    Property {
        key,
        flags: PropertyFlags::empty(),
        value,
    }
}

/// Raw video in a packed 4-byte layout; with `max_fps`, a variable rate up to
/// that.
fn format_parameter(max_fps: u32) -> Result<Vec<u8>, CaptureError> {
    use spa::param::format::FormatProperties as Key;

    let id = |format: VideoFormat| Id(format.as_raw());
    let mut properties = vec![
        property(
            Key::MediaType.as_raw(),
            Value::Id(Id(spa::param::format::MediaType::Video.as_raw())),
        ),
        property(
            Key::MediaSubtype.as_raw(),
            Value::Id(Id(spa::param::format::MediaSubtype::Raw.as_raw())),
        ),
        property(
            Key::VideoFormat.as_raw(),
            Value::Choice(ChoiceValue::Id(Choice(
                ChoiceFlags::empty(),
                ChoiceEnum::Enum {
                    default: id(VideoFormat::BGRx),
                    alternatives: vec![
                        id(VideoFormat::BGRx),
                        id(VideoFormat::RGBx),
                        id(VideoFormat::BGRA),
                        id(VideoFormat::RGBA),
                    ],
                },
            ))),
        ),
    ];
    if max_fps > 0 {
        properties.push(property(
            Key::VideoFramerate.as_raw(),
            Value::Fraction(Fraction { num: 0, denom: 1 }),
        ));
        properties.push(property(
            Key::VideoMaxFramerate.as_raw(),
            Value::Choice(ChoiceValue::Fraction(Choice(
                ChoiceFlags::empty(),
                ChoiceEnum::Range {
                    default: Fraction {
                        num: max_fps,
                        denom: 1,
                    },
                    min: Fraction { num: 1, denom: 1 },
                    max: Fraction {
                        num: max_fps,
                        denom: 1,
                    },
                },
            ))),
        ));
    }
    serialize(&Value::Object(Object {
        type_: spa::utils::SpaTypes::ObjectParamFormat.as_raw(),
        id: spa::param::ParamType::EnumFormat.as_raw(),
        properties,
    }))
}

/// Once the format is known: the header metadata and the buffer count.
fn request_buffers(stream: &pw::stream::Stream) -> Result<(), CaptureError> {
    let header = serialize(&Value::Object(Object {
        type_: spa::utils::SpaTypes::ObjectParamMeta.as_raw(),
        id: spa::param::ParamType::Meta.as_raw(),
        properties: vec![
            property(
                spa::sys::SPA_PARAM_META_type,
                Value::Id(Id(spa::sys::SPA_META_Header)),
            ),
            property(
                spa::sys::SPA_PARAM_META_size,
                Value::Int(
                    i32::try_from(size_of::<spa::sys::spa_meta_header>()).unwrap_or(i32::MAX),
                ),
            ),
        ],
    }))?;
    let buffers = serialize(&Value::Object(Object {
        type_: spa::utils::SpaTypes::ObjectParamBuffers.as_raw(),
        id: spa::param::ParamType::Buffers.as_raw(),
        properties: vec![property(
            spa::sys::SPA_PARAM_BUFFERS_buffers,
            Value::Choice(ChoiceValue::Int(Choice(
                ChoiceFlags::empty(),
                ChoiceEnum::Range {
                    default: BUFFERS,
                    min: 2,
                    max: BUFFERS,
                },
            ))),
        )],
    }))?;
    let invalid = || CaptureError::Unavailable("invalid SPA parameter".to_owned());
    let mut params = [
        Pod::from_bytes(&header).ok_or_else(invalid)?,
        Pod::from_bytes(&buffers).ok_or_else(invalid)?,
    ];
    stream
        .update_params(&mut params)
        .map_err(|error| CaptureError::Stream(error.to_string()))
}

fn parse_format(param: &Pod) -> Result<NegotiatedFormat, CaptureError> {
    let (media_type, media_subtype) = spa::param::format_utils::parse_format(param)
        .map_err(|error| CaptureError::Stream(format!("invalid SPA format: {error}")))?;
    if media_type != spa::param::format::MediaType::Video
        || media_subtype != spa::param::format::MediaSubtype::Raw
    {
        return Err(CaptureError::Stream(
            "PipeWire negotiated a non-raw-video stream".to_owned(),
        ));
    }
    let mut info = VideoInfoRaw::default();
    info.parse(param)
        .map_err(|error| CaptureError::Stream(format!("invalid raw video format: {error}")))?;
    Ok(NegotiatedFormat {
        format: pixel_format_from_spa(info.format())?,
        width: info.size().width,
        height: info.size().height,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_parameters_serialize() {
        assert!(Pod::from_bytes(&format_parameter(0).expect("no cap")).is_some());
        let capped = format_parameter(16).expect("a cap");
        assert!(Pod::from_bytes(&capped).is_some());
        assert!(capped.len() > format_parameter(0).expect("no cap").len());
    }
}
