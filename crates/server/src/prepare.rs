//! Making a library's qualities ahead of time (`truckbed-server prepare`), for the store
//! `transcoding.prepared_dir` names ([`truckbed_transcode::prepared`]).

use anyhow::Context;
use serde::{Deserialize, Serialize};
use truckbed_core::model::{ItemKind, LibraryKind, StreamKind};
use truckbed_db::media::{self, MediaFile, MediaStream};
use truckbed_db::{Db, items, libraries};
use truckbed_library::probe::ProbeError;
use truckbed_library::scan::FoundFile;
use truckbed_library::{Prober, ScanOptions};
use truckbed_transcode::ClientCapabilities;
use truckbed_transcode::subtitles::{self, SubtitleFormat, SubtitleKey};

/// The playback requests the web player can send, as data: every value of each field that
/// shapes a stream, and the capabilities of the browsers it runs in.
///
/// A file's shapes are every combination of them ([`Shapes::of`]). Many lead to one
/// rendition: a folder in the store is named by how it is made, not by who asks.
#[derive(Debug, Clone, PartialEq, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct Shapes {
    /// The player's quality menu, spelled as its `QUALITIES` table
    /// (`apps/ui/src/player/decisions.ts`).
    pub qualities: Vec<Quality>,
    /// The screen heights the player reports (`screenHeight` in
    /// `apps/ui/src/platform/capabilities.ts`).
    pub preferred_max_height: Vec<u32>,
    /// A player that keeps running out of buffer asks for qualities to switch between.
    pub adaptive: Vec<bool>,
    /// A player that couldn't play what it got asks for a conversion.
    pub force_transcode: Vec<bool>,
    /// The timings an image subtitle is drawn in at. A viewer can set any; one that isn't
    /// here is never in the store.
    pub subtitle_offset_ms: Vec<i64>,
    pub capabilities: Vec<CapabilitySet>,
}

/// One entry of the player's quality menu.
#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct Quality {
    pub id: String,
    pub max_height: Option<u32>,
    pub max_bitrate: Option<u64>,
}

/// What one browser says it plays.
#[derive(Debug, Clone, PartialEq, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct CapabilitySet {
    pub name: String,
    pub source: CapabilitySource,
    /// Where the set comes from, in words.
    pub from: String,
    /// As the player sends them, before the picked quality sets `maxHeight` and `maxBitrate`.
    pub capabilities: ClientCapabilities,
}

/// How a capability set was found.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum CapabilitySource {
    /// Read from the body of a playback request the player sent in that browser.
    Captured,
    /// Worked out from the player's detection code, for a browser nobody ran it in.
    Read,
}

/// One playback request: the fields that shape the stream, each under its name in the API.
#[derive(Debug, Clone, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Shape {
    /// `None`: the file's default audio track.
    pub audio_stream_index: Option<i32>,
    /// The key of the embedded image subtitle that is drawn into the video.
    pub burn_subtitle: Option<String>,
    pub subtitle_offset_ms: i64,
    pub force_transcode: bool,
    pub adaptive: bool,
    pub preferred_max_height: u32,
    pub capabilities: ClientCapabilities,
}

impl Shapes {
    /// The list this build of the server carries.
    pub fn built_in() -> anyhow::Result<Self> {
        serde_json::from_str(include_str!("prepare-shapes.json"))
            .context("the list of request shapes can't be read")
    }

    /// Every shape for a file with these `streams`: with its default audio, with each of its
    /// audio tracks, and with each embedded image subtitle drawn in beside the default audio.
    /// A text subtitle is never drawn in here: such a rendition can't be made ahead of time.
    pub fn of(&self, streams: &[MediaStream]) -> Vec<Shape> {
        let audio = streams.iter().filter(|s| s.kind == Some(StreamKind::Audio));
        let image = subtitles::tracks(0, 0, streams, &[], &[])
            .into_iter()
            .filter(|track| track.format == SubtitleFormat::Image)
            .filter(|track| matches!(SubtitleKey::parse(&track.key), Some(SubtitleKey::Stream(_))));
        let mut tracks = vec![(None, None, 0)];
        tracks.extend(audio.map(|s| (Some(s.index), None, 0)));
        for track in image {
            let timed = self.subtitle_offset_ms.iter();
            tracks.extend(timed.map(|offset| (None, Some(track.key.clone()), *offset)));
        }
        let mut shapes = Vec::new();
        for set in &self.capabilities {
            for quality in &self.qualities {
                let capabilities = ClientCapabilities {
                    max_height: quality.max_height,
                    max_bitrate: quality.max_bitrate,
                    ..set.capabilities.clone()
                };
                for (audio_stream_index, burn_subtitle, subtitle_offset_ms) in &tracks {
                    for &preferred_max_height in &self.preferred_max_height {
                        for &adaptive in &self.adaptive {
                            for &force_transcode in &self.force_transcode {
                                shapes.push(Shape {
                                    audio_stream_index: *audio_stream_index,
                                    burn_subtitle: burn_subtitle.clone(),
                                    subtitle_offset_ms: *subtitle_offset_ms,
                                    force_transcode,
                                    adaptive,
                                    preferred_max_height,
                                    capabilities: capabilities.clone(),
                                });
                            }
                        }
                    }
                }
            }
        }
        shapes
    }
}

/// A video file as a scanned library holds it.
#[derive(Debug, Clone, PartialEq)]
pub struct Analyzed {
    pub file: MediaFile,
    pub streams: Vec<MediaStream>,
    /// The file's keyframe index. `None` where the library keeps none
    /// (`library.extract_keyframes`).
    pub keyframes: Option<Vec<i64>>,
}

/// Reads files as the library index does, without the server's database.
///
/// Each analysis goes through a private database in memory: stored by the functions the
/// index stores it with, and read back by the ones a playback reads it with. What `prepare`
/// decides from is so what a playback of the scanned file decides from, whatever those
/// functions make of ffprobe's answer.
pub struct Analyzer {
    db: Db,
    /// The title every file is filed under: a file needs one, and nothing reads it.
    item: i64,
    prober: Prober,
    options: ScanOptions,
}

impl Analyzer {
    /// An analyzer that reads as a library with these `options` does.
    pub async fn new(options: ScanOptions) -> anyhow::Result<Self> {
        let db = Db::in_memory().await?;
        let library = libraries::create(&db, "prepare", LibraryKind::Movies, &[]).await?;
        let title = items::ScannedItem {
            library_id: library,
            parent_id: None,
            kind: ItemKind::Movie,
            identity: "prepare",
            title: "prepare",
            year: None,
            index_number: None,
            index_number_end: None,
            path: None,
        };
        let (item, _) = items::upsert_scanned(&db, &title).await?;
        Ok(Self {
            db,
            item,
            prober: Prober::new(options.ffprobe_path.clone()),
            options,
        })
    }

    /// The ffprobe every read goes through.
    pub fn prober(&self) -> &Prober {
        &self.prober
    }

    /// Analyzes one file a walk of a library folder found ([`truckbed_library::scan::walk`]):
    /// its tracks, and its keyframes where the library indexes them.
    pub async fn analyze(&self, found: &FoundFile) -> anyhow::Result<Analyzed> {
        // The path and the size as a scan stores them.
        let path = found.path.to_string_lossy();
        let size = i64::try_from(found.size).unwrap_or(i64::MAX);
        let (id, _) = media::upsert_file(&self.db, self.item, &path, size, found.mtime_ms).await?;
        let probe = self.prober.probe(&found.path).await?;
        media::set_probe(&self.db, id, &probe).await?;
        if self.options.extract_keyframes {
            let streams = media::streams(&self.db, id).await?;
            let has_video = streams.iter().any(|s| s.kind == Some(StreamKind::Video));
            let limit = self.options.keyframe_timeout;
            // What the index stores: nothing for a file without video, and nothing for one
            // whose keyframes can't be read, which is then converted where it would be copied.
            let keyframes = match has_video {
                false => Vec::new(),
                true => match self.prober.keyframes(&found.path, limit).await {
                    Ok(keyframes) => keyframes,
                    Err(e @ ProbeError::Spawn { .. }) => return Err(e.into()),
                    Err(e) => {
                        tracing::warn!(%path, "keyframe extraction failed: {e}");
                        Vec::new()
                    }
                },
            };
            media::set_keyframes(&self.db, id, &keyframes).await?;
        }
        Ok(Analyzed {
            file: media::file(&self.db, id)
                .await?
                .context("the file's analysis wasn't stored")?,
            streams: media::streams(&self.db, id).await?,
            keyframes: media::keyframes(&self.db, id).await?,
        })
    }
}

#[cfg(test)]
mod tests {
    use truckbed_api::routes::playback::PlaybackRequest;

    use super::*;

    fn stream(index: i32, kind: StreamKind, codec: &str) -> MediaStream {
        MediaStream {
            index,
            kind: Some(kind),
            codec: Some(codec.to_owned()),
            ..Default::default()
        }
    }

    /// A film with two audio tracks, a text subtitle and an image subtitle.
    fn film() -> Vec<MediaStream> {
        vec![
            stream(0, StreamKind::Video, "h264"),
            stream(1, StreamKind::Audio, "aac"),
            stream(2, StreamKind::Audio, "ac3"),
            stream(3, StreamKind::Subtitle, "subrip"),
            stream(4, StreamKind::Subtitle, "hdmv_pgs_subtitle"),
        ]
    }

    #[test]
    fn the_list_names_where_each_capability_set_comes_from() {
        let shapes = Shapes::built_in().unwrap();
        let ids: Vec<&str> = shapes.qualities.iter().map(|q| q.id.as_str()).collect();
        assert_eq!(ids, ["auto", "1080", "720", "480", "360"]);
        assert_eq!(shapes.subtitle_offset_ms, [0]);
        let mut names: Vec<&str> = shapes
            .capabilities
            .iter()
            .map(|c| c.name.as_str())
            .collect();
        let captured = shapes.capabilities.iter();
        let captured: Vec<&str> = captured
            .filter(|set| set.source == CapabilitySource::Captured)
            .map(|set| set.name.as_str())
            .collect();
        assert_eq!(captured, ["chromium", "chromium-85"]);
        for set in &shapes.capabilities {
            assert!(set.from.len() > 20, "{}: {}", set.name, set.from);
            // The picked quality sets these two.
            assert_eq!(set.capabilities.max_height, None, "{}", set.name);
            assert_eq!(set.capabilities.max_bitrate, None, "{}", set.name);
            if set.source == CapabilitySource::Read {
                assert!(set.from.contains("Not captured"), "{}", set.name);
            }
        }
        names.sort_unstable();
        names.dedup();
        assert_eq!(
            names.len(),
            shapes.capabilities.len(),
            "a name is used twice"
        );
    }

    #[test]
    fn a_file_gets_every_combination_with_each_audio_track_and_image_subtitle() {
        let list = Shapes::built_in().unwrap();
        let shapes = list.of(&film());
        // The default audio, each of the two tracks, and the image subtitle.
        let per_track = list.capabilities.len()
            * list.qualities.len()
            * list.preferred_max_height.len()
            * list.adaptive.len()
            * list.force_transcode.len();
        assert_eq!(shapes.len(), per_track * 4);
        let count = |wanted: &dyn Fn(&Shape) -> bool| shapes.iter().filter(|s| wanted(s)).count();
        for audio in [None, Some(1), Some(2)] {
            let with = count(&|s| s.audio_stream_index == audio && s.burn_subtitle.is_none());
            assert_eq!(with, per_track, "{audio:?}");
        }
        let drawn = |s: &Shape| s.burn_subtitle.as_deref() == Some("s4");
        assert_eq!(count(&drawn), per_track);
        // The text subtitle is never drawn in, and an image subtitle only at the listed
        // timing, beside the default audio.
        let burned = shapes.iter().filter(|s| s.burn_subtitle.is_some());
        for shape in burned {
            assert_eq!(shape.burn_subtitle.as_deref(), Some("s4"));
            assert_eq!(shape.subtitle_offset_ms, 0);
            assert_eq!(shape.audio_stream_index, None);
        }
        for quality in &list.qualities {
            let picked = count(&|s| {
                s.capabilities.max_height == quality.max_height
                    && s.capabilities.max_bitrate == quality.max_bitrate
            });
            assert_eq!(
                picked,
                shapes.len() / list.qualities.len(),
                "{}",
                quality.id
            );
        }
    }

    /// A shape is sent as a playback request's body: each field has to arrive under the name
    /// the API reads it by. The API ignores a name it doesn't know.
    #[test]
    fn a_shape_is_a_playback_request_the_api_reads_whole() {
        let list = Shapes::built_in().unwrap();
        let shapes = list.of(&film());
        let mut seen = (false, false, false, false);
        for shape in &shapes {
            let body = serde_json::to_value(shape).unwrap();
            let read: PlaybackRequest = serde_json::from_value(body.clone()).unwrap();
            assert_eq!(read.audio_stream_index, shape.audio_stream_index, "{body}");
            assert_eq!(read.burn_subtitle, shape.burn_subtitle, "{body}");
            assert_eq!(read.subtitle_offset_ms, shape.subtitle_offset_ms, "{body}");
            assert_eq!(read.force_transcode, shape.force_transcode, "{body}");
            assert_eq!(read.adaptive, shape.adaptive, "{body}");
            let height = Some(shape.preferred_max_height);
            assert_eq!(read.preferred_max_height, height, "{body}");
            assert_eq!(read.capabilities, shape.capabilities, "{body}");
            seen.0 |= read.adaptive;
            seen.1 |= read.force_transcode;
            seen.2 |= read.burn_subtitle.is_some();
            seen.3 |= read.audio_stream_index.is_some();
        }
        assert_eq!(seen, (true, true, true, true));
        // As many fields as the request has that shape a stream: none is left at its default
        // by not being sent.
        let body = serde_json::to_value(&shapes[0]).unwrap();
        let mut sent: Vec<&str> = body
            .as_object()
            .unwrap()
            .keys()
            .map(String::as_str)
            .collect();
        sent.sort_unstable();
        assert_eq!(
            sent,
            [
                "adaptive",
                "audioStreamIndex",
                "burnSubtitle",
                "capabilities",
                "forceTranscode",
                "preferredMaxHeight",
                "subtitleOffsetMs",
            ]
        );
    }
}
