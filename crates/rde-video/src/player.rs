//! GStreamer: finds the decoders, keeps picture and sound together, and hands over
//! pictures that already have the size of the window.

use gstreamer::prelude::*;
use gstreamer::{self as gst, ClockTime, MessageView, SeekFlags, SeekType, StreamType};
use gstreamer_app::{AppSink, AppSinkCallbacks};
use gstreamer_video::{VideoFrameRef, VideoInfo};
use rde_common::log;
use slint::{Rgb8Pixel, SharedPixelBuffer};
use std::cell::{Cell, RefCell};
use std::path::Path;
use std::sync::atomic::{AtomicU32, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;

pub type Frame = SharedPixelBuffer<Rgb8Pixel>;

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Kind {
    Picture,
    Sound,
    Text,
}

#[derive(Clone, Debug, PartialEq)]
pub struct Track {
    pub id: String,
    pub kind: Kind,
    /// What the file calls it: a title or the code of a language.
    pub name: String,
}

#[derive(Clone, Debug, PartialEq)]
pub enum Problem {
    Missing,
    Unreadable,
    /// What the missing plugin would have been for.
    Codec(String),
    Other,
}

#[derive(Clone, Debug)]
pub enum Event {
    /// `take` has a new picture.
    Frame,
    Playing(bool),
    End,
    Tracks(Vec<Track>),
    /// Title and artist.
    Title(Option<String>, Option<String>),
    Problem(Problem),
    /// The sound output has gone away.
    NoSound,
    /// A jump has arrived.
    Arrived,
    /// These tracks play now.
    Selected(Vec<String>),
}

/// The size of the film and of the place for it, in pixels.
#[derive(Clone, Copy, Default)]
struct Sizes {
    film: Option<(i32, i32)>,
    view: (i32, i32),
}

pub struct Player {
    playbin: gst::Element,
    /// Counts what has been opened, so that late news of the last file are not taken for
    /// news of this one.
    era: Arc<AtomicU32>,
    /// Sound really goes somewhere.
    heard: Cell<bool>,
    filter: gst::Element,
    frame: Arc<Mutex<Option<Frame>>>,
    sizes: Arc<Mutex<Sizes>>,
    tracks: RefCell<Vec<Track>>,
    chosen: RefCell<Vec<String>>,
    speed: Cell<f64>,
    ready: Cell<bool>,
    /// Tracks have been chosen, but do not play yet.
    choosing: Cell<bool>,
    /// A jump is under way, and the newest wish since then.
    jumping: Cell<bool>,
    wanted: Cell<Option<(Duration, bool)>>,
}

fn make(name: &str) -> Result<gst::Element, String> {
    gst::ElementFactory::make(name).build().map_err(|_| format!("GStreamer has no “{name}”"))
}

/// As large as fits, in even numbers.
fn fit(film: (i32, i32), view: (i32, i32)) -> (i32, i32) {
    let scale = (f64::from(view.0) / f64::from(film.0)).min(f64::from(view.1) / f64::from(film.1));
    let side = |length: i32| ((f64::from(length) * scale / 2.0).round() as i32 * 2).max(2);
    (side(film.0), side(film.1))
}

/// What the pictures have to look like when they arrive here.
fn caps(sizes: Sizes) -> gst::Caps {
    let caps = gst::Caps::builder("video/x-raw")
        .field("format", "RGB")
        .field("pixel-aspect-ratio", gst::Fraction::new(1, 1));
    match sizes.film.filter(|_| sizes.view.0 > 0 && sizes.view.1 > 0) {
        Some(film) => {
            let (width, height) = fit(film, sizes.view);
            caps.field("width", width).field("height", height).build()
        }
        None => caps.build(),
    }
}

/// Width and height as they are meant to be seen: pixels need not be square.
fn film_size(caps: &gst::CapsRef) -> Option<(i32, i32)> {
    let info = VideoInfo::from_caps(caps).ok()?;
    let par = f64::from(info.par().numer()) / f64::from(info.par().denom().max(1));
    let width = (f64::from(info.width()) * par).round() as i32;
    (width > 0 && info.height() > 0).then_some((width, info.height() as i32))
}

fn copy(sample: &gst::Sample) -> Option<Frame> {
    let info = VideoInfo::from_caps(sample.caps()?).ok()?;
    let picture = VideoFrameRef::from_buffer_ref_readable(sample.buffer()?, &info).ok()?;
    let (width, height) = (info.width(), info.height());
    let stride = usize::try_from(*info.stride().first()?).ok()?;
    let data = picture.plane_data(0).ok()?;
    let mut frame = Frame::new(width, height);
    let row = width as usize * 3;
    let target = frame.make_mut_bytes();
    for (from, to) in data.chunks(stride).zip(target.chunks_exact_mut(row)) {
        to.copy_from_slice(from.get(..row)?);
    }
    Some(frame)
}

impl Player {
    /// `event` is called on threads of GStreamer. The number has to be that of `era`.
    pub fn new(event: impl Fn(u32, Event) + Send + Sync + Clone + 'static) -> Result<Self, String> {
        let era = Arc::<AtomicU32>::default();
        let count = era.clone();
        let event = move |news| event(count.load(Ordering::Relaxed), news);
        gst::init().map_err(|error| error.to_string())?;
        let playbin = make("playbin3")?;
        let sizes = Arc::<Mutex<Sizes>>::default();
        let frame = Arc::<Mutex<Option<Frame>>>::default();

        // Films of telephones say how they are to be turned.
        let turn = make("videoflip")?;
        turn.set_property_from_str("video-direction", "auto");
        let scale = make("videoconvertscale")?;
        scale.set_property("add-borders", false);
        // As many threads as there are processors.
        scale.set_property("n-threads", 0_u32);
        let filter = make("capsfilter")?;
        filter.set_property("caps", caps(Sizes::default()));
        let sink = AppSink::builder().max_buffers(1).drop(true).sync(true).build();
        // Tells the decoder to leave out pictures that would come too late.
        sink.set_property("qos", true);
        let bin = gst::Bin::new();
        let parts = [&turn, &scale, &filter, sink.upcast_ref()];
        bin.add_many(parts).map_err(|error| error.to_string())?;
        gst::Element::link_many(parts).map_err(|error| error.to_string())?;
        let entry = turn.static_pad("sink").ok_or("no pad")?;
        let entry = gst::GhostPad::with_target(&entry).map_err(|error| error.to_string())?;
        bin.add_pad(&entry).map_err(|error| error.to_string())?;

        // The right size from the first picture on.
        let (own_sizes, own_filter) = (sizes.clone(), filter.clone());
        let pad = scale.static_pad("sink").ok_or("no pad")?;
        pad.add_probe(gst::PadProbeType::EVENT_DOWNSTREAM, move |_, info| {
            if let Some(gst::EventView::Caps(new)) = info.event().map(|event| event.view()) {
                let mut sizes = own_sizes.lock().unwrap();
                sizes.film = film_size(new.caps());
                own_filter.set_property("caps", caps(*sizes));
            }
            gst::PadProbeReturn::Ok
        });
        let deliver = {
            let (frame, event) = (frame.clone(), event.clone());
            move |sample: Result<gst::Sample, _>| {
                let sample = sample.map_err(|_| gst::FlowError::Eos)?;
                let new = copy(&sample).ok_or(gst::FlowError::Error)?;
                // Nobody has looked at the last one: they only need to be told once.
                if frame.lock().unwrap().replace(new).is_none() {
                    event(Event::Frame);
                }
                Ok(gst::FlowSuccess::Ok)
            }
        };
        let first = deliver.clone();
        sink.set_callbacks(
            AppSinkCallbacks::builder()
                .new_sample(move |sink| deliver(sink.pull_sample()))
                .new_preroll(move |sink| first(sink.pull_preroll()))
                .build(),
        );
        playbin.set_property("video-sink", &bin);
        // Voices keep their pitch at another speed.
        if let Ok(tempo) = make("scaletempo") {
            playbin.set_property("audio-filter", &tempo);
        }

        let bus = playbin.bus().ok_or("no bus")?;
        let source = playbin.clone();
        std::thread::spawn(move || {
            for message in bus.iter_timed(ClockTime::NONE) {
                report(&message, &source, &event);
            }
        });
        Ok(Self {
            playbin,
            era,
            heard: Cell::new(false),
            filter,
            frame,
            sizes,
            tracks: RefCell::default(),
            chosen: RefCell::default(),
            speed: Cell::new(1.0),
            ready: Cell::new(false),
            choosing: Cell::new(false),
            jumping: Cell::new(false),
            wanted: Cell::new(None),
        })
    }

    pub fn open(&self, path: &Path) -> bool {
        self.close();
        let Ok(address) = gst::glib::filename_to_uri(path, None) else { return false };
        self.playbin.set_property("uri", &address);
        // Subtitles in a file of their own.
        let beside = ["srt", "ass", "ssa", "vtt", "sub"].map(|end| path.with_extension(end));
        let beside = beside.iter().find(|file| file.is_file());
        let beside = beside.and_then(|file| gst::glib::filename_to_uri(file, None).ok());
        // Subtitles inside of a film are for those who ask; a file beside it is a wish.
        self.show_text(beside.is_some());
        self.playbin.set_property("suburi", beside);
        self.find_sound();
        self.play(true);
        true
    }

    pub fn close(&self) {
        self.stop();
        self.sizes.lock().unwrap().film = None;
        self.tracks.borrow_mut().clear();
        self.chosen.borrow_mut().clear();
        self.ready.set(false);
        self.choosing.set(false);
        self.speed.set(1.0);
        self.jumping.set(false);
        self.wanted.set(None);
    }

    fn stop(&self) {
        let _ = self.playbin.set_state(gst::State::Null);
        *self.frame.lock().unwrap() = None;
        self.era.fetch_add(1, Ordering::Relaxed);
    }

    pub fn era(&self) -> u32 {
        self.era.load(Ordering::Relaxed)
    }

    /// A film without sound is better than none, so it is tried before.
    fn find_sound(&self) {
        if self.heard.get() {
            return;
        }
        let sound = make("pulsesink").ok().filter(|sound| {
            // This is the step in which it connects.
            let works = sound.set_state(gst::State::Ready).is_ok();
            let _ = sound.set_state(gst::State::Null);
            works
        });
        self.heard.set(sound.is_some());
        let sink = sound.or_else(|| {
            log!("there is no sound");
            let nothing = make("fakesink").ok()?;
            nothing.set_property("sync", true);
            Some(nothing)
        });
        self.playbin.set_property("audio-sink", sink);
    }

    /// Goes on at the same place, with other sound or without.
    pub fn restart(&self) {
        let position = self.position().unwrap_or_default();
        self.stop();
        self.heard.set(false);
        self.find_sound();
        self.jumping.set(false);
        self.wanted.set(Some((position, true)));
        self.play(true);
    }

    pub fn play(&self, on: bool) {
        let state = if on { gst::State::Playing } else { gst::State::Paused };
        if let Err(error) = self.playbin.set_state(state) {
            log!("cannot play: {error}");
        }
    }

    pub fn take(&self) -> Option<Frame> {
        self.frame.lock().unwrap().take()
    }

    /// The place for the picture has another size now.
    pub fn fit(&self, width: i32, height: i32) {
        let mut sizes = self.sizes.lock().unwrap();
        if sizes.view == (width, height) {
            return;
        }
        sizes.view = (width, height);
        let new = caps(*sizes);
        let known = sizes.film.is_some();
        drop(sizes);
        if known {
            self.filter.set_property("caps", new);
            if self.playbin.current_state() == gst::State::Paused {
                // Makes the picture on screen once more.
                self.jump(self.position().unwrap_or_default(), true);
            }
        }
    }

    pub fn position(&self) -> Option<Duration> {
        self.playbin.query_position::<ClockTime>().map(Duration::from)
    }

    pub fn duration(&self) -> Option<Duration> {
        self.playbin.query_duration::<ClockTime>().map(Duration::from)
    }

    /// Exact jumps take longer, because everything since the last complete picture has to
    /// be decoded.
    pub fn jump(&self, to: Duration, exact: bool) {
        if self.jumping.get() {
            self.wanted.set(Some((to, exact)));
            return;
        }
        let flags =
            SeekFlags::FLUSH | if exact { SeekFlags::ACCURATE } else { SeekFlags::KEY_UNIT };
        let to = ClockTime::try_from(to).unwrap_or(ClockTime::ZERO);
        let result = self.playbin.seek(
            self.speed.get(),
            flags,
            SeekType::Set,
            to,
            SeekType::None,
            ClockTime::NONE,
        );
        self.jumping.set(result.is_ok());
    }

    /// After `Event::Arrived`.
    pub fn arrived(&self) {
        self.jumping.set(false);
        if let Some((to, exact)) = self.wanted.take() {
            self.jump(to, exact);
        }
    }

    pub fn set_speed(&self, speed: f64) {
        self.speed.set(speed);
        self.jump(self.position().unwrap_or_default(), true);
    }

    /// 0 to 1, in steps that sound even.
    pub fn set_volume(&self, volume: f64) {
        self.playbin.set_property("volume", volume.powi(3));
    }

    pub fn set_tracks(&self, tracks: Vec<Track>) {
        *self.tracks.borrow_mut() = tracks;
    }

    /// The film runs. Until now GStreamer has chosen by itself, because it may stop for
    /// good when somebody chooses while it is still putting its parts together.
    pub fn ready(&self) {
        if !self.ready.replace(true) {
            self.show_text(true);
        }
    }

    /// `native-video` would save a conversion, but subtitles do not work with it.
    fn show_text(&self, on: bool) {
        let flags = "video+audio+soft-volume+deinterlace";
        let flags = if on { format!("{flags}+text") } else { flags.into() };
        self.playbin.set_property_from_str("flags", &flags);
    }

    pub fn tracks(&self, kind: Kind) -> Vec<(Track, bool)> {
        let chosen = self.chosen.borrow();
        let tracks = self.tracks.borrow();
        let of_kind = tracks.iter().filter(|track| track.kind == kind);
        of_kind.map(|track| (track.clone(), chosen.contains(&track.id))).collect()
    }

    /// `None` switches this kind off.
    pub fn choose(&self, kind: Kind, id: Option<&str>) {
        if !self.ready.get() {
            return;
        }
        let of_kind: Vec<_> = self.tracks(kind).into_iter().map(|(track, _)| track.id).collect();
        let mut chosen = self.chosen.borrow().clone();
        let before = chosen.len();
        chosen.retain(|id| !of_kind.contains(id));
        // Only from one to another: a jump while GStreamer puts in or takes out the part
        // for subtitles would stop the film.
        self.choosing.set(chosen.len() < before && id.is_some());
        chosen.extend(id.map(String::from));
        if kind == Kind::Text {
            // Takes the line on screen away, too.
            self.show_text(id.is_some());
            if id.is_none() {
                *self.chosen.borrow_mut() = chosen;
                return;
            }
        }
        if !chosen.is_empty() {
            let ids = chosen.iter().map(String::as_str);
            self.playbin.send_event(gst::event::SelectStreams::new(ids));
        }
    }

    /// After `Event::Selected`. Subtitles come only once, at their beginning, so the one
    /// that should be on screen now has to be read again.
    pub fn selected(&self, tracks: Vec<String>) {
        *self.chosen.borrow_mut() = tracks;
        if self.choosing.take() {
            self.jump(self.position().unwrap_or_default(), true);
        }
    }
}

impl Drop for Player {
    fn drop(&mut self) {
        let _ = self.playbin.set_state(gst::State::Null);
    }
}

fn track(stream: &gst::Stream) -> Option<Track> {
    let kind = stream.stream_type();
    let kind = if kind.contains(StreamType::VIDEO) {
        Kind::Picture
    } else if kind.contains(StreamType::AUDIO) {
        Kind::Sound
    } else if kind.contains(StreamType::TEXT) {
        Kind::Text
    } else {
        return None;
    };
    let tags = stream.tags();
    let name = tags.as_ref().and_then(|tags| {
        let title = tags.get::<gst::tags::Title>().map(|title| title.get().to_string());
        title.or_else(|| tags.get::<gst::tags::LanguageCode>().map(|code| code.get().to_string()))
    });
    let id = stream.stream_id()?.to_string();
    Some(Track { id, kind, name: name.unwrap_or_default() })
}

fn report(message: &gst::Message, playbin: &gst::Element, event: &impl Fn(Event)) {
    match message.view() {
        MessageView::Error(error) => {
            let sound = message
                .src()
                .and_then(|source| source.downcast_ref::<gst::Element>())
                .and_then(|element| element.factory())
                .is_some_and(|factory| factory.name() == "pulsesink");
            if sound {
                return event(Event::NoSound);
            }
            log!("{}: {:?}", error.error(), error.debug());
            let error = error.error();
            event(Event::Problem(problem(&error)));
        }
        MessageView::Eos(_) => event(Event::End),
        MessageView::StreamsSelected(message) => {
            let ids = message.streams().filter_map(|stream| stream.stream_id());
            event(Event::Selected(ids.map(String::from).collect()));
        }
        MessageView::AsyncDone(_) => event(Event::Arrived),
        MessageView::StateChanged(change) if message.src() == Some(playbin.upcast_ref()) => {
            if change.pending() == gst::State::VoidPending {
                event(Event::Playing(change.current() == gst::State::Playing));
            }
        }
        MessageView::StreamCollection(streams) => {
            let tracks = streams.stream_collection().iter().filter_map(|s| track(&s)).collect();
            event(Event::Tracks(tracks));
        }
        MessageView::Tag(tag) => {
            let tags = tag.tags();
            let title = tags.get::<gst::tags::Title>().map(|title| title.get().to_string());
            let artist = tags.get::<gst::tags::Artist>().map(|artist| artist.get().to_string());
            if title.is_some() || artist.is_some() {
                event(Event::Title(title, artist));
            }
        }
        MessageView::Element(element) => {
            let missing = element.structure().filter(|s| s.name() == "missing-plugin");
            if let Some(missing) = missing {
                let name = missing.get::<String>("name").unwrap_or_default();
                event(Event::Problem(Problem::Codec(name)));
            }
        }
        _ => {}
    }
}

fn problem(error: &gst::glib::Error) -> Problem {
    use gst::{ResourceError, StreamError};
    if error.matches(ResourceError::NotFound) || error.matches(ResourceError::OpenRead) {
        Problem::Missing
    } else if error.matches(StreamError::CodecNotFound) || error.matches(StreamError::Decrypt) {
        Problem::Codec(String::new())
    } else if error.matches(StreamError::TypeNotFound)
        || error.matches(StreamError::WrongType)
        || error.matches(StreamError::Demux)
        || error.matches(StreamError::Decode)
    {
        Problem::Unreadable
    } else {
        Problem::Other
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn sizes() {
        assert_eq!(fit((854, 480), (800, 560)), (800, 450));
        assert_eq!(fit((480, 854), (800, 560)), (314, 560));
        assert_eq!(fit((640, 480), (640, 480)), (640, 480));
        assert_eq!(fit((10000, 10), (100, 100)), (100, 2));
    }

    #[test]
    fn problems() {
        gst::init().unwrap();
        let error = |kind| gst::glib::Error::new(kind, "");
        assert_eq!(problem(&error(gst::ResourceError::NotFound)), Problem::Missing);
        assert_eq!(problem(&error(gst::ResourceError::Failed)), Problem::Other);
    }

    #[test]
    fn square_pixels() {
        gst::init().unwrap();
        let caps = gst::Caps::builder("video/x-raw")
            .field("format", "I420")
            .field("width", 720)
            .field("height", 576)
            .field("framerate", gst::Fraction::new(25, 1))
            .field("pixel-aspect-ratio", gst::Fraction::new(16, 15))
            .build();
        assert_eq!(film_size(&caps), Some((768, 576)));
    }
}
