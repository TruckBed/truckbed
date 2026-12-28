//! What a playback is made of: how a client plays a file (the decision), and the session the
//! transcode manager is asked for (its spec).
//!
//! Both are built here, from plain values, for the two callers that have to describe a
//! playback alike down to each ffmpeg argument and segment cut: starting one
//! ([`crate::routes::playback::start_playback`]), and making its renditions ahead of time
//! (`truckbed-server prepare`). A rendition made ahead of time is found in the store
//! ([`truckbed_transcode::prepared`]) only under the name both give it, so nothing that
//! feeds the decision or the spec is written anywhere else.

use std::path::PathBuf;

use truckbed_core::model::StreamKind;
use truckbed_db::media::{MediaFile, MediaStream};
use truckbed_transcode::decision::{
    self, AudioPlan, BurnSource, ClientCapabilities, Decision, DecisionError, PlayMode, VideoPlan,
};
use truckbed_transcode::prepared::{self, Key};
use truckbed_transcode::{
    HardwareInfo, PlannedRendition, SessionError, SessionSpec, TranscodeManager,
};

/// HDR that is converted without GPU tone-mapping is tone-mapped on the CPU: re-encode at most
/// this high, or the encoder can't keep up with playback (1080p x264 on one core
/// still runs ahead of realtime).
const CPU_TONEMAP_MAX_HEIGHT: u32 = 1080;

/// The file a playback plays, as the library index stored it.
#[derive(Debug, Clone, Copy)]
pub struct Source<'a> {
    pub file: &'a MediaFile,
    pub streams: &'a [MediaStream],
    /// The file's keyframe index, where it has one.
    pub keyframes: Option<&'a [i64]>,
}

/// What a client asks of a playback: the fields of its request that shape the stream.
#[derive(Debug, Clone)]
pub struct Asked<'a> {
    pub capabilities: &'a ClientCapabilities,
    pub audio_stream_index: Option<i32>,
    pub burn_subtitle: Option<BurnSource>,
    pub subtitle_offset_ms: i64,
    pub preferred_max_height: Option<u32>,
    pub force_transcode: bool,
}

/// The facts of the server a playback's shape depends on.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct Server {
    /// `transcoding.max_height`.
    pub max_transcode_height: Option<u32>,
    /// The graphics card tone-maps HDR ([`truckbed_transcode::GpuCaps::tonemap`]).
    pub gpu_tonemap: bool,
    /// Bits per second a playback from outside the local networks may be sent
    /// (`playback.remote_max_bitrate_mbps`). `None` for a local playback, and without a limit.
    pub remote_max_bitrate: Option<u64>,
}

impl Server {
    /// The facts of a server with this `transcoding.max_height` and this hardware, for a
    /// playback that may be sent `remote_max_bitrate` bits per second.
    pub fn of(
        max_transcode_height: Option<u32>,
        hardware: &HardwareInfo,
        remote_max_bitrate: Option<u64>,
    ) -> Self {
        Self {
            max_transcode_height,
            gpu_tonemap: hardware.gpu.as_ref().is_some_and(|c| c.tonemap),
            remote_max_bitrate,
        }
    }
}

/// Whose playback it is and where it starts. None of it is part of how a rendition is made.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct Start {
    pub user_id: i64,
    pub item_id: i64,
    pub start_ms: i64,
}

/// How a client plays a file, and what its session is made from.
#[derive(Debug, Clone)]
pub struct Plan<'a> {
    pub decision: Decision,
    source: Source<'a>,
    codec_switch: bool,
}

/// Decides how `asked` plays `source` on a server with these facts. `adaptive`: a stream with
/// qualities to switch between is asked for, and the playback would be offered some.
pub fn plan<'a>(
    source: Source<'a>,
    asked: &Asked<'_>,
    adaptive: bool,
    server: &Server,
) -> Result<Plan<'a>, DecisionError> {
    let mut height_cap = match (server.max_transcode_height, asked.preferred_max_height) {
        (Some(a), Some(b)) => Some(a.min(b.max(144))),
        (a, b) => a.or(b.map(|h| h.max(144))),
    };
    // Tone-mapping HDR on the CPU (AMD GPUs, and NVIDIA ones where OpenCL doesn't work) costs
    // several times a plain encode, so a 4K one can't keep up with playback. Cap it.
    let source_hdr = source
        .streams
        .iter()
        .find(|s| s.kind == Some(StreamKind::Video))
        .is_some_and(|s| s.hdr.is_some());
    if source_hdr && !server.gpu_tonemap {
        height_cap = Some(height_cap.unwrap_or(u32::MAX).min(CPU_TONEMAP_MAX_HEIGHT));
    }
    let mut decision = decision::decide(
        source.file,
        source.streams,
        asked.capabilities,
        &decision::Request {
            audio_index: asked.audio_stream_index,
            burn_subtitle: asked.burn_subtitle.clone(),
            force_transcode: asked.force_transcode,
            adaptive,
            has_keyframes: source.keyframes.is_some_and(|k| !k.is_empty()),
            max_transcode_height: height_cap,
            remote_max_bitrate: server.remote_max_bitrate,
        },
    )?;
    decision.subtitle_offset_ms = asked.subtitle_offset_ms;
    Ok(Plan {
        decision,
        source,
        codec_switch: asked.capabilities.codec_switch,
    })
}

/// How long `file` is: by its analysis, or else by `runtime_ms`, its title's runtime. `None`
/// where neither says.
pub fn duration_ms(file: &MediaFile, runtime_ms: Option<i64>) -> Option<i64> {
    file.duration_ms.or(runtime_ms).filter(|d| *d > 0)
}

impl Plan<'_> {
    /// The video is converted: its segments are cut by the time of its last frame
    /// ([`truckbed_transcode::tail`]), which is read before the session starts.
    pub fn converts_video(&self) -> bool {
        matches!(self.decision.video, VideoPlan::Encode { .. })
    }

    /// The session of this playback. `ends` says how long the file is and when its video's
    /// last frame is shown: read from the file, or from the store of prepared qualities
    /// where it has them ([`TranscodeManager::prepared_source`]).
    pub fn spec(&self, start: &Start, ends: prepared::Source) -> SessionSpec {
        let Source {
            file,
            streams,
            keyframes,
        } = self.source;
        let d = &self.decision;
        let video = streams
            .iter()
            .find(|s| s.index == d.video_index && s.kind == Some(StreamKind::Video));
        let source_audio_codec = streams
            .iter()
            .find(|s| Some(s.index) == d.audio_index)
            .and_then(|s| s.codec.clone());
        SessionSpec {
            user_id: start.user_id,
            item_id: start.item_id,
            file_id: file.id,
            input: PathBuf::from(&file.path),
            decision: d.clone(),
            start_ms: start.start_ms.clamp(0, ends.duration_ms),
            duration_ms: ends.duration_ms,
            last_frame_ms: ends.last_frame_ms,
            keyframes_ms: keyframes.map(<[i64]>::to_vec),
            seeks_by_position: decision::seeks_by_position(file.container.as_deref()),
            source_width: video.and_then(|v| v.width).unwrap_or(0).max(0) as u32,
            source_height: video.and_then(|v| v.height).unwrap_or(0).max(0) as u32,
            source_codec: video.and_then(|v| v.codec.clone()).unwrap_or_default(),
            source_bit_depth: video.and_then(|v| v.bit_depth).unwrap_or(8).max(8) as u32,
            source_audio_codec,
            frame_rate: video.and_then(|v| v.frame_rate),
            source_bitrate: file.bitrate.map(|b| b.max(0) as u64),
            source_hdr: video.is_some_and(|v| v.hdr.is_some()),
            codec_switch: self.codec_switch,
        }
    }
}

/// Bits per second of what a playback sends, as far as cheaply known: the file's bitrate
/// when the video is copied (direct play and remux), the encoder's targets when it is
/// converted (the best rendition's; audio counts only when it is converted too).
pub fn sent_bitrate(d: &Decision, file_bitrate: Option<i64>) -> Option<u64> {
    match &d.video {
        VideoPlan::Copy => file_bitrate.filter(|b| *b > 0).map(|b| b as u64),
        VideoPlan::Encode { bitrate, .. } => Some(
            bitrate
                + match &d.audio {
                    Some(AudioPlan::Encode { bitrate, .. }) => *bitrate,
                    _ => 0,
                },
        ),
    }
}

/// The key of `file` in the store of prepared qualities: its name and size.
pub fn key(file: &MediaFile) -> Option<Key> {
    let size = u64::try_from(file.size).ok()?;
    Key::for_file(std::path::Path::new(&file.path), size).ok()
}

/// Which of a ladder's renditions count as offered when a playback asks for qualities to
/// switch between.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Counted {
    /// The ones a playback started now gets ([`PlannedRendition::offered`]).
    Offered,
    /// All of them: what a playback gets once each one is in the store.
    All,
}

/// Why a playback from the store can't be planned.
#[derive(Debug, thiserror::Error)]
pub enum PlanError {
    #[error(transparent)]
    Decision(#[from] DecisionError),
    #[error(transparent)]
    Session(#[from] SessionError),
}

/// A playback of a file that has a folder in the store of prepared qualities.
#[derive(Debug, Clone)]
pub struct Stored<'a> {
    pub plan: Plan<'a>,
    /// Its session, unless the file is played as it is.
    pub session: Option<StoredSession>,
}

/// The session of a playback planned with the store's facts of its file.
#[derive(Debug, Clone)]
pub struct StoredSession {
    pub spec: SessionSpec,
    /// The ladder, best first, with what the store holds of it
    /// ([`TranscodeManager::renditions`]).
    pub renditions: Vec<PlannedRendition>,
}

/// A file's folder in the store of prepared qualities: its key, and how long the file is and
/// where its video ends, as every rendition in the folder was cut.
#[derive(Clone)]
pub struct Folder<'a> {
    transcoder: &'a TranscodeManager,
    pub key: Key,
    pub ends: prepared::Source,
}

impl<'a> Folder<'a> {
    /// The folder `key` names, for a file with these `ends`.
    pub fn new(transcoder: &'a TranscodeManager, key: Key, ends: prepared::Source) -> Self {
        Self {
            transcoder,
            key,
            ends,
        }
    }

    /// The folder the store has for `file`, with the facts it holds of it. `None` without a
    /// store (nothing is read then), where it has no folder for the file, and where the
    /// facts there can't start a session.
    pub async fn of(transcoder: &'a TranscodeManager, file: &MediaFile) -> Option<Self> {
        transcoder.config().prepared_dir.as_ref()?;
        let key = key(file)?;
        let ends = transcoder.prepared_source(&key).await?;
        (ends.duration_ms > 0).then(|| Self::new(transcoder, key, ends))
    }

    /// Plans a playback of the folder's file.
    ///
    /// `adaptive` is what the request asks. Qualities to switch between are decided for as
    /// asked; when fewer than two renditions of that ladder count (`counted`), the playback
    /// is decided again without them, as on a server that offers one rendition per playback.
    pub async fn plan<'s>(
        &self,
        source: Source<'s>,
        asked: &Asked<'_>,
        adaptive: bool,
        server: &Server,
        start: &Start,
        counted: Counted,
    ) -> Result<Stored<'s>, PlanError> {
        let planned = async |adaptive: bool| -> Result<Stored<'s>, PlanError> {
            let plan = plan(source, asked, adaptive, server)?;
            if plan.decision.mode == PlayMode::Direct {
                return Ok(Stored {
                    plan,
                    session: None,
                });
            }
            let spec = plan.spec(start, self.ends);
            let renditions = self.transcoder.renditions(&spec, Some(&self.key)).await?;
            Ok(Stored {
                plan,
                session: Some(StoredSession { spec, renditions }),
            })
        };
        if adaptive
            && let Ok(switching) = planned(true).await
            && switching.session.as_ref().is_some_and(|session| {
                let counts = |r: &&PlannedRendition| counted == Counted::All || r.offered;
                session.renditions.iter().filter(counts).count() >= 2
            })
        {
            return Ok(switching);
        }
        planned(false).await
    }
}
