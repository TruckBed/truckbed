//! Playback sessions. A session offers an ABR ladder of renditions ([`crate::ladder`]) on
//! one segment timeline, so players can switch between them at any segment. Each rendition
//! runs at most one ffmpeg job, started when a player first asks for it, restarted when the
//! player seeks outside what's being encoded, paused when it runs too far ahead, and stopped
//! when players stop fetching it. Each rendition keeps the segments near the player's
//! position and deletes the rest; one that is asked for again is made again.
//!
//! A rendition found finished in the store of prepared renditions ([`crate::prepared`]) is
//! served from there instead: no job runs for it, and nothing in its folder is deleted.
//! [`TranscodeManager::make`] puts a rendition there, with the jobs a playback's has.
//!
//! A session ends when it's told to, or when no player asks it for anything for
//! [`TranscodeConfig::idle_timeout`]. A paused player asks for nothing: as long as it says it
//! is there ([`Session::hold`]) the session stays, without an encoder but with its slot, and
//! the next request starts one again.

use std::collections::{BTreeSet, HashMap, HashSet, VecDeque};
use std::path::{Path, PathBuf};
use std::process::Stdio;
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::{Arc, Mutex as StdMutex, OnceLock};
use std::time::Duration;

use rand::Rng;
use tokio::io::{AsyncBufReadExt, BufReader};
use tokio::process::Command;
use tokio::sync::{Mutex, Notify, Semaphore, oneshot};
// The runtime's clock: idle times and deadlines follow it, as the timers here do.
use tokio::time::Instant;

use crate::command::{BURN_ASS, BURN_FONTS, JobSpec, Keyframes, VideoEncoder};
use crate::decision::{AudioPlan, Burn, Decision, PlayMode, VideoPlan};
use crate::hls::{self, SegmentPlan, Variant};
use crate::in_flight::InFlight;
use crate::ladder::{self, LadderSource};
use crate::mp4::{self, Track};
use crate::prepared::{self, Made, MakeError, Stored};
use crate::slots::{EncoderGuard, SessionSlot, Slots};
use crate::subtitles;

/// Seconds of video in a segment of a re-encoded playback. (A repackaged one is cut at the
/// file's own keyframes.) A player switches quality and starts after a seek at the start of a
/// segment, so shorter ones react sooner and longer ones make fewer requests.
const SEGMENT_SECONDS: u32 = 6;

/// How far ahead of what the player last asked for an encoder runs before it pauses. It goes
/// on once less than half of that is left. Each playback keeps this much video on disk.
const THROTTLE_AHEAD: Duration = Duration::from_secs(90);

// Half of it holds a segment, or a player would wait for the encoder to go on.
const _: () = assert!(THROTTLE_AHEAD.as_secs() >= 2 * SEGMENT_SECONDS as u64);

/// How long a session lasts without a request before its player counts as gone. Players with a
/// full buffer ask for nothing for a while, so it is far longer than a segment.
const IDLE_TIMEOUT: Duration = Duration::from_secs(5 * 60);

#[derive(Debug, Clone)]
pub struct TranscodeConfig {
    pub ffmpeg_path: String,
    /// Session folders live here (as `session-<id>`).
    pub work_dir: PathBuf,
    /// Length of transcoded segments.
    pub segment_secs: u32,
    /// Pause the encoder when it's this far ahead of what the player last asked for.
    pub throttle_ahead: Duration,
    /// Keep segments this far behind what the player last asked for; older ones are deleted.
    pub keep_behind: Duration,
    /// End sessions that saw no requests for this long, unless a paused player holds them
    /// ([`Session::hold`]).
    pub idle_timeout: Duration,
    /// Videos the processor converts (re-encodes) at once, see [`crate::slots`]. A remux
    /// counts while one of its lower qualities is the one played. 0: the processor never
    /// converts, not even what the graphics card fails on.
    pub max_cpu_transcodes: usize,
    /// Videos the graphics card converts at once. A video counts by the encoder it starts
    /// with. 0: the graphics card never converts.
    pub max_gpu_transcodes: usize,
    /// How many videos one user may have converting, of both kinds together; 0 for no
    /// limit of their own.
    pub max_transcodes_per_user: usize,
    /// How long a request waits for a segment that's being encoded.
    pub segment_wait: Duration,
    /// Renditions offered per session, the best one included (1: no ABR).
    pub abr_renditions: usize,
    /// Stop a rendition's encoder after this long without requests (the player switched
    /// to another rendition, or is paused). A remux gives its slot back after this long on the
    /// copied rendition.
    pub rendition_idle: Duration,
    /// The store of renditions made ahead of time ([`crate::prepared`]). `None`: every
    /// rendition is made while it is played.
    pub prepared_dir: Option<PathBuf>,
}

impl Default for TranscodeConfig {
    fn default() -> Self {
        Self {
            ffmpeg_path: "ffmpeg".into(),
            work_dir: std::env::temp_dir().join("truckbed-transcodes"),
            segment_secs: SEGMENT_SECONDS,
            throttle_ahead: THROTTLE_AHEAD,
            keep_behind: Duration::from_secs(180),
            idle_timeout: IDLE_TIMEOUT,
            max_cpu_transcodes: 4,
            max_gpu_transcodes: 4,
            max_transcodes_per_user: 0,
            segment_wait: Duration::from_secs(30),
            abr_renditions: 4,
            rendition_idle: Duration::from_secs(30),
            prepared_dir: None,
        }
    }
}

#[derive(Debug, thiserror::Error)]
pub enum SessionError {
    #[error("no such playback session")]
    NotFound,
    #[error("no such segment")]
    NoSuchSegment,
    #[error("the server is already converting {0} videos on the {1}; try again later")]
    Busy(usize, crate::command::EncoderKind),
    #[error("you're already converting {0} videos; stop one and try again")]
    UserBusy(usize),
    #[error("This server doesn't convert video, and this choice needs it.")]
    ConversionOff,
    #[error("timed out waiting for the encoder")]
    Timeout,
    #[error("cannot start ffmpeg ({path}): {source}")]
    Spawn {
        path: String,
        source: std::io::Error,
    },
    #[error("transcoding failed: {0}")]
    Failed(String),
    #[error(transparent)]
    Io(#[from] std::io::Error),
}

/// A playback whose conversion failed for good, for [`TranscodeManager::on_failure`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TranscodeFailure {
    pub session_id: String,
    pub user_id: i64,
    pub item_id: i64,
    /// ffmpeg's last line of output, or why it couldn't start.
    pub error: String,
}

/// Told about every [`TranscodeFailure`], once per session.
pub type FailureHook = Arc<dyn Fn(TranscodeFailure) + Send + Sync>;

/// A session's way to report its failure: once, whichever of its renditions fails first.
struct FailureReport {
    session_id: String,
    user_id: i64,
    item_id: i64,
    hook: Arc<OnceLock<FailureHook>>,
    reported: AtomicBool,
}

impl FailureReport {
    fn report(&self, error: &str) {
        if self.reported.swap(true, Ordering::SeqCst) {
            return;
        }
        if let Some(hook) = self.hook.get() {
            hook(TranscodeFailure {
                session_id: self.session_id.clone(),
                user_id: self.user_id,
                item_id: self.item_id,
                error: error.to_owned(),
            });
        }
    }
}

/// What to play: built by the caller from the item, file and decision.
#[derive(Debug, Clone)]
pub struct SessionSpec {
    pub user_id: i64,
    pub item_id: i64,
    pub file_id: i64,
    pub input: PathBuf,
    pub decision: Decision,
    pub start_ms: i64,
    pub duration_ms: i64,
    /// When the video's last frame is shown, if known ([`crate::tail`]): the sound can go on
    /// for longer, and a converted video has no segments after it ([`SegmentPlan::fixed`]).
    pub last_frame_ms: Option<i64>,
    /// Source keyframes (ms), required when video is copied. A converted one's segments go by
    /// them where the last frame isn't known ([`SegmentPlan::fixed_by_keyframes`]).
    pub keyframes_ms: Option<Vec<i64>>,
    /// A seek in the source finds a position in the file, not a keyframe
    /// ([`crate::decision::seeks_by_position`]).
    pub seeks_by_position: bool,
    pub source_width: u32,
    pub source_height: u32,
    /// Video codec (ffprobe name) and bit depth of the source.
    pub source_codec: String,
    pub source_bit_depth: u32,
    /// Codec (ffprobe name) of the audio track the decision names.
    pub source_audio_codec: Option<String>,
    pub frame_rate: Option<f64>,
    /// Source bits per second, for the playlist's BANDWIDTH when copying.
    pub source_bitrate: Option<u64>,
    /// HDR source: lower ABR renditions are tone-mapped to SDR H.264.
    pub source_hdr: bool,
    /// The client can switch video codec mid-stream (`ClientCapabilities::codec_switch`).
    pub codec_switch: bool,
}

/// A live playback session, as listed for admins.
#[derive(Debug, Clone, serde::Serialize, utoipa::ToSchema)]
#[serde(rename_all = "camelCase")]
pub struct SessionInfo {
    pub id: String,
    pub user_id: i64,
    pub item_id: i64,
    pub file_id: i64,
    pub mode: PlayMode,
    pub rendition: String,
    pub encoder: String,
    /// Encoding speed relative to realtime (1.0 = realtime), when known.
    pub speed: Option<f64>,
    /// The encoder is paused because it's far enough ahead of the player.
    pub throttled: bool,
    pub segments_ready: usize,
    pub segment_count: usize,
    /// Every rendition offered (best first), for players and the dashboard.
    pub renditions: Vec<RenditionInfo>,
}

/// One rendition of a session.
#[derive(Debug, Clone, serde::Serialize, utoipa::ToSchema)]
#[serde(rename_all = "camelCase")]
pub struct RenditionInfo {
    /// Id, as in the master playlist's URIs (`{id}/index.m3u8`).
    pub id: String,
    pub mode: PlayMode,
    pub width: u32,
    pub height: u32,
    /// Peak bits per second, as in the master playlist.
    pub bandwidth: u64,
    pub encoder: String,
    /// An encoder is running for it.
    pub active: bool,
    /// Encoding speed relative to realtime, when known.
    pub speed: Option<f64>,
    /// The encoder can't keep up with playback: players should avoid this rendition.
    pub slow: bool,
    pub segments_ready: usize,
}

/// Whether a job's speed says how fast this server makes that output. Speed is ffmpeg's
/// average since the job started, so it needs a few seconds to mean anything, and a job that
/// was ever throttled (paused for being far ahead) is fast enough by definition.
fn speed_counts(running_for: Duration, ever_throttled: bool) -> bool {
    !ever_throttled && running_for >= Duration::from_secs(10)
}

/// Whether a running job is too slow for realtime playback.
pub fn is_slow(speed: Option<f64>, running_for: Duration, ever_throttled: bool) -> bool {
    speed_counts(running_for, ever_throttled) && speed.is_some_and(|s| s < 1.0)
}

struct Job {
    id: u32,
    start_index: usize,
    pid: Option<u32>,
    kill: Option<oneshot::Sender<()>>,
    /// Highest segment index this job has produced.
    produced: Option<usize>,
    /// Job playlist entries already filed.
    seen: HashSet<String>,
    paused: bool,
    ever_paused: bool,
    exited: bool,
    /// It failed, and [`Rendition::retry`] will start another at the segment last asked for.
    retrying: bool,
    started: Instant,
    /// The job's place among the session's encoders (video encodes only), given back when
    /// the job ends.
    encoder: Option<EncoderGuard>,
}

impl Job {
    /// The next segment this job will write.
    fn frontier(&self) -> usize {
        self.produced.map_or(self.start_index, |p| p + 1)
    }

    /// Whether waiting for segment `index`, which isn't ready, makes sense: this job will
    /// write it, within about 30 s of video. What lies behind the frontier was deleted or
    /// never written, and this job won't go back for it.
    fn will_reach(&self, plan: &SegmentPlan, index: usize) -> bool {
        !self.exited
            && index >= self.start_index
            && index >= self.frontier()
            && plan.start_ms(index) - plan.start_ms(self.frontier()) <= 30_000
    }

    fn stop(&mut self) {
        if self.paused {
            signal(self.pid, false);
        }
        if let Some(kill) = self.kill.take() {
            let _ = kill.send(());
        }
    }
}

/// How long after a failure in the middle of a video ffmpeg is started again: the first time,
/// and the second within [`RETRY_WINDOW`]. Another failure in that time ends the rendition.
const RETRY_AFTER: [Duration; 2] = [Duration::from_secs(1), Duration::from_secs(4)];
const RETRY_WINDOW: Duration = Duration::from_secs(60);

/// When a rendition's ffmpeg failed lately.
#[derive(Default)]
struct Failures(VecDeque<Instant>);

impl Failures {
    /// Notes a failure at `now`, and says after how long to try again, if at all.
    fn retry_after(&mut self, now: Instant) -> Option<Duration> {
        self.0.retain(|at| now.duration_since(*at) < RETRY_WINDOW);
        let delay = RETRY_AFTER.get(self.0.len()).copied()?;
        self.0.push_back(now);
        Some(delay)
    }
}

/// How far before a keyframe a seek that lands between keyframes has to aim: it goes by decode
/// times, which sit some frames before presentation times.
const SEEK_MARGIN_MS: i64 = 200;

/// How far before `start_ms` to start reading a file whose seeks land between keyframes, so
/// there is a picture from the start on: a little before the last of `keyframes` (ascending)
/// up to there, or far enough for most files when they aren't known.
fn preroll_ms(keyframes: &[i64], start_ms: i64) -> i64 {
    const UNKNOWN: i64 = 10_000;
    let before = match keyframes.partition_point(|k| *k <= start_ms) {
        0 if keyframes.is_empty() => UNKNOWN,
        0 => start_ms,
        n => start_ms - keyframes[n - 1] + SEEK_MARGIN_MS,
    };
    before.min(start_ms)
}

/// How far before segment `index` to start copying such a file. What a copy finds first there
/// is sound from well before the picture, which players would take for the segment's start. So
/// it starts with the segment before, which isn't kept, and cuts this one like any other.
fn lead_in_ms(plan: &SegmentPlan, index: usize) -> i64 {
    let start_ms = plan.start_ms(index);
    // Segments of a set length are counted from the first keyframe copied, so that has to be
    // the one the segment before starts at. (Every frame is a keyframe there: none is reordered.)
    let margin = match plan.grouped_ms() {
        Some(_) => 0,
        None => SEEK_MARGIN_MS,
    };
    (start_ms - plan.start_ms(index.saturating_sub(1)) + margin).min(start_ms)
}

/// Which of a rendition's `ready` segments to delete. Kept is what overlaps the time from
/// `keep_behind` before `position_ms` (the start of the segment last asked for) to `ahead`
/// after it, or to the job's `frontier` where that is further. Times are looked up in
/// the rendition's own `plan`.
fn outside_kept_range(
    plan: &SegmentPlan,
    position_ms: i64,
    keep_behind: Duration,
    ahead: Duration,
    frontier: Option<usize>,
    ready: &BTreeSet<usize>,
) -> Vec<usize> {
    let from = position_ms - keep_behind.as_millis() as i64;
    let ahead = position_ms + ahead.as_millis() as i64;
    let to = frontier.map_or(ahead, |f| ahead.max(plan.start_ms(f)));
    ready
        .iter()
        .copied()
        .filter(|&i| plan.end_ms(i) <= from || plan.start_ms(i) > to)
        .collect()
}

/// What every job of a rendition is made from: all of a [`JobSpec`] but where the job starts
/// and where it writes. ffmpeg's arguments are built from it without a process.
struct JobSource<'a> {
    input: &'a Path,
    decision: &'a Decision,
    plan: &'a SegmentPlan,
    keyframes: Keyframes,
    /// Set where a seek lands between keyframes: the source's keyframes (ms), as far as known.
    positioned: Option<&'a [i64]>,
    /// [`TranscodeConfig::segment_secs`].
    segment_secs: u32,
    source_width: u32,
    source_height: u32,
    source_codec: &'a str,
    source_bit_depth: u32,
    source_audio_codec: Option<&'a str>,
    frame_rate: Option<f64>,
}

impl JobSource<'_> {
    /// Its jobs start copying a segment early, see [`lead_in_ms`].
    fn has_lead_in(&self) -> bool {
        self.positioned.is_some() && self.decision.video == VideoPlan::Copy
    }

    /// ffmpeg's arguments for job `id`, which starts at segment `index` and writes into
    /// `out_dir`.
    fn args(
        &self,
        encoder: &dyn VideoEncoder,
        id: u32,
        index: usize,
        out_dir: &Path,
    ) -> Vec<String> {
        let start_ms = self.plan.start_ms(index);
        let segment_ms = self
            .plan
            .grouped_ms()
            .unwrap_or(i64::from(self.segment_secs) * 1000);
        JobSpec {
            input: self.input,
            decision: self.decision,
            encoder,
            job_id: id,
            start_index: index,
            segments: self.plan.len() - index,
            last_segment: self.plan.last_segment(segment_ms),
            start_ms,
            preroll_ms: match self.positioned {
                Some(_) if self.has_lead_in() => lead_in_ms(self.plan, index),
                Some(keyframes) => preroll_ms(keyframes, start_ms),
                None => 0,
            },
            segment_secs: self
                .plan
                .grouped_secs()
                .unwrap_or(f64::from(self.segment_secs)),
            source_width: self.source_width,
            source_height: self.source_height,
            source_codec: self.source_codec,
            source_bit_depth: self.source_bit_depth,
            source_audio_codec: self.source_audio_codec,
            frame_rate: self.frame_rate,
            keyframes: self.keyframes,
            out_dir,
        }
        .args()
    }
}

#[derive(Default)]
struct State {
    job: Option<Job>,
    next_job: u32,
    /// Segments that can be served: each one's file is in the folder ([`Rendition::prune`]).
    ready: BTreeSet<usize>,
    tracks: Option<Vec<Track>>,
    requested: usize,
    error: Option<String>,
    failures: Failures,
    /// The latest job's speed, as ffmpeg last reported it.
    speed: Option<f64>,
}

/// One rendition of a session: its own folder, encoder job and segments.
pub struct Rendition {
    session_id: String,
    /// Names its folder and URLs.
    pub id: String,
    pub decision: Decision,
    pub plan: SegmentPlan,
    keyframes: Keyframes,
    /// Latest segment any rendition of the session was asked for (shared by the session). An
    /// index means the same time in each of them: they are cut on one [`Session::plan`].
    position: Arc<AtomicUsize>,
    /// The session's last request (shared): idle sessions end.
    session_access: Arc<StdMutex<Instant>>,
    /// Encoding speed measured for this exact output, kept across sessions (shared by the
    /// manager): a 4K tone-mapped rendition known to run at 0.4x is flagged before it runs.
    speeds: Arc<StdMutex<HashMap<String, f64>>>,
    input: PathBuf,
    /// Set where a seek lands between keyframes: the source's keyframes (ms), as far as known.
    positioned: Option<Arc<[i64]>>,
    dir: PathBuf,
    /// `dir` is a folder of the store of prepared renditions: every segment is in it, no job
    /// ever runs for this rendition, and nothing in the folder is deleted.
    prepared: bool,
    /// It is being made for the store ([`TranscodeManager::make`]): its encoder isn't held
    /// back, no segment is deleted, and no other encoder takes over from one that fails.
    keep_all: bool,
    config: TranscodeConfig,
    /// Current encoder. If it fails before producing anything it is switched to its own
    /// CPU-decoding variant, then to `fallback`.
    encoder: StdMutex<Arc<dyn VideoEncoder>>,
    fallback: Option<Arc<dyn VideoEncoder>>,
    source_width: u32,
    source_height: u32,
    source_codec: String,
    source_bit_depth: u32,
    source_audio_codec: Option<String>,
    frame_rate: Option<f64>,
    bandwidth: u64,
    state: Mutex<State>,
    /// Held while segment files are filed or deleted, see [`Rendition::prune`].
    files: Mutex<()>,
    changed: Notify,
    /// Shared with the session's slot, which stops the encoder asked for least recently.
    last_access: Arc<StdMutex<Instant>>,
    /// Whether a player has asked for this rendition.
    fetched: AtomicBool,
    /// The session's transcode slot (shared by its renditions).
    slot: Arc<SessionSlot>,
    stderr: Arc<StdMutex<VecDeque<String>>>,
    /// Shared by the session's renditions.
    failure: Arc<FailureReport>,
}

/// A filesystem- and URL-safe id describing every output parameter, so different outputs
/// never share files.
pub fn rendition_id(d: &Decision) -> String {
    let video = match &d.video {
        VideoPlan::Copy => "copy".to_owned(),
        VideoPlan::Encode {
            codec,
            height,
            bitrate,
            tonemap,
            ..
        } => format!(
            "{codec}-{height}p-{}k{}",
            bitrate / 1000,
            if *tonemap { "-sdr" } else { "" }
        ),
    };
    let audio = match (d.audio_index, &d.audio) {
        (Some(i), Some(AudioPlan::Copy)) => format!("-a{i}"),
        (
            Some(i),
            Some(AudioPlan::Encode {
                codec, channels, ..
            }),
        ) => {
            format!("-a{i}-{codec}{channels}")
        }
        _ => "-noaudio".to_owned(),
    };
    let subs = d
        .burn
        .as_ref()
        .map(|b| format!("-burn-{}", b.key()))
        .unwrap_or_default();
    format!("{video}{audio}{subs}")
}

pub(crate) fn new_id() -> String {
    let mut bytes = [0u8; 16];
    rand::rng().fill_bytes(&mut bytes);
    bytes.iter().map(|b| format!("{b:02x}")).collect()
}

/// Pauses (SIGSTOP) or resumes (SIGCONT) ffmpeg.
fn signal(pid: Option<u32>, pause: bool) {
    if let Some(pid) = pid.and_then(|p| i32::try_from(p).ok()) {
        use nix::sys::signal::{Signal, kill};
        let sig = if pause {
            Signal::SIGSTOP
        } else {
            Signal::SIGCONT
        };
        if let Err(e) = kill(nix::unistd::Pid::from_raw(pid), sig) {
            tracing::debug!(pid, "cannot signal ffmpeg: {e}");
        }
    }
}

/// How long the making of a rendition for the store waits for each segment: a machine that
/// converts far slower than a video plays still gets there, and an ffmpeg that hangs is given
/// up on.
const MAKING_SEGMENT_WAIT: Duration = Duration::from_secs(30 * 60);

/// Renditions made for the store at once ([`TranscodeManager::make`]). An encoder that isn't
/// held back takes the whole machine, so more of them finish no sooner.
const MAKINGS_AT_ONCE: usize = 1;

/// What a rendition served from the store of prepared renditions names as its encoder
/// ([`RenditionInfo::encoder`]), beside the encoders' own names and `copy`.
pub const PREPARED_ENCODER: &str = "prepared";

/// What to do with an encoder that is `ahead_ms` ahead of its player: pause it (`Some(true)`)
/// beyond `limit_ms`, let it go on (`Some(false)`) once less than half of that is left.
fn pause_change(paused: bool, ahead_ms: i64, limit_ms: i64) -> Option<bool> {
    if !paused && ahead_ms > limit_ms {
        Some(true)
    } else if paused && ahead_ms < limit_ms / 2 {
        Some(false)
    } else {
        None
    }
}

impl Rendition {
    pub fn dir(&self) -> &Path {
        &self.dir
    }

    fn encoder(&self) -> Arc<dyn VideoEncoder> {
        self.encoder.lock().expect("not poisoned").clone()
    }

    /// Name of the encoder re-encoding this session's video (`software`, `vaapi`, ...);
    /// `prepared` for a rendition that was made ahead of time.
    pub fn encoder_name(&self) -> &'static str {
        if self.prepared {
            PREPARED_ENCODER
        } else {
            self.encoder().name()
        }
    }

    /// It is served from the store of prepared renditions.
    pub fn is_prepared(&self) -> bool {
        self.prepared
    }

    /// Playing it takes an encoder: its video is converted, and not ahead of time.
    fn is_converted_live(&self) -> bool {
        !self.prepared && self.decision.video != VideoPlan::Copy
    }

    /// Its jobs start copying a segment early, see [`lead_in_ms`].
    fn has_lead_in(&self) -> bool {
        self.job_source().has_lead_in()
    }

    fn touch(&self) {
        let now = Instant::now();
        *self.last_access.lock().expect("not poisoned") = now;
        *self.session_access.lock().expect("not poisoned") = now;
        self.fetched.store(true, Ordering::Relaxed);
        if self.is_converted_live() {
            self.slot.converted_asked_for();
        }
    }

    /// Output size (the source's when copying).
    pub fn size(&self) -> (u32, u32) {
        match &self.decision.video {
            VideoPlan::Copy => (self.source_width, self.source_height),
            VideoPlan::Encode { width, height, .. } => (*width, *height),
        }
    }

    fn idle_for(&self) -> Duration {
        self.last_access.lock().expect("not poisoned").elapsed()
    }

    pub async fn info(&self) -> RenditionInfo {
        let st = self.state.lock().await;
        let (width, height) = self.size();
        let job = st.job.as_ref().filter(|j| !j.exited);
        // A running job knows best; otherwise the last measurement for this output stands.
        let measured = self
            .speeds
            .lock()
            .expect("not poisoned")
            .get(&self.id)
            .copied();
        // A measurement of this output made live says nothing of one that is on disk.
        let speed = st.speed.or(measured).filter(|_| !self.prepared);
        RenditionInfo {
            id: self.id.clone(),
            mode: self.decision.mode,
            width,
            height,
            bandwidth: self.bandwidth,
            encoder: match self.decision.video {
                _ if self.prepared => PREPARED_ENCODER.into(),
                VideoPlan::Copy => "copy".into(),
                VideoPlan::Encode { .. } => self.encoder().name().into(),
            },
            active: job.is_some(),
            speed,
            slow: self.is_converted_live()
                && match job {
                    Some(job) => is_slow(speed, job.started.elapsed(), job.ever_paused),
                    None => is_slow(measured, Duration::MAX, false),
                },
            segments_ready: st.ready.len(),
        }
    }

    async fn throttled(&self) -> bool {
        self.state
            .lock()
            .await
            .job
            .as_ref()
            .is_some_and(|j| j.paused && !j.exited)
    }

    pub fn media_playlist(&self) -> String {
        self.touch();
        hls::media_playlist(&self.plan)
    }

    pub async fn init_segment(self: &Arc<Self>) -> Result<PathBuf, SessionError> {
        self.tracks().await?;
        Ok(self.dir.join("init.mp4"))
    }

    async fn tracks(self: &Arc<Self>) -> Result<Vec<Track>, SessionError> {
        self.touch();
        let deadline = Instant::now() + self.config.segment_wait;
        loop {
            let notified = self.changed.notified();
            tokio::pin!(notified);
            notified.as_mut().enable();
            {
                let mut st = self.state.lock().await;
                if let Some(t) = &st.tracks {
                    return Ok(t.clone());
                }
                if let Some(e) = &st.error {
                    return Err(SessionError::Failed(e.clone()));
                }
                if st.job.as_ref().is_none_or(|j| j.exited) {
                    // A rendition the player just switched to starts where it is playing.
                    let at = if st.job.is_none() && st.ready.is_empty() {
                        self.position
                            .load(Ordering::Relaxed)
                            .min(self.plan.len().saturating_sub(1))
                    } else {
                        st.requested
                    };
                    st.requested = at;
                    self.start_job(&mut st, at)?;
                }
            }
            let left = deadline.saturating_duration_since(Instant::now());
            if left.is_zero() {
                return Err(SessionError::Timeout);
            }
            let _ = tokio::time::timeout(left.min(Duration::from_secs(1)), notified).await;
        }
    }

    fn segment_path(&self, index: usize) -> PathBuf {
        self.dir.join(format!("{index}.m4s"))
    }

    /// The path of segment `index`, once it exists. Starts or moves the encoder as needed.
    /// A later request elsewhere can delete the file before the caller opens it: ask again
    /// then, and it is made again.
    pub async fn segment(self: &Arc<Self>, index: usize) -> Result<PathBuf, SessionError> {
        if index >= self.plan.len() {
            return Err(SessionError::NoSuchSegment);
        }
        self.touch();
        // Only a segment says that a quality which takes no encoder is played (the copied
        // one, or a prepared one): its init segment is read for the list of qualities too.
        if !self.is_converted_live() {
            self.slot.copied_asked_for();
        }
        self.position.store(index, Ordering::Relaxed);
        let deadline = Instant::now() + self.config.segment_wait;
        // The jobs this request started: one, and another when a request elsewhere took the
        // encoder away before it got here.
        let mut started: Vec<u32> = Vec::new();
        loop {
            let notified = self.changed.notified();
            tokio::pin!(notified);
            notified.as_mut().enable();
            {
                let mut st = self.state.lock().await;
                if st.ready.contains(&index) {
                    st.requested = index;
                    self.throttle(&mut st);
                    let rendition = self.clone();
                    tokio::spawn(async move { rendition.prune(Some(index)).await });
                    return Ok(self.segment_path(index));
                }
                if let Some(e) = &st.error {
                    return Err(SessionError::Failed(e.clone()));
                }
                let job = st.job.as_ref();
                let reachable = job.is_some_and(|j| j.retrying || j.will_reach(&self.plan, index));
                // Another request's job is left alone until it has made what it was started
                // for, so requests far apart are answered one after the other.
                let free = job.is_none_or(|j| j.exited || j.produced.is_some());
                if reachable {
                    st.requested = index;
                    self.throttle(&mut st);
                } else if started.is_empty()
                    || (started.len() < 2
                        && free
                        && job.is_none_or(|j| Some(&j.id) != started.last()))
                {
                    st.requested = index;
                    self.start_job(&mut st, index)?;
                    started.extend(st.job.as_ref().map(|j| j.id));
                }
            }
            let left = deadline.saturating_duration_since(Instant::now());
            if left.is_zero() {
                return Err(SessionError::Timeout);
            }
            let _ = tokio::time::timeout(left.min(Duration::from_secs(1)), notified).await;
        }
    }

    /// Pauses the encoder when it's far ahead of the player and resumes it when the player
    /// catches up.
    fn throttle(&self, st: &mut State) {
        if self.keep_all {
            return;
        }
        let requested_ms = self.plan.start_ms(st.requested);
        let Some(job) = st.job.as_mut().filter(|j| !j.exited) else {
            return;
        };
        let ahead_ms = self.plan.start_ms(job.frontier()) - requested_ms;
        let limit_ms = self.config.throttle_ahead.as_millis() as i64;
        let Some(pause) = pause_change(job.paused, ahead_ms, limit_ms) else {
            return;
        };
        signal(job.pid, pause);
        job.paused = pause;
        if pause {
            job.ever_paused = true;
            // It keeps up after all, whatever an earlier job measured.
            self.speeds
                .lock()
                .expect("not poisoned")
                .retain(|id, speed| *id != self.id || *speed >= 1.0);
            tracing::debug!(session = %self.session_id, rendition = %self.id, ahead_ms, "throttling encoder");
        } else {
            tracing::debug!(session = %self.session_id, rendition = %self.id, ahead_ms, "resuming encoder");
        }
    }

    /// What this rendition's jobs are made from.
    fn job_source(&self) -> JobSource<'_> {
        JobSource {
            input: &self.input,
            decision: &self.decision,
            plan: &self.plan,
            keyframes: self.keyframes,
            positioned: self.positioned.as_deref(),
            segment_secs: self.config.segment_secs,
            source_width: self.source_width,
            source_height: self.source_height,
            source_codec: &self.source_codec,
            source_bit_depth: self.source_bit_depth,
            source_audio_codec: self.source_audio_codec.as_deref(),
            frame_rate: self.frame_rate,
        }
    }

    fn start_job(self: &Arc<Self>, st: &mut State, index: usize) -> Result<(), SessionError> {
        if self.prepared {
            // Every segment it has is in the store, where nothing is written.
            return Err(SessionError::NoSuchSegment);
        }
        // Before the old job goes, which runs on when this is refused.
        let (encoder_guard, stopped) = match self.decision.video {
            VideoPlan::Encode { .. } => {
                let kind = self.encoder().kind();
                let (guard, stopped) =
                    self.slot
                        .encoder(&self.id, kind, self.last_access.clone())?;
                (Some(guard), Some(stopped))
            }
            VideoPlan::Copy => (None, None),
        };
        if let Some(mut old) = st.job.take() {
            old.stop();
        }
        st.error = None;
        st.speed = None;
        let id = st.next_job;
        st.next_job += 1;
        let encoder = self.encoder();
        let args = self
            .job_source()
            .args(encoder.as_ref(), id, index, &self.dir);
        tracing::debug!(session = %self.session_id, rendition = %self.id, job = id, index, "ffmpeg {}", args.join(" "));
        let mut child = Command::new(&self.config.ffmpeg_path)
            .args(&args)
            .envs(encoder.env())
            // Burn-in reads `burn.ass` and `fonts/` relative to here (no path escaping).
            .current_dir(&self.dir)
            .stdin(Stdio::null())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .kill_on_drop(true)
            .spawn()
            .map_err(|source| SessionError::Spawn {
                path: self.config.ffmpeg_path.clone(),
                source,
            })?;
        if let Some(guard) = &encoder_guard {
            guard.started();
        }
        let (kill_tx, kill_rx) = oneshot::channel();
        st.job = Some(Job {
            id,
            start_index: index,
            pid: child.id(),
            kill: Some(kill_tx),
            produced: None,
            seen: HashSet::new(),
            paused: false,
            ever_paused: false,
            exited: false,
            retrying: false,
            started: Instant::now(),
            encoder: encoder_guard,
        });

        if let Some(stdout) = child.stdout.take() {
            let session = Arc::downgrade(self);
            tokio::spawn(async move {
                let mut lines = BufReader::new(stdout).lines();
                while let Ok(Some(line)) = lines.next_line().await {
                    let Some(speed) = line.strip_prefix("speed=") else {
                        continue;
                    };
                    let Ok(speed) = speed.trim().trim_end_matches('x').parse::<f64>() else {
                        continue;
                    };
                    let Some(s) = session.upgrade() else { break };
                    let counts = {
                        let mut st = s.state.lock().await;
                        let Some(job) = st.job.as_ref().filter(|j| j.id == id) else {
                            break;
                        };
                        let counts = speed_counts(job.started.elapsed(), job.ever_paused);
                        st.speed = Some(speed);
                        counts
                    };
                    if counts && matches!(s.decision.video, VideoPlan::Encode { .. }) {
                        s.speeds
                            .lock()
                            .expect("not poisoned")
                            .insert(s.id.clone(), speed);
                    }
                }
            });
        }
        if let Some(stderr) = child.stderr.take() {
            let buffer = self.stderr.clone();
            tokio::spawn(async move {
                let mut lines = BufReader::new(stderr).lines();
                while let Ok(Some(line)) = lines.next_line().await {
                    let mut b = buffer.lock().expect("not poisoned");
                    if b.len() == 20 {
                        b.pop_front();
                    }
                    b.push_back(line);
                }
            });
        }

        let session = self.clone();
        tokio::spawn(async move { session.monitor(id, child, kill_rx, stopped).await });
        Ok(())
    }

    async fn monitor(
        self: Arc<Self>,
        job_id: u32,
        mut child: tokio::process::Child,
        mut kill: oneshot::Receiver<()>,
        mut stopped: Option<oneshot::Receiver<()>>,
    ) {
        let mut tick = tokio::time::interval(Duration::from_millis(150));
        let (status, killed) = loop {
            // The session gave this encoder's place to another quality.
            let displaced = async {
                match stopped.as_mut() {
                    Some(stopped) => {
                        let _ = stopped.await;
                    }
                    None => std::future::pending().await,
                }
            };
            tokio::select! {
                _ = &mut kill => {
                    let _ = child.start_kill();
                    break (child.wait().await.ok(), true);
                }
                () = displaced => {
                    tracing::debug!(session = %self.session_id, rendition = %self.id, job = job_id, "encoder stopped for another quality");
                    let _ = child.start_kill();
                    break (child.wait().await.ok(), true);
                }
                status = child.wait() => break (status.ok(), false),
                _ = tick.tick() => self.collect(job_id, None).await,
            }
        };
        let ok = status.is_some_and(|s| s.success());
        if !killed {
            self.collect(job_id, Some(ok)).await;
        }
        let mut st = self.state.lock().await;
        let current = st.job.as_ref().is_some_and(|j| j.id == job_id);
        let mut retry = None;
        if current {
            if let Some(job) = st.job.as_mut() {
                job.exited = true;
            }
            if !ok && !killed {
                let detail = self
                    .stderr
                    .lock()
                    .expect("not poisoned")
                    .iter()
                    .cloned()
                    .collect::<Vec<_>>()
                    .join("\n");
                let encoder = self.encoder();
                tracing::warn!(session = %self.session_id, rendition = %self.id, job = job_id, encoder = encoder.name(), ?status, "ffmpeg failed:\n{detail}");
                let last = detail
                    .lines()
                    .last()
                    .unwrap_or("ffmpeg exited with an error")
                    .to_owned();
                // A GPU that fails before the first segment: the session continues with the
                // GPU encoding what the CPU decodes, then in software. (Later, the output
                // format is fixed by the segments already sent.) A making fails instead: its
                // folder is named for how this encoder makes it.
                let fallback = encoder
                    .cpu_decode_fallback(&self.source_codec, self.source_bit_depth)
                    .or_else(|| self.fallback.clone().filter(|f| f.name() != encoder.name()))
                    .filter(|_| {
                        st.tracks.is_none()
                            && !self.keep_all
                            && matches!(self.decision.video, VideoPlan::Encode { .. })
                    });
                match fallback {
                    Some(fallback) => {
                        tracing::warn!(
                            session = %self.session_id, rendition = %self.id,
                            from = encoder.name(),
                            to = fallback.name(),
                            "encoder failed; falling back"
                        );
                        *self.encoder.lock().expect("not poisoned") = fallback;
                        self.stderr.lock().expect("not poisoned").clear();
                        let at = st.requested;
                        if let Err(e) = self.start_job(&mut st, at) {
                            self.failure.report(&e.to_string());
                            st.error = Some(e.to_string());
                        }
                    }
                    None => {
                        // The encoder worked before: a driver reset or a read error on a
                        // network share can be over in a moment.
                        retry = (st.tracks.is_some())
                            .then(|| st.failures.retry_after(Instant::now()))
                            .flatten();
                        if retry.is_none() {
                            self.failure.report(&last);
                            st.error = Some(last);
                        }
                    }
                }
            }
        }
        // A finished encoder gives its place back (a restarted job has its own); one that is
        // tried again keeps it until then.
        if let Some(job) = st.job.as_mut().filter(|j| j.id == job_id && j.exited) {
            job.retrying = retry.is_some();
            if retry.is_none() {
                job.encoder = None;
            }
        }
        drop(st);
        self.changed.notify_waiters();
        if let Some(delay) = retry {
            self.retry(job_id, delay).await;
        }
        // Partial output of a killed job.
        if killed {
            let prefix = format!("job{job_id}");
            if let Ok(mut entries) = tokio::fs::read_dir(&self.dir).await {
                while let Ok(Some(e)) = entries.next_entry().await {
                    if e.file_name().to_string_lossy().starts_with(&prefix) {
                        let _ = tokio::fs::remove_file(e.path()).await;
                    }
                }
            }
        }
    }

    /// Starts the encoder again `delay` after job `job_id` failed, at the segment last asked
    /// for. Does nothing when another job has taken over or the session stopped this one, and
    /// when that segment is there: the next missing one that is asked for starts the encoder.
    async fn retry(self: &Arc<Self>, job_id: u32, delay: Duration) {
        tokio::time::sleep(delay).await;
        let mut st = self.state.lock().await;
        let at = st.requested;
        let wanted = !st.ready.contains(&at);
        let Some(job) = st.job.as_mut().filter(|j| j.id == job_id) else {
            return;
        };
        job.retrying = false;
        if !wanted {
            job.encoder = None;
            return;
        }
        tracing::info!(session = %self.session_id, rendition = %self.id, index = at, "starting ffmpeg again after a failure");
        if let Err(e) = self.start_job(&mut st, at) {
            if let Some(job) = st.job.as_mut() {
                job.encoder = None;
            }
            self.failure.report(&e.to_string());
            st.error = Some(e.to_string());
        }
        drop(st);
        self.changed.notify_waiters();
    }

    /// Deletes the segments outside the kept range ([`outside_kept_range`]). After a request
    /// was answered, `answered` is its segment: if another one was asked for since, this does
    /// nothing and leaves it to that request, so a request still waiting never moves the range
    /// away from a segment that was just handed out.
    ///
    /// `ready` never lists a segment whose file is gone: an index leaves `ready` before its
    /// file is deleted, and joins it after its file is in place. `files` is held across both
    /// steps, here and in [`Self::collect`], so a segment made again can't be filed under a
    /// name that is still to be deleted. Lock order: `files`, then `state`; no file is touched
    /// with `state` held, and segment requests take only `state`.
    ///
    /// A file that can't be deleted is still whole, so its index goes back into `ready` and the
    /// next pass tries again.
    ///
    /// A prepared rendition's folder is the store's: nothing in it is deleted. Nor is
    /// anything of one that is being made for the store.
    async fn prune(&self, answered: Option<usize>) {
        if self.prepared || self.keep_all {
            return;
        }
        let _files = self.files.lock().await;
        let stale = {
            let mut st = self.state.lock().await;
            let position = self.position.load(Ordering::Relaxed);
            if answered.is_some_and(|index| index != position) {
                return;
            }
            // The job's frontier counts after it has finished too: what it wrote up to the end
            // of the video is kept, not deleted and made again as the player gets near.
            let frontier = st.job.as_ref().map(Job::frontier);
            let stale = outside_kept_range(
                &self.plan,
                self.plan.start_ms(position),
                self.config.keep_behind,
                self.config.throttle_ahead,
                frontier,
                &st.ready,
            );
            for index in &stale {
                st.ready.remove(index);
            }
            stale
        };
        let mut undeleted = Vec::new();
        for index in stale {
            if let Err(e) = tokio::fs::remove_file(self.segment_path(index)).await
                && e.kind() != std::io::ErrorKind::NotFound
            {
                tracing::debug!(session = %self.session_id, rendition = %self.id, index, "cannot delete a segment yet: {e}");
                undeleted.push(index);
            }
        }
        if !undeleted.is_empty() {
            self.state.lock().await.ready.extend(undeleted);
            self.changed.notify_waiters();
        }
    }

    /// Files the segments a job has finished under their playlist index. `succeeded` is how
    /// the job ended, once it has: an ffmpeg that fails still closes the segment it was
    /// writing and lists it, so the last one of an ended playlist waits for that answer, and
    /// is deleted when the job failed.
    ///
    /// The files are read and renamed without the state lock held, so segment requests don't
    /// wait on that I/O; the lock is taken to check the job and to record what was filed. The
    /// job's frontier moves in the same step as `ready`: a segment being filed never looks
    /// like one the job has passed without making it.
    async fn collect(&self, job_id: u32, succeeded: Option<bool>) {
        let (tracks, seen) = {
            let st = self.state.lock().await;
            match st.job.as_ref().filter(|j| j.id == job_id) {
                Some(job) => (st.tracks.clone(), job.seen.clone()),
                None => return,
            }
        };
        let mut changed = false;
        let tracks = match tracks {
            Some(tracks) => tracks,
            None => {
                let Some(tracks) = self.file_init(job_id).await else {
                    return;
                };
                let mut st = self.state.lock().await;
                if st.job.as_ref().is_none_or(|j| j.id != job_id) {
                    return;
                }
                changed = st.tracks.is_none();
                st.tracks.get_or_insert(tracks).clone()
            }
        };

        // Finished segments: those the job's playlist lists, by their start time.
        let playlist = self.dir.join(format!("job{job_id}.m3u8"));
        let text = tokio::fs::read_to_string(&playlist)
            .await
            .unwrap_or_default();
        let mut names: Vec<&str> = text
            .lines()
            .filter(|l| !l.is_empty() && !l.starts_with('#'))
            .map(|l| l.rsplit('/').next().unwrap_or(l))
            .collect();
        if succeeded != Some(true)
            && text.contains("#EXT-X-ENDLIST")
            && let Some(unfinished) = names.pop()
            && succeeded == Some(false)
        {
            let _ = tokio::fs::remove_file(self.dir.join(unfinished)).await;
        }
        let mut found = Vec::new();
        for name in names.into_iter().filter(|name| !seen.contains(*name)) {
            let start_ms = match tokio::fs::File::open(self.dir.join(name)).await {
                Ok(mut file) => match mp4::read_segment_start_ms(&tracks, &mut file).await {
                    Ok(start_ms) => start_ms,
                    Err(_) => continue,
                },
                Err(_) => continue,
            };
            let Some(start_ms) = start_ms else {
                tracing::warn!(session = %self.session_id, rendition = %self.id, segment = %name, "segment without a decode time");
                continue;
            };
            found.push((name.to_owned(), self.plan.nearest_index(start_ms)));
        }

        // Which ones are new: decided under the lock, filed after it.
        let mut to_file = Vec::new();
        let mut unwanted = Vec::new();
        let mut last_found = None;
        let _files = self.files.lock().await;
        if !found.is_empty() {
            let mut st = self.state.lock().await;
            let State { job, ready, .. } = &mut *st;
            let Some(job) = job.as_mut().filter(|j| j.id == job_id) else {
                return;
            };
            for (name, index) in found {
                if !job.seen.insert(name.clone()) {
                    continue;
                }
                changed = true;
                if self.has_lead_in() && index < job.start_index {
                    unwanted.push(name);
                    continue;
                }
                last_found = last_found.max(Some(index));
                if ready.contains(&index) || to_file.iter().any(|(_, i)| *i == index) {
                    unwanted.push(name);
                } else {
                    to_file.push((name, index));
                }
            }
        }
        for name in unwanted {
            let _ = tokio::fs::remove_file(self.dir.join(name)).await;
        }
        let mut filed = Vec::new();
        for (name, index) in to_file {
            if tokio::fs::rename(self.dir.join(&name), self.segment_path(index))
                .await
                .is_ok()
            {
                filed.push(index);
            }
        }

        if changed {
            let mut st = self.state.lock().await;
            st.ready.extend(filed);
            if let Some(job) = st.job.as_mut().filter(|j| j.id == job_id) {
                job.produced = job.produced.max(last_found);
            }
            self.throttle(&mut st);
            drop(st);
            self.changed.notify_waiters();
        }
    }

    /// Copies job `job_id`'s init segment to `init.mp4` and returns its tracks; `None` while
    /// it isn't written yet.
    async fn file_init(&self, job_id: u32) -> Option<Vec<mp4::Track>> {
        let init = self.dir.join(format!("job{job_id}-init.mp4"));
        let bytes = tokio::fs::read(&init).await.ok()?;
        let tracks = mp4::parse_init(&bytes);
        if tracks.is_empty() {
            return None;
        }
        tokio::fs::copy(&init, self.dir.join("init.mp4"))
            .await
            .ok()?;
        Some(tracks)
    }

    /// Stops the encoder (segments already made stay).
    async fn stop_job(&self) {
        if let Some(mut job) = self.state.lock().await.job.take() {
            job.stop();
        }
    }

    /// Stops the encoder if no player asked for this rendition for `after`, and deletes the
    /// segments the session's position has left behind since.
    async fn stop_if_idle(&self, after: Duration) {
        if self.idle_for() <= after {
            return;
        }
        {
            let mut st = self.state.lock().await;
            if st.job.as_ref().is_some_and(|j| !j.exited) {
                tracing::debug!(session = %self.session_id, rendition = %self.id, "stopping idle rendition");
                if let Some(mut job) = st.job.take() {
                    job.stop();
                }
            }
        }
        self.prune(None).await;
    }
}

/// A playback session: the renditions of one file for one player, on one segment timeline.
pub struct Session {
    pub id: String,
    pub user_id: i64,
    pub item_id: i64,
    pub file_id: i64,
    /// The timeline every rendition is cut on.
    pub plan: SegmentPlan,
    /// Best first; the first is what the client asked for.
    renditions: Vec<Arc<Rendition>>,
    /// `session-<id>`, holding one folder per rendition.
    root: PathBuf,
    last_access: Arc<StdMutex<Instant>>,
    /// It doesn't end for being idle before this, see [`Self::hold`].
    held_until: StdMutex<Option<Instant>>,
    frame_rate: Option<f64>,
    slot: Arc<SessionSlot>,
}

impl Session {
    /// The rendition whose init segment the master playlist reads: the top when it's a
    /// copy. Else every rendition answers for the others' sound: a prepared one, whose init
    /// segment is there without an encoder, or the cheapest (last) one.
    fn probe_rendition(&self) -> &Arc<Rendition> {
        if self.top().decision.video == VideoPlan::Copy {
            return self.top();
        }
        self.renditions
            .iter()
            .rev()
            .find(|r| r.prepared)
            .or(self.renditions.last())
            .expect("a session has renditions")
    }

    /// The best rendition (what the client asked for).
    pub fn top(&self) -> &Arc<Rendition> {
        &self.renditions[0]
    }

    pub fn renditions(&self) -> &[Arc<Rendition>] {
        &self.renditions
    }

    pub fn rendition(&self, id: &str) -> Option<&Arc<Rendition>> {
        self.renditions.iter().find(|r| r.id == id)
    }

    /// How the best rendition is made.
    pub fn decision(&self) -> &Decision {
        &self.top().decision
    }

    /// Encoder of the best rendition (`software`, `vaapi`, ...).
    pub fn encoder_name(&self) -> &'static str {
        self.top().encoder_name()
    }

    /// The best rendition's folder.
    pub fn dir(&self) -> &Path {
        self.top().dir()
    }

    /// Nobody has asked for anything for longer than `timeout`, and no paused player holds it.
    fn is_abandoned(&self, timeout: Duration) -> bool {
        self.last_access.lock().expect("not poisoned").elapsed() > timeout
            && self
                .held_until
                .lock()
                .expect("not poisoned")
                .is_none_or(|until| until <= Instant::now())
    }

    /// The player says it is paused: the session doesn't end for being idle within the next
    /// `time`. Each report renews it, so it runs out when the player has gone. Encoders stop
    /// as they do in any session nobody asks for segments.
    pub fn hold(&self, time: Duration) {
        *self.held_until.lock().expect("not poisoned") = Some(Instant::now() + time);
    }

    /// The player goes on after a pause: idle time counts from here, since it plays what it
    /// has buffered before it asks for more.
    pub fn resume(&self) {
        *self.last_access.lock().expect("not poisoned") = Instant::now();
    }

    /// The master playlist, best rendition first. Waits for the best rendition's init
    /// segment, which carries the exact codec strings; renditions not encoded yet get the
    /// codec their encoder will produce, with the same audio.
    pub async fn master_playlist(self: &Arc<Self>) -> Result<String, SessionError> {
        let top = self.top();
        // A copied top needs its own codec string (cheap: no encoding). Re-encoded video's is
        // predictable, so only the audio's is needed, and every rendition has the same audio:
        // read it from the cheapest one rather than wait for a (maybe slow) 4K encode.
        let probe = self.probe_rendition();
        let tracks = probe.tracks().await?;
        let audio: Vec<String> = tracks
            .iter()
            .filter(|t| !t.is_video())
            .filter_map(|t| t.codec.clone())
            .collect();
        let variants: Vec<Variant> = self
            .renditions
            .iter()
            .map(|r| {
                let (width, height) = r.size();
                let codecs = if Arc::ptr_eq(r, top) && top.decision.video == VideoPlan::Copy {
                    mp4::codecs_attribute(&tracks)
                } else {
                    let mut c = vec![ladder::h264_codec(width, height, self.frame_rate)];
                    c.extend(audio.iter().cloned());
                    Some(c.join(","))
                };
                Variant {
                    uri: format!("{}/index.m3u8", r.id),
                    bandwidth: r.bandwidth,
                    resolution: (width > 0 && height > 0).then_some((width, height)),
                    codecs,
                    frame_rate: self.frame_rate,
                }
            })
            .collect();
        Ok(hls::master_playlist(&variants))
    }

    /// The best rendition's media playlist (every rendition has the same one).
    pub fn media_playlist(&self) -> String {
        self.top().media_playlist()
    }

    /// The best rendition's init segment.
    pub async fn init_segment(self: &Arc<Self>) -> Result<PathBuf, SessionError> {
        self.top().init_segment().await
    }

    /// A segment of the best rendition.
    pub async fn segment(self: &Arc<Self>, index: usize) -> Result<PathBuf, SessionError> {
        self.top().segment(index).await
    }

    pub async fn info(&self) -> SessionInfo {
        let mut renditions = Vec::with_capacity(self.renditions.len());
        for r in &self.renditions {
            renditions.push(r.info().await);
        }
        // The rendition the player fetched last, or the best one while it has fetched none.
        let (r, i) = self
            .renditions
            .iter()
            .zip(&renditions)
            .filter(|(r, _)| r.fetched.load(Ordering::Relaxed))
            .min_by_key(|(r, _)| r.idle_for())
            .unwrap_or((self.top(), &renditions[0]));
        SessionInfo {
            id: self.id.clone(),
            user_id: self.user_id,
            item_id: self.item_id,
            file_id: self.file_id,
            mode: r.decision.mode,
            rendition: r.id.clone(),
            encoder: i.encoder.clone(),
            speed: i.speed,
            throttled: r.throttled().await,
            segments_ready: i.segments_ready,
            segment_count: self.plan.len(),
            renditions,
        }
    }

    /// Stops renditions no player is fetching any more, and deletes their old segments. A
    /// transcode slot taken for one goes back if the player plays the copied one instead.
    async fn stop_idle_renditions(&self, after: Duration) {
        for r in &self.renditions {
            r.stop_if_idle(after).await;
        }
        self.slot.give_back_unplayed(after);
    }

    async fn shutdown(&self) {
        self.slot.end();
        for r in &self.renditions {
            r.stop_job().await;
        }
        // Give ffmpeg a moment to exit before its folder goes.
        tokio::time::sleep(Duration::from_millis(300)).await;
        if let Err(e) = tokio::fs::remove_dir_all(&self.root).await
            && e.kind() != std::io::ErrorKind::NotFound
        {
            tracing::warn!(dir = %self.root.display(), "cannot remove session folder: {e}");
        }
    }
}

/// Where the renditions of a ladder put their keyframes: re-encoded ones below a copied one
/// cut where the copy does, unless that is cut at set times itself.
fn keyframes_under(copy_top: bool, plan: &SegmentPlan) -> Keyframes {
    if copy_top && plan.grouped_ms().is_none() {
        Keyframes::Source
    } else {
        Keyframes::Fixed
    }
}

/// Peak bits per second of a rendition, for the master playlist.
fn bandwidth_of(d: &Decision, source_bitrate: Option<u64>) -> u64 {
    match (&d.video, &d.audio) {
        (VideoPlan::Encode { bitrate, .. }, audio) => {
            bitrate
                + match audio {
                    Some(AudioPlan::Encode { bitrate, .. }) => *bitrate,
                    _ => 640_000,
                }
        }
        (VideoPlan::Copy, _) => source_bitrate.unwrap_or(20_000_000) * 6 / 5,
    }
}

/// Copies the burn-in subtitle (and fonts) prepared for one rendition to another.
async fn copy_burn(from: &Path, to: &Path) -> std::io::Result<()> {
    tokio::fs::copy(from.join(BURN_ASS), to.join(BURN_ASS)).await?;
    let fonts = to.join(BURN_FONTS);
    tokio::fs::create_dir_all(&fonts).await?;
    let mut entries = tokio::fs::read_dir(from.join(BURN_FONTS)).await?;
    while let Some(e) = entries.next_entry().await? {
        tokio::fs::copy(e.path(), fonts.join(e.file_name())).await?;
    }
    Ok(())
}

/// Writes the text subtitle to burn in as `burn.ass` (plus the file's embedded fonts) into
/// the rendition folder, where every job of the session reads it.
async fn prepare_burn(
    ffmpeg: &str,
    input: &Path,
    d: &Decision,
    dir: &Path,
) -> Result<(), SessionError> {
    let (source, stream) = match &d.burn {
        Some(Burn::TextStream { index }) => (input, Some(*index)),
        Some(Burn::TextFile { path, .. }) => (path.as_path(), None),
        Some(Burn::Image { .. }) | None => return Ok(()),
    };
    let fonts = dir.join(BURN_FONTS);
    tokio::fs::create_dir_all(&fonts).await?;
    subtitles::convert(
        ffmpeg,
        source,
        stream,
        subtitles::Target::Ass,
        &dir.join(BURN_ASS),
        Duration::from_secs(300),
    )
    .await
    .map_err(|e| SessionError::Failed(e.to_string()))?;
    if stream.is_some() {
        match subtitles::extract_fonts(ffmpeg, input, &fonts).await {
            Ok(n) if n > 0 => tracing::debug!(fonts = n, "using the file's embedded fonts"),
            Ok(_) => {}
            Err(e) => tracing::debug!("cannot extract embedded fonts: {e}"),
        }
    }
    Ok(())
}

struct Inner {
    config: TranscodeConfig,
    encoder: Arc<dyn VideoEncoder>,
    fallback: Option<Arc<dyn VideoEncoder>>,
    sessions: StdMutex<HashMap<String, Arc<Session>>>,
    slots: Arc<Slots>,
    /// Encoding speed by rendition id, measured on this server, kept across sessions.
    speeds: Arc<StdMutex<HashMap<String, f64>>>,
    on_failure: Arc<OnceLock<FailureHook>>,
    /// Folders of the store that were found unusable, so each is logged once.
    unusable: StdMutex<HashSet<PathBuf>>,
    /// The turns of [`TranscodeManager::make`]: [`MAKINGS_AT_ONCE`].
    makings: Semaphore,
    /// The makings in flight, by the folder each one makes.
    making: InFlight<Result<Made, MakeError>>,
}

/// What the renditions of one session share.
struct Common {
    session_id: String,
    /// The timeline every rendition is cut on.
    plan: SegmentPlan,
    copy_top: bool,
    positioned: Option<Arc<[i64]>>,
    position: Arc<AtomicUsize>,
    session_access: Arc<StdMutex<Instant>>,
    slot: Arc<SessionSlot>,
    failure: Arc<FailureReport>,
    config: TranscodeConfig,
}

/// Where a rendition's segments are.
enum Folder {
    /// In the session's folder, where its jobs write them and old ones are deleted.
    Session(PathBuf),
    /// In the store, all of them.
    Store(InStore),
    /// In a folder that becomes the store's once every segment is made.
    Making(PathBuf),
}

/// One rendition of the ladder a playback would be offered, planned before anything starts.
#[derive(Debug, Clone, PartialEq)]
pub struct PlannedRendition {
    /// Its id ([`rendition_id`]), as in the session's URLs.
    pub id: String,
    pub decision: Decision,
    /// How this server makes it ([`prepared::recipe`]): with the id, the name of its folder
    /// in the store ([`prepared::folder_name`]).
    pub recipe: String,
    /// The store holds it, whole.
    pub prepared: bool,
    /// A playback started now gets it. Where conversion is off that takes a copied video or
    /// a prepared rendition; without the first one, the playback is refused.
    pub offered: bool,
}

/// A ladder as [`TranscodeManager::plan`] lays it out.
struct Plans {
    /// The timeline every rendition is cut on.
    plan: SegmentPlan,
    copy_top: bool,
    /// Set where a seek lands between keyframes: the source's keyframes (ms), as far as known.
    positioned: Option<Arc<[i64]>>,
    /// Best first.
    renditions: Vec<(PlannedRendition, Option<InStore>)>,
}

/// A rendition's folder in the store, and the tracks of its init segment.
struct InStore {
    dir: PathBuf,
    tracks: Vec<Track>,
}

/// Whether a rendition of `decision` can be made ahead of time. Not with a text subtitle
/// drawn into it: what the subtitle says isn't part of the rendition's name.
fn can_be_prepared(decision: &Decision) -> bool {
    !matches!(
        decision.burn,
        Some(Burn::TextStream { .. } | Burn::TextFile { .. })
    )
}

/// A making's failure, as its caller is told.
fn failed(error: impl std::fmt::Display) -> MakeError {
    MakeError::Failed(error.to_string())
}

/// A rendition that is being made for the store, in a folder with a temporary name.
struct Making {
    rendition: Arc<Rendition>,
    dir: PathBuf,
    /// It was finished, or given up: there is nothing left to stop.
    over: bool,
}

impl Making {
    /// Asks for every segment in order, which makes them: the first request starts the
    /// encoder, and it runs to the end of the video.
    async fn run(&self) -> Result<(), SessionError> {
        for index in 0..self.rendition.plan.len() {
            self.rendition.segment(index).await?;
        }
        self.rendition.stop_job().await;
        Ok(())
    }

    /// Stops the encoder and deletes what it made.
    async fn give_up(&mut self) {
        self.over = true;
        self.rendition.stop_job().await;
        // Give ffmpeg a moment to exit before its folder goes.
        tokio::time::sleep(Duration::from_millis(300)).await;
        if let Err(e) = tokio::fs::remove_dir_all(&self.dir).await
            && e.kind() != std::io::ErrorKind::NotFound
        {
            tracing::warn!(dir = %self.dir.display(), "cannot remove the folder of a making that failed: {e}");
        }
    }
}

/// A making whose caller stopped waiting for it is given up as well.
impl Drop for Making {
    fn drop(&mut self) {
        if self.over {
            return;
        }
        let mut abandoned = Making {
            rendition: self.rendition.clone(),
            dir: std::mem::take(&mut self.dir),
            over: true,
        };
        if let Ok(runtime) = tokio::runtime::Handle::try_current() {
            runtime.spawn(async move { abandoned.give_up().await });
        }
    }
}

#[derive(Clone)]
pub struct TranscodeManager(Arc<Inner>);

impl TranscodeManager {
    /// Clears leftovers from a previous run and starts the idle-session reaper.
    pub async fn start(
        config: TranscodeConfig,
        encoder: Arc<dyn VideoEncoder>,
    ) -> std::io::Result<Self> {
        Self::start_with_fallback(config, encoder, None).await
    }

    /// Like [`Self::start`]; sessions whose encoder fails before producing anything switch
    /// to `fallback` (e.g. a GPU encoder falling back to software). A fallback of a kind that
    /// is off isn't kept: such a session fails instead.
    pub async fn start_with_fallback(
        config: TranscodeConfig,
        encoder: Arc<dyn VideoEncoder>,
        fallback: Option<Arc<dyn VideoEncoder>>,
    ) -> std::io::Result<Self> {
        tokio::fs::create_dir_all(&config.work_dir).await?;
        let mut entries = tokio::fs::read_dir(&config.work_dir).await?;
        while let Some(entry) = entries.next_entry().await? {
            if entry.file_name().to_string_lossy().starts_with("session-") {
                let _ = tokio::fs::remove_dir_all(entry.path()).await;
            }
        }
        let slots = Slots::new(
            config.max_cpu_transcodes,
            config.max_gpu_transcodes,
            config.max_transcodes_per_user,
        );
        let fallback = fallback.filter(|encoder| !slots.is_off(encoder.kind()));
        let manager = Self(Arc::new(Inner {
            slots,
            config,
            encoder,
            fallback,
            sessions: StdMutex::new(HashMap::new()),
            speeds: Arc::new(StdMutex::new(HashMap::new())),
            on_failure: Arc::new(OnceLock::new()),
            unusable: StdMutex::new(HashSet::new()),
            makings: Semaphore::new(MAKINGS_AT_ONCE),
            making: InFlight::default(),
        }));
        let weak = Arc::downgrade(&manager.0);
        tokio::spawn(async move {
            let mut tick = tokio::time::interval(Duration::from_secs(5));
            loop {
                tick.tick().await;
                let Some(inner) = weak.upgrade() else { break };
                let all: Vec<Arc<Session>> = inner
                    .sessions
                    .lock()
                    .expect("not poisoned")
                    .values()
                    .cloned()
                    .collect();
                let mut idle = Vec::new();
                for s in all {
                    if s.is_abandoned(inner.config.idle_timeout) {
                        idle.push(s.id.clone());
                    } else {
                        s.stop_idle_renditions(inner.config.rendition_idle).await;
                    }
                }
                for id in idle {
                    tracing::info!(session = %id, "ending idle playback session");
                    Self(inner.clone()).stop(&id).await;
                }
            }
        });
        Ok(manager)
    }

    pub fn config(&self) -> &TranscodeConfig {
        &self.0.config
    }

    pub fn encoder_name(&self) -> &'static str {
        self.0.encoder.name()
    }

    /// The kind of encoder this server has may convert nothing (its cap is 0). The other kind
    /// doesn't stand in for it.
    fn conversion_is_off(&self) -> bool {
        self.0.slots.is_off(self.0.encoder.kind())
    }

    /// How many renditions a playback is offered at most where none of them is prepared. With
    /// conversion off nothing goes below a copied video then: every lower quality is
    /// converted. What a playback of one file is offered, with what the store holds of it, is
    /// [`Self::renditions`].
    pub fn renditions_per_playback(&self) -> usize {
        if self.conversion_is_off() {
            1
        } else {
            self.0.config.abr_renditions
        }
    }

    /// Whether a playback of `decision` would be refused because conversion is off: its own
    /// video is converted, and not ahead of time. `top_prepared` says that the store holds
    /// that rendition (the first of [`Self::renditions`]). Takes no slot and changes nothing,
    /// so it can be asked before the playback it would replace ends. The caps hold until a
    /// restart: what this allows, [`Self::create_keyed`] doesn't refuse for that reason
    /// either, as long as the store still holds what it held.
    pub fn check_conversion(
        &self,
        decision: &Decision,
        top_prepared: bool,
    ) -> Result<(), SessionError> {
        if decision.mode == PlayMode::Transcode && !top_prepared && self.conversion_is_off() {
            return Err(SessionError::ConversionOff);
        }
        Ok(())
    }

    /// Lays out the ladder of `spec` and looks each rendition up in the store, under the
    /// folder `key` names. Without a store or a key nothing is looked up, and nothing awaited.
    async fn plan(
        &self,
        spec: &SessionSpec,
        key: Option<&prepared::Key>,
    ) -> Result<Plans, SessionError> {
        let config = &self.0.config;
        let copy_top = spec.decision.video == VideoPlan::Copy;
        let plan = match (&spec.decision.video, &spec.keyframes_ms) {
            (VideoPlan::Copy, Some(kf)) => SegmentPlan::from_keyframes(kf, spec.duration_ms),
            (VideoPlan::Copy, None) => None,
            (VideoPlan::Encode { .. }, keyframes) => {
                let (duration_ms, last) = (spec.duration_ms, spec.last_frame_ms);
                let segment_ms = i64::from(config.segment_secs) * 1000;
                let by_keyframes = (keyframes.as_deref())
                    .filter(|_| last.is_none())
                    .and_then(|kf| SegmentPlan::fixed_by_keyframes(duration_ms, segment_ms, kf));
                Some(
                    by_keyframes
                        .unwrap_or_else(|| SegmentPlan::fixed(duration_ms, segment_ms, last)),
                )
            }
        }
        .ok_or_else(|| SessionError::Failed("no keyframe index for stream copy".into()))?;
        let decisions = ladder::ladder(
            &spec.decision,
            &LadderSource {
                width: spec.source_width,
                height: spec.source_height,
                hdr: spec.source_hdr,
                bitrate: spec.source_bitrate,
                h264: spec.source_codec.eq_ignore_ascii_case("h264"),
                codec_switch: spec.codec_switch,
            },
            config.abr_renditions,
        );
        let positioned: Option<Arc<[i64]>> = spec
            .seeks_by_position
            .then(|| spec.keyframes_ms.as_deref().unwrap_or_default().into());
        let store = config.prepared_dir.as_deref().zip(key);
        let conversion_off = self.conversion_is_off();
        let mut renditions = Vec::with_capacity(decisions.len());
        for decision in decisions {
            let id = rendition_id(&decision);
            // The folder is one no job writes to: the recipe doesn't say where that is.
            let out_dir = Path::new("dir");
            let args = JobSource {
                input: &spec.input,
                decision: &decision,
                plan: &plan,
                keyframes: keyframes_under(copy_top, &plan),
                positioned: positioned.as_deref(),
                segment_secs: config.segment_secs,
                source_width: spec.source_width,
                source_height: spec.source_height,
                source_codec: &spec.source_codec,
                source_bit_depth: spec.source_bit_depth,
                source_audio_codec: spec.source_audio_codec.as_deref(),
                frame_rate: spec.frame_rate,
            }
            .args(self.0.encoder.as_ref(), 0, 0, out_dir);
            let recipe = prepared::recipe(&args, &spec.input, out_dir, &plan);
            let in_store = match store {
                Some((store, key)) if can_be_prepared(&decision) => {
                    let dir =
                        prepared::key_dir(store, key).join(prepared::folder_name(&id, &recipe));
                    match prepared::stored(&dir, &id, &recipe, plan.len()).await {
                        Stored::Complete(tracks) => Some(InStore { dir, tracks }),
                        Stored::Absent => None,
                        Stored::Unusable(why) => {
                            self.note_unusable(dir, &why);
                            None
                        }
                    }
                }
                _ => None,
            };
            let converted = decision.video != VideoPlan::Copy;
            renditions.push((
                PlannedRendition {
                    id,
                    decision,
                    recipe,
                    prepared: in_store.is_some(),
                    offered: in_store.is_some() || !(converted && conversion_off),
                },
                in_store,
            ));
        }
        // Nothing is offered below a top that isn't.
        if renditions.first().is_some_and(|(top, _)| !top.offered) {
            for (rendition, _) in &mut renditions {
                rendition.offered = false;
            }
        }
        Ok(Plans {
            plan,
            copy_top,
            positioned,
            renditions,
        })
    }

    /// Logs, once per folder, that the store holds something under a rendition's name that
    /// can't be served. The rendition is then made while it plays, or left out.
    fn note_unusable(&self, dir: PathBuf, why: &str) {
        let shown = dir.display().to_string();
        if self.0.unusable.lock().expect("not poisoned").insert(dir) {
            tracing::warn!(folder = %shown, "ignoring a prepared rendition: {why}");
        }
    }

    /// The renditions a playback of `spec` would be offered, best first, and what the store
    /// holds of them under `key`: nothing, without a key or a store. Starts nothing and takes
    /// no slot. The first one is the playback's own: where it isn't `offered`,
    /// [`Self::create_keyed`] refuses the playback.
    pub async fn renditions(
        &self,
        spec: &SessionSpec,
        key: Option<&prepared::Key>,
    ) -> Result<Vec<PlannedRendition>, SessionError> {
        let plans = self.plan(spec, key).await?;
        Ok(plans.renditions.into_iter().map(|(r, _)| r).collect())
    }

    /// Sets what is told when a playback's conversion fails for good: its encoder failed
    /// (after any fallback), or it couldn't start. Once per session; set once.
    pub fn on_failure(&self, hook: FailureHook) {
        if self.0.on_failure.set(hook).is_err() {
            tracing::warn!("the transcode failure hook was already set");
        }
    }

    /// Starts a session with its ladder of renditions, and the best rendition's first job at
    /// `spec.start_ms`. Lower renditions start when a player asks for them. With conversion
    /// off, a copied video is the only rendition and a converted one is refused.
    pub async fn create(&self, spec: SessionSpec) -> Result<Arc<Session>, SessionError> {
        self.create_keyed(spec, None).await
    }

    /// [`Self::create`] for the file `key` names in the store of prepared renditions. A
    /// rendition found there is served from its folder: no job starts for it, and a session
    /// whose own rendition is there takes no slot. With conversion off, the prepared
    /// renditions are offered beside a copied video, and a converted one that is prepared
    /// plays.
    pub async fn create_keyed(
        &self,
        spec: SessionSpec,
        key: Option<&prepared::Key>,
    ) -> Result<Arc<Session>, SessionError> {
        let config = &self.0.config;
        let Plans {
            plan,
            copy_top,
            positioned,
            renditions: planned,
        } = self.plan(&spec, key).await?;
        // The playback's own rendition would be converted now, which is off.
        if planned.first().is_none_or(|(top, _)| !top.offered) {
            return Err(SessionError::ConversionOff);
        }
        let top_prepared = planned.first().is_some_and(|(top, _)| top.prepared);

        // Taken in one step, after the look at the store that says whether it is needed: two
        // requests can't both get the last slot. Dropped (given back) with the session, or
        // right here if setting it up fails. Its kind is the encoder's the session starts
        // with.
        let slot = if spec.decision.mode == PlayMode::Transcode && !top_prepared {
            SessionSlot::reserve(&self.0.slots, spec.user_id, self.0.encoder.kind())?
        } else {
            SessionSlot::on_demand(&self.0.slots, spec.user_id)
        };

        let id = new_id();
        let failure = Arc::new(FailureReport {
            session_id: id.clone(),
            user_id: spec.user_id,
            item_id: spec.item_id,
            hook: self.0.on_failure.clone(),
            reported: AtomicBool::new(false),
        });
        // Absolute: jobs run with the rendition folder as their working directory.
        let root = std::path::absolute(&config.work_dir)?.join(format!("session-{id}"));
        let common = Common {
            session_id: id.clone(),
            position: Arc::new(AtomicUsize::new(plan.index_at(spec.start_ms.max(0)))),
            plan,
            copy_top,
            positioned,
            session_access: Arc::new(StdMutex::new(Instant::now())),
            slot,
            failure,
            config: config.clone(),
        };
        let offered = planned
            .into_iter()
            .filter(|(rendition, _)| rendition.offered);
        let mut renditions: Vec<Arc<Rendition>> = Vec::new();
        for (i, (rendition, in_store)) in offered.enumerate() {
            let PlannedRendition {
                id: rid, decision, ..
            } = rendition;
            let folder = match in_store {
                Some(in_store) => Folder::Store(in_store),
                None => {
                    let dir = root.join(&rid);
                    if let Err(e) = tokio::fs::create_dir_all(&dir).await {
                        let _ = tokio::fs::remove_dir_all(&root).await;
                        return Err(e.into());
                    }
                    let burn = if i == 0 {
                        prepare_burn(&config.ffmpeg_path, &spec.input, &decision, &dir).await
                    } else if !can_be_prepared(&decision) {
                        // A text subtitle: no rendition of this ladder is prepared, so the
                        // first one's folder is the session's, where its subtitle was written.
                        copy_burn(
                            renditions
                                .first()
                                .map(|r: &Arc<Rendition>| r.dir())
                                .unwrap_or(&dir),
                            &dir,
                        )
                        .await
                        .map_err(SessionError::from)
                    } else {
                        Ok(())
                    };
                    if let Err(e) = burn {
                        common.failure.report(&e.to_string());
                        let _ = tokio::fs::remove_dir_all(&root).await;
                        return Err(e);
                    }
                    Folder::Session(dir)
                }
            };
            renditions.push(self.rendition(&spec, &common, rid, decision, folder));
        }
        let Common {
            plan,
            session_access,
            slot,
            failure,
            ..
        } = common;
        let session = Arc::new(Session {
            id: id.clone(),
            user_id: spec.user_id,
            item_id: spec.item_id,
            file_id: spec.file_id,
            plan,
            renditions,
            root,
            last_access: session_access,
            held_until: StdMutex::new(None),
            frame_rate: spec.frame_rate,
            slot,
        });
        // Start what the master playlist waits for (and what players start on), unless that
        // is in the store.
        let started = {
            let first = session.probe_rendition();
            if first.prepared {
                Ok(())
            } else {
                let mut st = first.state.lock().await;
                let at = st.requested;
                first.start_job(&mut st, at)
            }
        };
        if let Err(e) = started {
            failure.report(&e.to_string());
            // The session never ran, so nothing else removes its folder.
            let _ = tokio::fs::remove_dir_all(&session.root).await;
            return Err(e);
        }
        self.0
            .sessions
            .lock()
            .expect("not poisoned")
            .insert(id, session.clone());
        tracing::info!(
            session = %session.id,
            item = session.item_id,
            mode = ?session.decision().mode,
            renditions = ?session.renditions.iter().map(|r| r.id.as_str()).collect::<Vec<_>>(),
            prepared = ?session.renditions.iter().filter(|r| r.prepared).map(|r| r.id.as_str()).collect::<Vec<_>>(),
            "playback session started"
        );
        Ok(session)
    }

    /// One rendition of a session of `spec`, with its segments in `folder`.
    fn rendition(
        &self,
        spec: &SessionSpec,
        common: &Common,
        id: String,
        decision: Decision,
        folder: Folder,
    ) -> Arc<Rendition> {
        let mut state = State {
            requested: common.position.load(Ordering::Relaxed),
            ..State::default()
        };
        let (dir, prepared, keep_all) = match folder {
            Folder::Session(dir) => (dir, false, false),
            // The store's folder, as it is: every segment is ready.
            Folder::Store(InStore { dir, tracks }) => {
                state.ready = (0..common.plan.len()).collect();
                state.tracks = Some(tracks);
                (dir, true, false)
            }
            Folder::Making(dir) => (dir, false, true),
        };
        Arc::new(Rendition {
            session_id: common.session_id.clone(),
            id,
            bandwidth: bandwidth_of(&decision, spec.source_bitrate),
            decision,
            plan: common.plan.clone(),
            keyframes: keyframes_under(common.copy_top, &common.plan),
            position: common.position.clone(),
            session_access: common.session_access.clone(),
            speeds: self.0.speeds.clone(),
            input: spec.input.clone(),
            positioned: common.positioned.clone(),
            dir,
            prepared,
            keep_all,
            config: common.config.clone(),
            encoder: StdMutex::new(self.0.encoder.clone()),
            fallback: self.0.fallback.clone(),
            source_width: spec.source_width,
            source_height: spec.source_height,
            source_codec: spec.source_codec.clone(),
            source_bit_depth: spec.source_bit_depth,
            source_audio_codec: spec.source_audio_codec.clone(),
            frame_rate: spec.frame_rate,
            state: Mutex::new(state),
            files: Mutex::new(()),
            changed: Notify::new(),
            // Lower renditions count as idle until a player asks for them.
            last_access: Arc::new(StdMutex::new(Instant::now())),
            fetched: AtomicBool::new(false),
            slot: common.slot.clone(),
            stderr: Arc::new(StdMutex::new(VecDeque::new())),
            failure: common.failure.clone(),
        })
    }

    /// The facts the store holds of the file `key` names ([`prepared::Source`]): what its
    /// renditions there were cut by. `None` without a store, or where it has none.
    pub async fn prepared_source(&self, key: &prepared::Key) -> Option<prepared::Source> {
        prepared::read_source(self.0.config.prepared_dir.as_deref()?, key).await
    }

    /// Makes one rendition of `spec`'s ladder (an id of [`Self::renditions`]) from its first
    /// segment to its last, and puts it into the store under `key`, where playbacks of the
    /// same file find it from then on. Stores the file's facts beside it
    /// ([`Self::prepared_source`]).
    ///
    /// It is made as a playback's rendition is: by this server's encoder, in a session that
    /// is asked for every segment in order, but whose encoder isn't held back and whose
    /// segments aren't deleted. Where that encoder fails the making fails: a playback's
    /// fallback to another encoder would put its output under this one's name. The folder
    /// gets its name only when every segment is in it; a making that fails or is given up
    /// leaves none.
    ///
    /// This isn't a playback, and takes none of the slots playbacks convert in: it works
    /// where their caps are 0. One rendition is made at a time on a server, and calls for a
    /// rendition that is being made wait for that making. Nothing is written to the work
    /// folder.
    pub async fn make(
        &self,
        spec: &SessionSpec,
        key: &prepared::Key,
        rendition: &str,
    ) -> Result<Made, MakeError> {
        let store = self.0.config.prepared_dir.as_deref();
        // Absolute: the job that makes it runs with the rendition's folder as its working
        // directory.
        let store = std::path::absolute(store.ok_or(MakeError::NoStore)?).map_err(failed)?;
        let store = store.as_path();
        let plans = self.plan(spec, Some(key)).await.map_err(failed)?;
        let Some(index) = plans.renditions.iter().position(|(r, _)| r.id == rendition) else {
            return Err(MakeError::NoSuchRendition(rendition.to_owned()));
        };
        let (planned, in_store) = &plans.renditions[index];
        if !can_be_prepared(&planned.decision) {
            return Err(MakeError::NotPreparable(planned.id.clone()));
        }
        let facts = prepared::Source {
            duration_ms: spec.duration_ms,
            last_frame_ms: spec.last_frame_ms,
        };
        prepared::write_source(store, key, facts)
            .await
            .map_err(failed)?;
        let name = prepared::folder_name(&planned.id, &planned.recipe);
        let folder = prepared::key_dir(store, key).join(&name);
        if in_store.is_some() {
            return Ok(Made {
                folder,
                was_there: true,
            });
        }
        let make = async {
            let _turn = self.0.makings.acquire().await.map_err(failed)?;
            let manifest = prepared::Manifest {
                rendition: planned.id.clone(),
                recipe: planned.recipe.clone(),
                segments: plans.plan.len(),
            };
            // Made by another server since this one looked.
            let there = prepared::stored(&folder, &planned.id, &planned.recipe, manifest.segments);
            if let Stored::Complete(_) = there.await {
                return Ok(Made {
                    folder: folder.clone(),
                    was_there: true,
                });
            }
            let temporary = prepared::temporary_dir(store, key, &name)
                .await
                .map_err(failed)?;
            let mut making = Making {
                rendition: self.making_rendition(spec, &plans, index, temporary.clone()),
                dir: temporary,
                over: false,
            };
            let made = making.run().await;
            let finished = match made {
                Ok(()) => prepared::finish(&making.dir, &folder, &manifest)
                    .await
                    .map_err(failed),
                Err(e) => Err(failed(e)),
            };
            if finished.is_err() {
                making.give_up().await;
            }
            making.over = true;
            finished.map(|()| Made {
                folder: folder.clone(),
                was_there: false,
            })
        };
        self.0.making.run(&folder, make, Clone::clone).await
    }

    /// The rendition `index` of `plans` as the session that makes it for the store has it:
    /// alone, with its segments in `dir`, and a slot of its own.
    fn making_rendition(
        &self,
        spec: &SessionSpec,
        plans: &Plans,
        index: usize,
        dir: PathBuf,
    ) -> Arc<Rendition> {
        let session_id = new_id();
        let common = Common {
            session_id: session_id.clone(),
            plan: plans.plan.clone(),
            copy_top: plans.copy_top,
            positioned: plans.positioned.clone(),
            position: Arc::new(AtomicUsize::new(0)),
            session_access: Arc::new(StdMutex::new(Instant::now())),
            // One of each kind, whatever the server's playbacks may convert.
            slot: SessionSlot::on_demand(&Slots::new(1, 1, 0), spec.user_id),
            // Nobody plays it: the failure is the making's answer.
            failure: Arc::new(FailureReport {
                session_id,
                user_id: spec.user_id,
                item_id: spec.item_id,
                hook: Arc::new(OnceLock::new()),
                reported: AtomicBool::new(false),
            }),
            config: TranscodeConfig {
                segment_wait: MAKING_SEGMENT_WAIT,
                ..self.0.config.clone()
            },
        };
        let (planned, _) = &plans.renditions[index];
        let (id, decision) = (planned.id.clone(), planned.decision.clone());
        self.rendition(spec, &common, id, decision, Folder::Making(dir))
    }

    pub fn get(&self, id: &str) -> Option<Arc<Session>> {
        self.0
            .sessions
            .lock()
            .expect("not poisoned")
            .get(id)
            .cloned()
    }

    pub async fn list(&self) -> Vec<SessionInfo> {
        let sessions: Vec<Arc<Session>> = self
            .0
            .sessions
            .lock()
            .expect("not poisoned")
            .values()
            .cloned()
            .collect();
        let mut out = Vec::with_capacity(sessions.len());
        for s in sessions {
            out.push(s.info().await);
        }
        out
    }

    pub async fn stop(&self, id: &str) -> bool {
        let session = self.0.sessions.lock().expect("not poisoned").remove(id);
        match session {
            Some(s) => {
                s.shutdown().await;
                true
            }
            None => false,
        }
    }

    /// Ends `user_id`'s session `id` without waiting: its transcode slot is free when this
    /// returns, and its encoders and files are cleaned up in the background. `false` if
    /// there's no such session of that user.
    pub fn end(&self, id: &str, user_id: i64) -> bool {
        let session = {
            let mut sessions = self.0.sessions.lock().expect("not poisoned");
            match sessions.get(id) {
                Some(s) if s.user_id == user_id => sessions.remove(id),
                _ => None,
            }
        };
        let Some(session) = session else {
            return false;
        };
        session.slot.end();
        tokio::spawn(async move { session.shutdown().await });
        true
    }

    pub async fn stop_all(&self) {
        let ids: Vec<String> = self
            .0
            .sessions
            .lock()
            .expect("not poisoned")
            .keys()
            .cloned()
            .collect();
        for id in ids {
            self.stop(&id).await;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn slow_needs_time_and_no_throttling() {
        let ten = Duration::from_secs(10);
        assert!(is_slow(Some(0.8), ten, false));
        // Too early to judge, unknown speed, keeping up, or ever ahead of the player.
        assert!(!is_slow(Some(0.8), Duration::from_secs(3), false));
        assert!(!is_slow(None, ten, false));
        assert!(!is_slow(Some(1.2), ten, false));
        assert!(!is_slow(Some(0.8), ten, true));
    }

    #[test]
    fn an_encoder_far_ahead_is_paused() {
        let limit = 90_000;
        assert_eq!(pause_change(false, 90_000, limit), None);
        assert_eq!(pause_change(false, 90_001, limit), Some(true));
        assert_eq!(pause_change(true, 90_001, limit), None);
        assert_eq!(pause_change(true, 45_000, limit), None);
        assert_eq!(pause_change(true, 44_999, limit), Some(false));
    }

    /// What is left of `ready` with 180 s kept behind the position and 90 s ahead of it.
    fn kept(
        plan: &SegmentPlan,
        position_ms: i64,
        frontier: Option<usize>,
        ready: impl IntoIterator<Item = usize>,
    ) -> Vec<usize> {
        let mut ready: BTreeSet<usize> = ready.into_iter().collect();
        let (behind, ahead) = (Duration::from_secs(180), Duration::from_secs(90));
        for i in outside_kept_range(plan, position_ms, behind, ahead, frontier, &ready) {
            assert!(ready.remove(&i), "{i} wasn't ready");
        }
        ready.into_iter().collect()
    }

    fn range(r: std::ops::RangeInclusive<usize>) -> Vec<usize> {
        r.collect()
    }

    /// Ten minutes in 6 s segments: 0 to 99.
    fn ten_minutes() -> SegmentPlan {
        SegmentPlan::fixed(600_000, 6_000, None)
    }

    #[test]
    fn segments_overlapping_the_range_are_kept() {
        let plan = ten_minutes();
        // At 300 s: from 120 s (segment 20) to 390 s (segment 65 starts there).
        assert_eq!(kept(&plan, 300_000, None, 0..100), range(20..=65));
        // Mid-segment bounds keep the segments they fall in.
        assert_eq!(kept(&plan, 303_000, None, 0..100), range(20..=65));
        // Only what is ready is named.
        assert_eq!(kept(&plan, 300_000, None, [3, 19, 20, 50, 66]), [20, 50]);
    }

    #[test]
    fn the_range_reaches_to_the_running_jobs_frontier() {
        let plan = ten_minutes();
        assert_eq!(kept(&plan, 300_000, Some(80), 0..80), range(20..=79));
        // A frontier short of the throttle distance doesn't shrink it.
        assert_eq!(kept(&plan, 300_000, Some(52), 0..100), range(20..=65));
    }

    #[test]
    fn the_range_at_the_start_and_the_end() {
        let plan = ten_minutes();
        assert_eq!(kept(&plan, 0, None, 0..100), range(0..=15));
        assert_eq!(kept(&plan, 180_000, None, 0..40), range(0..=39));
        assert_eq!(kept(&plan, 186_000, None, 0..40), range(1..=39));
        // The last segment, with the job done (its frontier is past the end).
        assert_eq!(kept(&plan, 594_000, None, 0..100), range(69..=99));
        assert_eq!(kept(&plan, 594_000, Some(100), 0..100), range(69..=99));
    }

    #[test]
    fn a_seek_moves_the_range() {
        let plan = ten_minutes();
        // Back within what is kept, the job still running ahead: nothing goes.
        assert_eq!(kept(&plan, 180_000, Some(65), 20..65), range(20..=64));
        // Back out of it, with a new job there: the old place goes.
        assert_eq!(kept(&plan, 30_000, Some(6), [5, 20, 21, 64]), [5, 20]);
        // Far forward: everything before goes.
        assert_eq!(kept(&plan, 576_000, Some(97), (20..65).chain([96])), [96]);
    }

    #[test]
    fn the_segment_asked_for_is_always_kept() {
        let plan = ten_minutes();
        let ready = BTreeSet::from([49, 50, 51]);
        let zero = Duration::ZERO;
        assert_eq!(
            outside_kept_range(&plan, 300_000, zero, zero, None, &ready),
            [49, 51]
        );
    }

    /// One position means different indexes under different plans.
    #[test]
    fn each_plan_is_read_by_its_own_times() {
        let fixed = ten_minutes();
        // Keyframes 10 s apart, then one 200 s segment, then 10 s apart again.
        let keyframes: Vec<i64> = (0..=20).chain(40..60).map(|i| i * 10_000).collect();
        let copied = SegmentPlan::from_keyframes(&keyframes, 600_000).unwrap();
        assert_eq!(copied.len(), 41);
        assert_eq!((copied.start_ms(20), copied.end_ms(20)), (200_000, 400_000));
        // At 500 s: from 320 s to 590 s.
        assert_eq!(kept(&fixed, 500_000, None, 0..100), range(53..=98));
        // The long segment began far earlier but reaches into the range.
        assert_eq!(kept(&copied, 500_000, None, 0..41), range(20..=40));
        assert_eq!(kept(&copied, 590_000, None, 0..41), range(22..=40));
    }

    fn job(start_index: usize, produced: Option<usize>) -> Job {
        Job {
            id: 0,
            start_index,
            pid: None,
            kill: None,
            produced,
            seen: HashSet::new(),
            paused: false,
            ever_paused: false,
            exited: false,
            retrying: false,
            started: Instant::now(),
            encoder: None,
        }
    }

    #[test]
    fn reading_starts_before_the_last_keyframe() {
        let keyframes = [23, 2023, 4023];
        assert_eq!(preroll_ms(&keyframes, 3000), 1177);
        assert_eq!(preroll_ms(&keyframes, 4023), 200);
        assert_eq!(preroll_ms(&keyframes, 9000), 5177);
        // Never before the start of the file.
        assert_eq!(preroll_ms(&keyframes, 100), 100);
        assert_eq!(preroll_ms(&keyframes, 10), 10);
        // Keyframes that aren't known.
        assert_eq!(preroll_ms(&[], 30_000), 10_000);
        assert_eq!(preroll_ms(&[], 6_000), 6_000);
        assert_eq!(preroll_ms(&[], 0), 0);
    }

    #[test]
    fn a_copy_that_cannot_seek_to_a_keyframe_starts_a_segment_early() {
        let plan = SegmentPlan::from_keyframes(&[23, 2023, 4023], 6_000).unwrap();
        assert_eq!(lead_in_ms(&plan, 2), 2_200);
        // Never before the start of the file.
        assert_eq!(lead_in_ms(&plan, 1), 2_023);
        assert_eq!(lead_in_ms(&plan, 0), 0);
        // Every frame a keyframe: at the start of the segment before, to the frame.
        let every_frame: Vec<i64> = (0..200).map(|i| i * 40).collect();
        let plan = SegmentPlan::from_keyframes(&every_frame, 8_000).unwrap();
        assert_eq!(lead_in_ms(&plan, 2), 2_000);
    }

    #[test]
    fn failures_are_retried_twice_a_minute() {
        let start = Instant::now();
        let at = |secs| start + Duration::from_secs(secs);
        let mut failures = Failures::default();
        assert_eq!(failures.retry_after(at(0)), Some(RETRY_AFTER[0]));
        assert_eq!(failures.retry_after(at(10)), Some(RETRY_AFTER[1]));
        assert_eq!(failures.retry_after(at(59)), None);
        // The first is a minute old: one more try.
        assert_eq!(failures.retry_after(at(61)), Some(RETRY_AFTER[1]));
        assert_eq!(failures.retry_after(at(200)), Some(RETRY_AFTER[0]));
    }

    #[test]
    fn a_job_reaches_only_what_it_will_still_write() {
        let plan = ten_minutes();
        let running = job(10, Some(39));
        assert!(running.will_reach(&plan, 40), "the next one");
        assert!(running.will_reach(&plan, 45), "30 s on");
        assert!(!running.will_reach(&plan, 46), "too far on");
        assert!(!running.will_reach(&plan, 39), "written, and deleted since");
        assert!(!running.will_reach(&plan, 10), "its own first one, deleted");
        assert!(!running.will_reach(&plan, 9), "before its start");

        let starting = job(10, None);
        assert!(starting.will_reach(&plan, 10));
        assert!(!starting.will_reach(&plan, 9));
        // Matroska seeks can land early: the frontier is then behind the job's start.
        assert!(!job(10, Some(7)).will_reach(&plan, 9));

        let exited = Job {
            exited: true,
            ..job(10, Some(39))
        };
        assert!(!exited.will_reach(&plan, 40));
    }

    /// A ten-minute video that is converted to 720p: 100 segments.
    fn ten_minute_spec() -> SessionSpec {
        SessionSpec {
            user_id: 1,
            item_id: 1,
            file_id: 1,
            input: "/nonexistent/input.mkv".into(),
            decision: Decision {
                mode: PlayMode::Transcode,
                reasons: vec![],
                video_index: 0,
                video: VideoPlan::Encode {
                    codec: "h264".into(),
                    width: 1280,
                    height: 720,
                    bitrate: 4_000_000,
                    tonemap: false,
                },
                audio_index: None,
                audio: None,
                burn: None,
                subtitle_offset_ms: 0,
            },
            start_ms: 0,
            duration_ms: 600_000,
            last_frame_ms: None,
            keyframes_ms: None,
            seeks_by_position: false,
            source_width: 1280,
            source_height: 720,
            source_codec: "h264".into(),
            source_bit_depth: 8,
            source_audio_codec: None,
            frame_rate: Some(24.0),
            source_bitrate: None,
            source_hdr: false,
            codec_switch: true,
        }
    }

    /// The one rendition of a ten-minute session whose ffmpeg writes nothing.
    async fn idle_rendition(work: &Path) -> (TranscodeManager, Arc<Rendition>) {
        let m = TranscodeManager::start(
            TranscodeConfig {
                ffmpeg_path: concat!(env!("CARGO_MANIFEST_DIR"), "/tests/fixtures/idle-ffmpeg.sh")
                    .into(),
                work_dir: work.to_path_buf(),
                keep_behind: Duration::from_secs(12),
                throttle_ahead: Duration::from_secs(12),
                abr_renditions: 1,
                ..Default::default()
            },
            Arc::new(crate::command::Software {
                preset: "ultrafast".into(),
            }),
        )
        .await
        .unwrap();
        let session = m.create(ten_minute_spec()).await.unwrap();
        let r = session.top().clone();
        (m, r)
    }

    /// A job's arguments say where it starts and where it writes, and building them starts
    /// nothing.
    #[tokio::test]
    async fn a_jobs_arguments_are_built_without_a_process() {
        let work = tempfile::tempdir().unwrap();
        let (m, r) = idle_rendition(work.path()).await;
        r.stop_job().await;
        let encoder = r.encoder();
        let out = Path::new("/elsewhere");
        let args = r.job_source().args(encoder.as_ref(), 7, 5, out);
        let after = |flag: &str| {
            let at = args.iter().position(|a| a == flag).unwrap();
            args[at + 1].as_str()
        };
        assert_eq!(after("-i"), "/nonexistent/input.mkv");
        assert_eq!(after("-ss"), "30.000", "segment 5 of 6 s segments");
        assert_eq!(after("-start_number"), "5");
        assert_eq!(after("-hls_fmp4_init_filename"), "job7-init.mp4");
        assert_eq!(args.last().map(PathBuf::from), Some(out.join("job7.m3u8")));
        assert!(r.state.lock().await.job.is_none(), "nothing was started");
        m.stop_all().await;
    }

    /// A job held far ahead of the player proves an older slow measurement wrong.
    #[tokio::test]
    async fn a_throttled_job_clears_a_slow_measurement() {
        let work = tempfile::tempdir().unwrap();
        let (m, r) = idle_rendition(work.path()).await;
        r.state.lock().await.job = None;
        r.speeds.lock().unwrap().insert(r.id.clone(), 0.6);
        assert!(r.info().await.slow, "flagged by the measurement alone");
        {
            let mut st = r.state.lock().await;
            st.job = Some(job(0, Some(40)));
            r.throttle(&mut st);
            assert!(st.job.as_ref().unwrap().paused);
            st.job = None;
        }
        assert!(!r.info().await.slow);
        m.stop_all().await;
    }

    /// The last figure of a job that has ended doesn't count as a measurement.
    #[tokio::test]
    async fn an_ended_jobs_last_speed_flags_nothing() {
        let work = tempfile::tempdir().unwrap();
        let (m, r) = idle_rendition(work.path()).await;
        {
            let mut st = r.state.lock().await;
            st.job = None;
            st.speed = Some(0.1);
        }
        let info = r.info().await;
        assert_eq!((info.speed, info.slow), (Some(0.1), false));
        m.stop_all().await;
    }

    /// `prune` on a session whose ffmpeg writes nothing; the test puts the files there.
    #[tokio::test]
    async fn pruning_deletes_files_and_retries_the_ones_it_cannot() {
        let work = tempfile::tempdir().unwrap();
        let (m, r) = idle_rendition(work.path()).await;
        for i in 0..30 {
            std::fs::write(r.segment_path(i), b"x").unwrap();
        }
        std::fs::write(r.dir().join("init.mp4"), b"x").unwrap();
        // One that is gone already, and one that can't be deleted: a folder with its name.
        std::fs::remove_file(r.segment_path(4)).unwrap();
        std::fs::remove_file(r.segment_path(5)).unwrap();
        std::fs::create_dir(r.segment_path(5)).unwrap();
        r.state.lock().await.ready = (0..30).collect();
        r.position.store(20, Ordering::Relaxed);
        let ready = async || {
            r.state
                .lock()
                .await
                .ready
                .iter()
                .copied()
                .collect::<Vec<_>>()
        };

        // A request that isn't the latest leaves the range alone.
        r.prune(Some(3)).await;
        assert_eq!(ready().await.len(), 30);

        r.prune(Some(20)).await;
        assert_eq!(ready().await, [5, 18, 19, 20, 21, 22]);
        let on_disk: Vec<usize> = (0..30).filter(|&i| r.segment_path(i).exists()).collect();
        assert_eq!(on_disk, ready().await, "what is ready is what is on disk");
        assert!(r.dir().join("init.mp4").exists());

        // The next pass deletes what the last one couldn't.
        std::fs::remove_dir(r.segment_path(5)).unwrap();
        std::fs::write(r.segment_path(5), b"x").unwrap();
        r.prune(None).await;
        assert_eq!(ready().await, [18, 19, 20, 21, 22]);
        assert!(!r.segment_path(5).exists());

        // What a job wrote up to its frontier stays, also after the job has finished.
        for i in 23..30 {
            std::fs::write(r.segment_path(i), b"x").unwrap();
        }
        {
            let mut st = r.state.lock().await;
            st.ready = (18..30).collect();
            st.job = Some(Job {
                exited: true,
                ..job(18, Some(29))
            });
        }
        r.prune(None).await;
        assert_eq!(ready().await, (18..30).collect::<Vec<_>>());
        m.stop_all().await;
    }

    /// A quality nobody asked for in a while is left with what a player at the position would
    /// ask for next: its encoder is stopped, and what that made further ahead goes with what
    /// the playback left behind. What an encoder that was through the video made ahead stays.
    #[tokio::test]
    async fn an_idle_quality_keeps_what_is_near_the_position() {
        let work = tempfile::tempdir().unwrap();
        let (m, r) = idle_rendition(work.path()).await;
        for i in 0..30 {
            std::fs::write(r.segment_path(i), b"x").unwrap();
        }
        r.position.store(20, Ordering::Relaxed);
        let on_disk =
            || -> Vec<usize> { (0..30).filter(|&i| r.segment_path(i).exists()).collect() };
        // Not the id of the job the session started, whose end is still to be noted.
        let far_ahead = |exited| Job {
            id: 7,
            exited,
            ..job(0, Some(29))
        };

        {
            let mut st = r.state.lock().await;
            st.ready = (0..30).collect();
            st.job = Some(far_ahead(true));
        }
        r.stop_if_idle(Duration::ZERO).await;
        assert_eq!(on_disk(), (18..30).collect::<Vec<_>>(), "through the video");

        r.state.lock().await.job = Some(far_ahead(false));
        r.stop_if_idle(Duration::ZERO).await;
        assert!(r.state.lock().await.job.is_none(), "the encoder is stopped");
        assert_eq!(on_disk(), [18, 19, 20, 21, 22], "stopped on its way");
        m.stop_all().await;
    }

    /// A server that can't start an encoder, with a store that holds the one rendition of
    /// [`ten_minute_spec`] under the key returned, in a folder that lists `listed` segments.
    async fn with_a_store(
        root: &Path,
        listed: usize,
    ) -> (TranscodeManager, prepared::Key, PathBuf) {
        let store = root.join("store");
        let config = TranscodeConfig {
            ffmpeg_path: "/nonexistent/ffmpeg".into(),
            work_dir: root.join("work"),
            prepared_dir: Some(store.clone()),
            keep_behind: Duration::from_secs(12),
            throttle_ahead: Duration::from_secs(12),
            abr_renditions: 1,
            ..Default::default()
        };
        let software = crate::command::Software {
            preset: "ultrafast".into(),
        };
        let m = TranscodeManager::start(config, Arc::new(software))
            .await
            .unwrap();
        let key = prepared::Key::new("input.mkv.1").unwrap();
        let planned = m.renditions(&ten_minute_spec(), Some(&key)).await.unwrap();
        let name = prepared::folder_name(&planned[0].id, &planned[0].recipe);
        let dir = prepared::key_dir(&store, &key).join(name);
        crate::store_fixture::put(&dir, &planned[0].id, &planned[0].recipe, 100, listed);
        (m, key, dir)
    }

    /// Whatever asks: no job starts for a prepared rendition, and nothing in its folder is
    /// deleted.
    #[tokio::test]
    async fn a_prepared_rendition_has_no_job_and_keeps_every_segment() {
        let root = tempfile::tempdir().unwrap();
        let (m, key, dir) = with_a_store(root.path(), 100).await;
        let session = m.create_keyed(ten_minute_spec(), Some(&key)).await.unwrap();
        let r = session.top();
        assert!(r.prepared);
        assert_eq!(r.dir(), dir);
        let on_disk = || (0..100).filter(|&i| r.segment_path(i).exists()).count();

        let refused = {
            let mut st = r.state.lock().await;
            let refused = r.start_job(&mut st, 3);
            assert!(st.job.is_none());
            refused
        };
        assert!(
            matches!(refused, Err(SessionError::NoSuchSegment)),
            "{refused:?}"
        );

        // The player is in the middle: a live rendition keeps 12 s around that.
        r.position.store(50, Ordering::Relaxed);
        r.prune(Some(50)).await;
        r.prune(None).await;
        r.stop_if_idle(Duration::ZERO).await;
        assert_eq!(r.state.lock().await.ready.len(), 100);
        assert_eq!(on_disk(), 100);
        m.stop_all().await;
        assert_eq!(on_disk(), 100);
    }

    /// A folder that can't be served is passed over at every start, and said once.
    #[tokio::test]
    async fn a_folder_that_cannot_be_served_is_noted_once() {
        let root = tempfile::tempdir().unwrap();
        let (m, key, dir) = with_a_store(root.path(), 99).await;
        for _ in 0..3 {
            let planned = m.renditions(&ten_minute_spec(), Some(&key)).await.unwrap();
            assert!(!planned[0].prepared);
        }
        let noted: Vec<PathBuf> = m.0.unusable.lock().unwrap().iter().cloned().collect();
        assert_eq!(noted, [dir]);
    }

    /// The recipe a rendition is looked up by is the one of the job that would make it from
    /// its first segment on, in whatever folder.
    #[tokio::test]
    async fn a_recipe_is_that_of_the_renditions_first_job() {
        let work = tempfile::tempdir().unwrap();
        let (m, r) = idle_rendition(work.path()).await;
        let planned = m.renditions(&ten_minute_spec(), None).await.unwrap();
        let encoder = r.encoder();
        let recipe_of = |job: u32, index: usize| {
            let args = r.job_source().args(encoder.as_ref(), job, index, r.dir());
            prepared::recipe(&args, &r.input, r.dir(), &r.plan)
        };
        assert_eq!(planned[0].recipe, recipe_of(0, 0));
        assert_ne!(
            planned[0].recipe,
            recipe_of(0, 5),
            "a job from another segment"
        );
        m.stop_all().await;
    }

    /// A rendition that is being made for the store: its encoder isn't paused however far
    /// ahead it is, and nothing it made is deleted behind the segment asked for.
    #[tokio::test]
    async fn a_rendition_being_made_is_not_held_back_and_keeps_every_segment() {
        let root = tempfile::tempdir().unwrap();
        let (m, key, _) = with_a_store(root.path(), 99).await;
        let spec = ten_minute_spec();
        let plans = m.plan(&spec, Some(&key)).await.unwrap();
        let dir = root.path().join("making");
        std::fs::create_dir(&dir).unwrap();
        let r = m.making_rendition(&spec, &plans, 0, dir);
        assert_eq!(r.config.segment_wait, MAKING_SEGMENT_WAIT);
        for i in 0..100 {
            std::fs::write(r.segment_path(i), b"x").unwrap();
        }
        {
            // Asked for the first segment, with the encoder at the last: ten minutes ahead.
            let mut st = r.state.lock().await;
            st.ready = (0..100).collect();
            st.job = Some(job(0, Some(98)));
            r.throttle(&mut st);
            assert!(!st.job.as_ref().unwrap().paused);
            st.job = None;
        }
        // Asked for the middle: a playback keeps 12 s around that.
        r.position.store(50, Ordering::Relaxed);
        r.prune(Some(50)).await;
        r.prune(None).await;
        assert_eq!(r.state.lock().await.ready.len(), 100);
        let on_disk = (0..100).filter(|&i| r.segment_path(i).exists()).count();
        assert_eq!(on_disk, 100);
    }
}
