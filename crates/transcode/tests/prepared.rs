//! Renditions made ahead of time ([`truckbed_transcode::prepared`]): a session serves what it
//! finds finished in the store without an encoder or a conversion slot, and deletes nothing
//! there; a making puts a rendition there, or leaves nothing.
//!
//! The store's folders are written by hand here (`fixtures/store.rs`), and the servers' ffmpeg
//! doesn't exist, so a job that starts shows as an error. Where a job has to run, a script
//! stands in for ffmpeg, as in `idle.rs`. The last tests make renditions with the real one.

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::Duration;

use tokio::time::sleep;
use truckbed_transcode::decision::{AudioPlan, Burn, Decision, PlayMode, Reason, VideoPlan};
use truckbed_transcode::prepared::{self, Key, MakeError, Source};
use truckbed_transcode::session::Session;
use truckbed_transcode::{
    PlannedRendition, SessionError, SessionSpec, Software, TranscodeConfig, TranscodeManager,
    VideoEncoder,
};

#[path = "fixtures/store.rs"]
mod store;

/// Segments of the ten-minute file the specs here describe.
const SEGMENTS: usize = 100;

/// A 1080p transcode of a ten-minute file, with lower qualities under it.
fn transcode_spec() -> SessionSpec {
    SessionSpec {
        user_id: 1,
        item_id: 1,
        file_id: 1,
        input: "/nonexistent/input.mkv".into(),
        decision: Decision {
            mode: PlayMode::Transcode,
            reasons: vec![Reason::TranscodeRequested],
            video_index: 0,
            video: VideoPlan::Encode {
                codec: "h264".into(),
                width: 1920,
                height: 1080,
                bitrate: 8_000_000,
                tonemap: false,
            },
            audio_index: Some(1),
            audio: Some(AudioPlan::Encode {
                codec: "aac".into(),
                channels: 2,
                bitrate: 192_000,
            }),
            burn: None,
            subtitle_offset_ms: 0,
        },
        start_ms: 0,
        duration_ms: 600_000,
        last_frame_ms: None,
        keyframes_ms: None,
        seeks_by_position: false,
        source_width: 1920,
        source_height: 1080,
        source_codec: "hevc".into(),
        source_bit_depth: 8,
        source_audio_codec: Some("aac".into()),
        frame_rate: Some(24.0),
        source_bitrate: Some(12_000_000),
        source_hdr: false,
        codec_switch: true,
    }
}

/// The same file repackaged, a segment every 6 s, with converted qualities under it.
fn remux_spec() -> SessionSpec {
    let transcode = transcode_spec();
    SessionSpec {
        decision: Decision {
            mode: PlayMode::Remux,
            reasons: vec![Reason::ContainerNotSupported],
            video: VideoPlan::Copy,
            ..transcode.decision
        },
        keyframes_ms: Some((0..SEGMENTS as i64).map(|i| i * 6_000).collect()),
        source_codec: "h264".into(),
        ..transcode
    }
}

/// A server with a store of prepared renditions, both in a folder of their own.
struct Server {
    m: TranscodeManager,
    work: PathBuf,
    store: PathBuf,
    _root: tempfile::TempDir,
}

/// A server that converts with libx264, as `config` says. Its ffmpeg doesn't exist unless
/// `config` names one.
async fn server(config: TranscodeConfig) -> Server {
    let encoder = Software {
        preset: "ultrafast".into(),
    };
    server_with(config, Arc::new(encoder)).await
}

async fn server_with(config: TranscodeConfig, encoder: Arc<dyn VideoEncoder>) -> Server {
    let root = tempfile::tempdir().unwrap();
    let (work, store) = (root.path().join("work"), root.path().join("store"));
    std::fs::create_dir(&store).unwrap();
    let config = TranscodeConfig {
        work_dir: work.clone(),
        prepared_dir: Some(store.clone()),
        ..config
    };
    let m = TranscodeManager::start(config, encoder).await.unwrap();
    Server {
        m,
        work,
        store,
        _root: root,
    }
}

/// Settings of a server that can't start an encoder: its ffmpeg doesn't exist.
fn no_ffmpeg() -> TranscodeConfig {
    TranscodeConfig {
        ffmpeg_path: "/nonexistent/ffmpeg".into(),
        ..Default::default()
    }
}

/// The key of the file the specs here describe.
fn key() -> Key {
    Key::new("input.mkv.1234").unwrap()
}

impl Server {
    /// Another server on the same store, with a work folder of its own.
    async fn beside(&self, config: TranscodeConfig) -> Server {
        let root = tempfile::tempdir().unwrap();
        let config = TranscodeConfig {
            work_dir: root.path().join("work"),
            prepared_dir: Some(self.store.clone()),
            ..config
        };
        let software = Software {
            preset: "ultrafast".into(),
        };
        Server {
            m: TranscodeManager::start(config.clone(), Arc::new(software))
                .await
                .unwrap(),
            work: config.work_dir,
            store: self.store.clone(),
            _root: root,
        }
    }

    /// What `spec`'s playback would be offered, and what of it is in the store.
    async fn planned(&self, spec: &SessionSpec) -> Vec<PlannedRendition> {
        self.m.renditions(spec, Some(&key())).await.unwrap()
    }

    /// The folder `rendition` has in the store.
    fn folder(&self, rendition: &PlannedRendition) -> PathBuf {
        let name = prepared::folder_name(&rendition.id, &rendition.recipe);
        prepared::key_dir(&self.store, &key()).join(name)
    }

    /// Puts `rendition` into the store, whole, and returns its folder.
    fn prepare(&self, rendition: &PlannedRendition) -> PathBuf {
        let dir = self.folder(rendition);
        store::put(&dir, &rendition.id, &rendition.recipe, SEGMENTS, SEGMENTS);
        dir
    }

    /// The session folders in the work folder.
    fn session_folders(&self) -> Vec<PathBuf> {
        let Ok(entries) = std::fs::read_dir(&self.work) else {
            return Vec::new();
        };
        entries.map(|e| e.unwrap().path()).collect()
    }
}

/// Every file under `dir`, with what is in it.
fn files(dir: &Path) -> BTreeMap<PathBuf, Vec<u8>> {
    let mut found = BTreeMap::new();
    let mut folders = vec![dir.to_path_buf()];
    while let Some(folder) = folders.pop() {
        for entry in std::fs::read_dir(&folder).unwrap() {
            let path = entry.unwrap().path();
            if path.is_dir() {
                folders.push(path);
            } else {
                found.insert(path.clone(), std::fs::read(&path).unwrap());
            }
        }
    }
    found
}

/// Which of `planned` are in the store, and which a playback is offered.
fn flags(planned: &[PlannedRendition]) -> Vec<(bool, bool)> {
    planned.iter().map(|r| (r.prepared, r.offered)).collect()
}

/// Asks `what` until it says yes, for at most ten seconds of real time.
async fn until(what: &str, mut yes: impl AsyncFnMut() -> bool) {
    let deadline = std::time::Instant::now() + Duration::from_secs(10);
    while !yes().await {
        assert!(std::time::Instant::now() < deadline, "never: {what}");
        // Files are deleted in real time, also where the test's clock is paused.
        tokio::task::spawn_blocking(|| std::thread::sleep(Duration::from_millis(5)))
            .await
            .unwrap();
    }
}

/// Plays `session`'s own rendition from its first segment to its last, and checks that each
/// one is the store's file in `folder`.
async fn assert_served_from(session: &Arc<Session>, folder: &Path) {
    assert_eq!(session.plan.len(), SEGMENTS);
    assert_eq!(
        session.init_segment().await.unwrap(),
        folder.join("init.mp4")
    );
    for index in 0..SEGMENTS {
        let path = session.segment(index).await.unwrap();
        assert_eq!(path, folder.join(format!("{index}.m4s")));
        assert_eq!(
            std::fs::read(&path).unwrap(),
            format!("segment {index}").into_bytes()
        );
    }
    assert!(matches!(
        session.segment(SEGMENTS).await,
        Err(SessionError::NoSuchSegment)
    ));
}

#[tokio::test]
async fn a_rendition_in_the_store_is_served_without_an_encoder() {
    let server = server(no_ffmpeg()).await;
    let m = &server.m;
    let planned = server.planned(&transcode_spec()).await;
    assert!(planned.len() > 1, "the ladder has lower qualities");
    assert!(
        flags(&planned).iter().all(|f| *f == (false, true)),
        "nothing is in the store yet: {planned:?}"
    );
    let converted = m.create_keyed(transcode_spec(), Some(&key())).await;
    assert!(
        matches!(converted, Err(SessionError::Spawn { .. })),
        "it needs an encoder, and this server can't start one"
    );

    let folder = server.prepare(&planned[0]);
    let before = files(&server.store);
    let planned = server.planned(&transcode_spec()).await;
    assert_eq!(flags(&planned)[0], (true, true));
    assert!(planned[1..].iter().all(|r| !r.prepared));
    let session = m
        .create_keyed(transcode_spec(), Some(&key()))
        .await
        .expect("no encoder is needed");
    assert!(session.top().is_prepared());
    assert_eq!(session.dir(), folder);
    assert_eq!(session.encoder_name(), "prepared");

    // The playlists are the ones of a playback that is converted: every quality is listed.
    let master = session.master_playlist().await.unwrap();
    for rendition in &planned {
        assert!(
            master.contains(&format!("{}/index.m3u8", rendition.id)),
            "{master}"
        );
    }
    assert_eq!(session.media_playlist().matches(".m4s").count(), SEGMENTS);
    assert_served_from(&session, &folder).await;

    let listed = m.list().await;
    let info = &listed[0];
    assert_eq!(
        (
            info.encoder.as_str(),
            info.segments_ready,
            info.segment_count
        ),
        ("prepared", SEGMENTS, SEGMENTS)
    );
    let top = &info.renditions[0];
    assert_eq!(
        (top.encoder.as_str(), top.active, top.speed, top.slow),
        ("prepared", false, None, false)
    );
    assert!(info.renditions.iter().all(|r| !r.active), "no encoder runs");
    assert_eq!(files(&server.store), before, "nothing was written there");

    // Without the key, the same playback is converted.
    let unkeyed = m.create(transcode_spec()).await;
    assert!(matches!(unkeyed, Err(SessionError::Spawn { .. })));
    m.stop_all().await;
}

#[tokio::test]
async fn a_folder_with_another_segment_count_is_ignored() {
    let server = server(no_ffmpeg()).await;
    let m = &server.m;
    let top = server.planned(&transcode_spec()).await.remove(0);
    let folder = server.folder(&top);
    // A segment short, and it says so: made for a file that was a little shorter.
    store::put(&folder, &top.id, &top.recipe, SEGMENTS - 1, SEGMENTS - 1);
    let before = files(&server.store);
    assert_eq!(
        flags(&server.planned(&transcode_spec()).await)[0],
        (false, true)
    );
    let converted = m.create_keyed(transcode_spec(), Some(&key())).await;
    assert!(
        matches!(converted, Err(SessionError::Spawn { .. })),
        "the playback is converted instead"
    );
    assert_eq!(files(&server.store), before, "the folder is left as it is");

    // The same folder with every segment: served.
    store::put(&folder, &top.id, &top.recipe, SEGMENTS, SEGMENTS);
    let session = m
        .create_keyed(transcode_spec(), Some(&key()))
        .await
        .unwrap();
    assert_served_from(&session, &folder).await;
    m.stop_all().await;
}

/// A recipe says how this server would make the rendition, wherever the file and the work
/// folder are.
#[tokio::test]
async fn a_folder_is_named_for_how_this_server_makes_it() {
    let recipes = async |server: &Server, spec: &SessionSpec| -> Vec<String> {
        let planned = server.planned(spec).await;
        planned.into_iter().map(|r| r.recipe).collect()
    };
    let here = server(no_ffmpeg()).await;
    let converted = recipes(&here, &transcode_spec()).await;
    let copied = recipes(&here, &remux_spec()).await;
    assert_ne!(converted[0], copied[0]);

    // Another server with the same settings, and another path to the file.
    let there = server(no_ffmpeg()).await;
    assert_ne!(here.work, there.work);
    let moved = |spec: SessionSpec| SessionSpec {
        input: "/mnt/films/input.mkv".into(),
        ..spec
    };
    assert_eq!(recipes(&there, &moved(transcode_spec())).await, converted);
    assert_eq!(recipes(&there, &moved(remux_spec())).await, copied);
    // Where a playback starts isn't part of it.
    let late = SessionSpec {
        start_ms: 300_000,
        ..transcode_spec()
    };
    assert_eq!(recipes(&here, &late).await, converted);

    // Another argument for the encoder: every converted rendition has another recipe, and
    // the copied one, which has no encoder, the same.
    let slower = Software {
        preset: "veryfast".into(),
    };
    let slower = server_with(no_ffmpeg(), Arc::new(slower)).await;
    let slowly = recipes(&slower, &transcode_spec()).await;
    assert_eq!(slowly.len(), converted.len());
    for (slow, fast) in slowly.iter().zip(&converted) {
        assert_ne!(slow, fast);
    }
    let under_a_copy = recipes(&slower, &remux_spec()).await;
    assert_eq!(under_a_copy[0], copied[0]);
    assert_ne!(under_a_copy[1], copied[1]);

    // Another boundary: the same file a segment longer, or cut every 4 s.
    let longer = SessionSpec {
        duration_ms: 606_000,
        ..transcode_spec()
    };
    assert_ne!(recipes(&here, &longer).await[0], converted[0]);
    let short_segments = TranscodeConfig {
        segment_secs: 4,
        ..no_ffmpeg()
    };
    let short_segments = server(short_segments).await;
    assert_ne!(
        recipes(&short_segments, &transcode_spec()).await[0],
        converted[0]
    );
}

/// What a text subtitle says isn't part of a rendition's name, so one that has it drawn in is
/// always made while it plays. An image subtitle is the file's own.
#[tokio::test]
async fn a_text_subtitle_drawn_in_is_never_prepared() {
    let server = server(no_ffmpeg()).await;
    let burning = |burn| {
        let mut spec = transcode_spec();
        spec.decision.burn = Some(burn);
        spec
    };
    for (burn, prepared) in [
        (Burn::Image { index: 3 }, true),
        (Burn::TextStream { index: 3 }, false),
        (
            Burn::TextFile {
                id: 3,
                path: "/nonexistent/input.srt".into(),
            },
            false,
        ),
    ] {
        let spec = burning(burn.clone());
        let top = server.planned(&spec).await.remove(0);
        assert!(top.id.contains("-burn-"), "{}", top.id);
        server.prepare(&top);
        let top = server.planned(&spec).await.remove(0);
        assert_eq!(top.prepared, prepared, "{burn:?}");
    }
}

/// The key is the one name a caller gives: whatever isn't a folder's name is refused before
/// anything is looked up.
#[tokio::test]
async fn a_key_that_leads_out_of_the_store_is_refused() {
    let server = server(no_ffmpeg()).await;
    let top = server.planned(&transcode_spec()).await.remove(0);
    // A finished rendition beside the store, where `../outside` leads from it.
    let name = prepared::folder_name(&top.id, &top.recipe);
    let outside = server.store.parent().unwrap().join("outside");
    store::put(
        &outside.join(&name),
        &top.id,
        &top.recipe,
        SEGMENTS,
        SEGMENTS,
    );
    let reached = server.store.join("../outside").join(&name);
    assert!(reached.join(prepared::MANIFEST_FILE).is_file());

    let absolute = outside.to_string_lossy().into_owned();
    for bad in [
        "../outside",
        "..",
        ".",
        "",
        "a/b",
        "a\\b",
        "outside/",
        absolute.as_str(),
    ] {
        assert!(Key::new(bad).is_err(), "{bad:?} would be looked up");
    }

    // A folder's name is looked up in the store, where there is no such folder.
    let inside = Key::new("outside").unwrap();
    let planned = server
        .m
        .renditions(&transcode_spec(), Some(&inside))
        .await
        .unwrap();
    assert!(planned.iter().all(|r| !r.prepared), "{planned:?}");
    let session = server.m.create_keyed(transcode_spec(), Some(&inside)).await;
    assert!(matches!(session, Err(SessionError::Spawn { .. })));
}

/// A live rendition's segments are deleted behind the player and when it idles. A prepared
/// one's folder is the store's.
#[tokio::test(start_paused = true)]
async fn neither_pruning_nor_the_idle_stop_touches_a_prepared_rendition() {
    let config = TranscodeConfig {
        keep_behind: Duration::from_secs(12),
        throttle_ahead: Duration::from_secs(12),
        rendition_idle: Duration::from_secs(20),
        idle_timeout: Duration::from_secs(60),
        ..no_ffmpeg()
    };
    let server = server(config).await;
    let m = &server.m;
    let planned = server.planned(&transcode_spec()).await;
    let folder = server.prepare(&planned[0]);
    let before = files(&server.store);
    assert_eq!(before.len(), SEGMENTS + 2);

    let session = m
        .create_keyed(transcode_spec(), Some(&key()))
        .await
        .unwrap();
    let top = session.top().clone();
    // The player starts, then seeks to the middle: a live rendition keeps 12 s around that.
    top.segment(0).await.unwrap();
    top.segment(50).await.unwrap();
    sleep(Duration::from_secs(1)).await;
    assert_eq!(top.info().await.segments_ready, SEGMENTS);

    // It asks for nothing more. After 20 s the rendition is idle, which deletes a live one's
    // segments once more; after 60 s the session ends. That comes after every idle pass.
    sleep(Duration::from_secs(40)).await;
    assert!(m.get(&session.id).is_some(), "not yet");
    assert_eq!(top.info().await.segments_ready, SEGMENTS);
    assert_eq!(top.segment(0).await.unwrap(), folder.join("0.m4s"));
    sleep(Duration::from_secs(70)).await;
    assert!(m.get(&session.id).is_none(), "the idle session has ended");
    until("its folder to go", async || {
        server.session_folders().is_empty()
    })
    .await;
    assert_eq!(files(&server.store), before);
}

/// However a session ends, the folder it served from stays, file for file.
#[tokio::test(start_paused = true)]
async fn ending_a_session_leaves_the_store_as_it_was() {
    let config = TranscodeConfig {
        idle_timeout: Duration::from_secs(60),
        ..no_ffmpeg()
    };
    let server = server(config).await;
    let m = &server.m;
    let planned = server.planned(&transcode_spec()).await;
    let folder = server.prepare(&planned[0]);
    let before = files(&server.store);

    let play = async || {
        let session = m
            .create_keyed(transcode_spec(), Some(&key()))
            .await
            .unwrap();
        assert_served_from(&session, &folder).await;
        assert_eq!(
            server.session_folders().len(),
            1,
            "the folders of its other qualities"
        );
        session
    };
    let gone = async |how: &str| {
        // An ended session's encoders get a moment before its folder goes, on the test's clock.
        sleep(Duration::from_secs(1)).await;
        until(how, async || server.session_folders().is_empty()).await;
        assert!(m.list().await.is_empty(), "{how}");
        assert_eq!(files(&server.store), before, "{how}");
    };

    // An admin stops it.
    let session = play().await;
    assert!(m.stop(&session.id).await);
    gone("stopped").await;

    // Its player ends it, or another playback replaces it.
    let session = play().await;
    assert!(m.end(&session.id, session.user_id));
    gone("ended").await;

    // Its player has gone.
    let session = play().await;
    sleep(Duration::from_secs(70)).await;
    assert!(m.get(&session.id).is_none());
    gone("idle").await;

    // The server shuts down.
    play().await;
    m.stop_all().await;
    gone("shut down").await;
}

#[tokio::test]
async fn with_conversion_off_a_prepared_video_plays() {
    let off = TranscodeConfig {
        max_cpu_transcodes: 0,
        ..no_ffmpeg()
    };
    let server = server(off).await;
    let m = &server.m;
    let spec = transcode_spec();
    let planned = server.planned(&spec).await;
    assert!(
        flags(&planned).iter().all(|f| *f == (false, false)),
        "nothing is offered: {planned:?}"
    );
    let refused = m.check_conversion(&spec.decision, planned[0].prepared);
    assert!(matches!(refused, Err(SessionError::ConversionOff)));

    let folder = server.prepare(&planned[0]);
    let planned = server.planned(&spec).await;
    assert_eq!(flags(&planned)[0], (true, true));
    assert!(
        flags(&planned)[1..].iter().all(|f| *f == (false, false)),
        "the lower qualities would be converted: {planned:?}"
    );
    m.check_conversion(&spec.decision, planned[0].prepared)
        .expect("not refused: it is prepared");
    let session = m.create_keyed(spec, Some(&key())).await.unwrap();
    let offered: Vec<&str> = session.renditions().iter().map(|r| r.id.as_str()).collect();
    assert_eq!(offered, [planned[0].id.as_str()]);
    assert_served_from(&session, &folder).await;
    m.stop_all().await;
}

/// Whatever else of its ladder is in the store: a playback plays its own rendition.
#[tokio::test]
async fn with_conversion_off_an_unprepared_video_is_refused_and_leaves_nothing() {
    let off = TranscodeConfig {
        max_cpu_transcodes: 0,
        ..no_ffmpeg()
    };
    let server = server(off).await;
    let m = &server.m;
    let planned = server.planned(&transcode_spec()).await;
    server.prepare(planned.last().unwrap());
    let before = files(&server.store);
    let planned = server.planned(&transcode_spec()).await;
    assert_eq!(flags(&planned).last(), Some(&(true, false)));
    assert_eq!(flags(&planned)[0], (false, false));

    let refused = m
        .create_keyed(transcode_spec(), Some(&key()))
        .await
        .err()
        .expect("no session");
    assert!(
        matches!(refused, SessionError::ConversionOff),
        "{refused:?}"
    );
    assert!(m.list().await.is_empty());
    assert_eq!(server.session_folders(), Vec::<PathBuf>::new());
    assert_eq!(files(&server.store), before);
}

/// What is in the folder of the file the specs here describe, by name.
fn stored_names(server: &Server) -> Vec<String> {
    let Ok(entries) = std::fs::read_dir(prepared::key_dir(&server.store, &key())) else {
        return Vec::new();
    };
    let mut names: Vec<String> = entries
        .map(|e| e.unwrap().file_name().to_string_lossy().into_owned())
        .collect();
    names.sort();
    names
}

/// What can't be made is said before anything runs: this server's ffmpeg doesn't exist.
#[tokio::test]
async fn a_making_says_what_it_cannot_make() {
    let server = server(no_ffmpeg()).await;
    let m = &server.m;
    let spec = transcode_spec();
    let top = server.planned(&spec).await.remove(0);

    let unknown = m.make(&spec, &key(), "h264-144p-1k-noaudio").await;
    assert_eq!(
        unknown,
        Err(MakeError::NoSuchRendition("h264-144p-1k-noaudio".into()))
    );
    let mut with_text = transcode_spec();
    with_text.decision.burn = Some(Burn::TextStream { index: 3 });
    let burned = server.planned(&with_text).await.remove(0);
    assert_eq!(
        m.make(&with_text, &key(), &burned.id).await,
        Err(MakeError::NotPreparable(burned.id.clone()))
    );
    assert_eq!(stored_names(&server), Vec::<String>::new());

    // Without an ffmpeg nothing is made, and nothing is left under the rendition's name.
    let failed = m.make(&spec, &key(), &top.id).await;
    assert!(
        matches!(&failed, Err(MakeError::Failed(why)) if why.contains("cannot start ffmpeg")),
        "{failed:?}"
    );
    assert_eq!(stored_names(&server), [prepared::SOURCE_FILE]);
    assert_eq!(
        m.prepared_source(&key()).await,
        Some(Source {
            duration_ms: 600_000,
            last_frame_ms: None
        })
    );

    // What is there already isn't made again.
    let folder = server.prepare(&top);
    let before = files(&server.store);
    let made = m.make(&spec, &key(), &top.id).await.unwrap();
    assert_eq!((made.folder, made.was_there), (folder, true));
    assert_eq!(files(&server.store), before);

    // A server without a store has nowhere to put it.
    let config = TranscodeConfig {
        work_dir: server.work.clone(),
        ..no_ffmpeg()
    };
    let software = Software {
        preset: "ultrafast".into(),
    };
    let storeless = TranscodeManager::start(config, Arc::new(software))
        .await
        .unwrap();
    assert_eq!(
        storeless.make(&spec, &key(), &top.id).await,
        Err(MakeError::NoStore)
    );
    assert_eq!(storeless.prepared_source(&key()).await, None);
}

/// Tests in which an encoder runs: a script stands in for ffmpeg.
#[cfg(unix)]
mod with_a_stand_in {
    use super::*;
    use truckbed_transcode::hardware::CodecDepth;
    use truckbed_transcode::{EncoderKind, GpuCaps, Vaapi};

    const IDLE_FFMPEG: &str = concat!(env!("CARGO_MANIFEST_DIR"), "/tests/fixtures/idle-ffmpeg.sh");
    const NOTING_FFMPEG: &str = concat!(
        env!("CARGO_MANIFEST_DIR"),
        "/tests/fixtures/noting-ffmpeg.sh"
    );

    /// The first segment each run of `noting-ffmpeg.sh` was asked for.
    fn noted_runs(server: &Server) -> Vec<usize> {
        let text = std::fs::read_to_string(server.work.join("runs")).unwrap_or_default();
        text.lines()
            .map(|line| line.split_once(' ').unwrap().1.parse().unwrap())
            .collect()
    }

    /// The renditions of `planned` by the height of their picture; 0 for the copied one.
    fn by_height(planned: &[PlannedRendition], height: u32) -> &PlannedRendition {
        let of = |r: &PlannedRendition| match r.decision.video {
            VideoPlan::Copy => 0,
            VideoPlan::Encode { height, .. } => height,
        };
        planned.iter().find(|r| of(r) == height).unwrap()
    }

    fn ids(session: &Session) -> Vec<&str> {
        session.renditions().iter().map(|r| r.id.as_str()).collect()
    }

    /// Two slots on the server and one per user: prepared playbacks leave them free.
    #[tokio::test]
    async fn a_playback_of_a_prepared_video_takes_no_slot() {
        let two_slots = TranscodeConfig {
            ffmpeg_path: IDLE_FFMPEG.into(),
            max_cpu_transcodes: 2,
            max_transcodes_per_user: 1,
            abr_renditions: 1,
            ..Default::default()
        };
        let server = server(two_slots).await;
        let m = &server.m;
        let planned = server.planned(&transcode_spec()).await;
        server.prepare(&planned[0]);
        let by = |user_id| SessionSpec {
            user_id,
            ..transcode_spec()
        };
        for user in [1, 1, 2, 3] {
            let prepared = m.create_keyed(by(user), Some(&key())).await.unwrap();
            assert!(prepared.top().is_prepared());
        }

        // Conversions get the slots, all of them: one per user, two on the server.
        let converting = m.create(by(1)).await.expect("the user's slot is free");
        assert!(!converting.top().is_prepared());
        let own = m.create(by(1)).await;
        assert!(matches!(own, Err(SessionError::UserBusy(1))));
        m.create(by(2)).await.expect("the second slot is free");
        let third = m.create(by(3)).await;
        assert!(matches!(
            third,
            Err(SessionError::Busy(2, EncoderKind::Cpu))
        ));
        // Prepared playbacks start all the same, for anyone.
        for user in [1, 3] {
            m.create_keyed(by(user), Some(&key())).await.unwrap();
        }
        assert_eq!(m.list().await.len(), 8);
        m.stop_all().await;
    }

    /// Repackaging isn't conversion and goes on; of the qualities below it, the ones in the
    /// store are offered and the others, which would be converted, aren't.
    #[tokio::test(start_paused = true)]
    async fn with_conversion_off_a_copied_video_keeps_its_prepared_qualities() {
        let off = TranscodeConfig {
            ffmpeg_path: NOTING_FFMPEG.into(),
            max_cpu_transcodes: 0,
            segment_wait: Duration::from_secs(1),
            ..Default::default()
        };
        let server = server(off).await;
        let m = &server.m;
        let planned = server.planned(&remux_spec()).await;
        let heights = [0, 720, 480, 360].map(|height| by_height(&planned, height));
        let [copy, _, low, _] = heights;
        let all: Vec<&str> = planned.iter().map(|r| r.id.as_str()).collect();
        assert_eq!(
            heights.map(|r| r.id.as_str()).to_vec(),
            all,
            "the copy, then 720p, 480p and 360p"
        );
        let folder = server.prepare(low);
        let before = files(&server.store);
        assert_eq!(
            flags(&server.planned(&remux_spec()).await),
            [(false, true), (false, false), (true, true), (false, false)]
        );

        let session = m.create_keyed(remux_spec(), Some(&key())).await.unwrap();
        assert_eq!(ids(&session), [copy.id.as_str(), low.id.as_str()]);
        until("the copy's ffmpeg", async || noted_runs(&server) == [0]).await;

        // The player switches down: served from the store, with no other run.
        let lower = session.rendition(&low.id).unwrap().clone();
        assert!(lower.is_prepared());
        assert_eq!(lower.init_segment().await.unwrap(), folder.join("init.mp4"));
        for index in [0, 40, SEGMENTS - 1] {
            assert_eq!(
                lower.segment(index).await.unwrap(),
                folder.join(format!("{index}.m4s"))
            );
        }
        // And back up, far from where the copy's job is: that starts another one.
        let copied = session.top().segment(60).await;
        assert!(
            matches!(copied, Err(SessionError::Timeout)),
            "it writes nothing"
        );
        until("the copy's second run", async || {
            noted_runs(&server) == [0, 60]
        })
        .await;
        let info = lower.info().await;
        assert_eq!(
            (info.encoder.as_str(), info.active, info.segments_ready),
            ("prepared", false, SEGMENTS)
        );
        m.stop_all().await;
        assert_eq!(files(&server.store), before);

        // Without the store the copied video is offered alone, as without a key.
        let alone = m.create(remux_spec()).await.unwrap();
        assert_eq!(ids(&alone), [copy.id.as_str()]);
        m.stop_all().await;
    }

    /// Where the server converts, every quality is offered, and only the ones that aren't in
    /// the store get an encoder.
    #[tokio::test(start_paused = true)]
    async fn with_conversion_on_a_quality_that_is_not_prepared_is_made_while_it_plays() {
        let on = TranscodeConfig {
            ffmpeg_path: NOTING_FFMPEG.into(),
            max_cpu_transcodes: 1,
            segment_wait: Duration::from_secs(1),
            rendition_idle: Duration::from_secs(20),
            ..Default::default()
        };
        let server = server(on).await;
        let m = &server.m;
        let planned = server.planned(&remux_spec()).await;
        let low = by_height(&planned, 480);
        let lowest = by_height(&planned, 360);
        server.prepare(low);
        let session = m.create_keyed(remux_spec(), Some(&key())).await.unwrap();
        assert_eq!(ids(&session).len(), 4);
        until("the copy's ffmpeg", async || noted_runs(&server) == [0]).await;
        let another = async || {
            let other = m.create(transcode_spec()).await;
            if let Ok(other) = &other {
                m.stop(&other.id).await;
            }
            other.map(|_| ())
        };

        // On the prepared quality the playback holds no slot: another conversion starts.
        let prepared = session.rendition(&low.id).unwrap().clone();
        prepared.segment(10).await.unwrap();
        another().await.expect("the slot is free");
        let runs = noted_runs(&server).len();

        // On one that isn't prepared it converts, and holds the slot.
        let live = session.rendition(&lowest.id).unwrap().clone();
        let made = live.segment(10).await;
        assert!(
            matches!(made, Err(SessionError::Timeout)),
            "it writes nothing"
        );
        until("the lowest quality's ffmpeg", async || {
            noted_runs(&server).len() == runs + 1
        })
        .await;
        assert!(matches!(
            another().await,
            Err(SessionError::Busy(1, EncoderKind::Cpu))
        ));

        // Back on the prepared one for longer than the idle time: the slot is free again.
        for _ in 0..6 {
            sleep(Duration::from_secs(5)).await;
            prepared.segment(11).await.unwrap();
        }
        another().await.expect("the slot was given back");
        m.stop_all().await;
    }

    const FAILING_FFMPEG: &str = concat!(
        env!("CARGO_MANIFEST_DIR"),
        "/tests/fixtures/failing-ffmpeg.sh"
    );

    /// The process and the first segment of each run of `noting-ffmpeg.sh` that made
    /// something for the store: it notes them two folders above the one it runs in.
    fn noted_makings(server: &Server) -> Vec<(i32, usize)> {
        let text = std::fs::read_to_string(server.store.join("runs")).unwrap_or_default();
        text.lines()
            .map(|line| {
                let (pid, segment) = line.split_once(' ').unwrap();
                (pid.parse().unwrap(), segment.parse().unwrap())
            })
            .collect()
    }

    fn is_running(pid: i32) -> bool {
        nix::sys::signal::kill(nix::unistd::Pid::from_raw(pid), None).is_ok()
    }

    /// A making whose ffmpeg fails: the rendition has no folder, under any name.
    #[tokio::test]
    async fn a_making_that_fails_leaves_nothing() {
        let failing = TranscodeConfig {
            ffmpeg_path: FAILING_FFMPEG.into(),
            max_cpu_transcodes: 0,
            ..Default::default()
        };
        let server = server(failing).await;
        let spec = transcode_spec();
        let top = server.planned(&spec).await.remove(0);
        let failed = server.m.make(&spec, &key(), &top.id).await;
        assert!(
            matches!(&failed, Err(MakeError::Failed(why)) if why.contains("Invalid data found")),
            "{failed:?}"
        );
        assert_eq!(stored_names(&server), [prepared::SOURCE_FILE]);
        assert!(!server.planned(&spec).await[0].prepared);
        assert_eq!(server.session_folders(), Vec::<PathBuf>::new());
    }

    const BROKEN_CARD_FFMPEG: &str = concat!(
        env!("CARGO_MANIFEST_DIR"),
        "/tests/fixtures/broken-card-ffmpeg.sh"
    );

    /// What decoded and what encoded in each run of `broken-card-ffmpeg.sh` that made
    /// something for the store.
    fn tried(server: &Server) -> Vec<String> {
        let text = std::fs::read_to_string(server.store.join("runs")).unwrap_or_default();
        text.lines().map(str::to_owned).collect()
    }

    /// A making on a server whose graphics card fails on the video, and whose processor may
    /// convert: a playback goes on with the processor, a making fails. Its folder is named
    /// for how the card makes it, and what another encoder made never goes under that name.
    #[tokio::test]
    async fn a_making_does_not_go_on_with_another_encoder() {
        let root = tempfile::tempdir().unwrap();
        let (work, store) = (root.path().join("work"), root.path().join("store"));
        std::fs::create_dir(&store).unwrap();
        let config = TranscodeConfig {
            ffmpeg_path: BROKEN_CARD_FFMPEG.into(),
            work_dir: work.clone(),
            prepared_dir: Some(store.clone()),
            abr_renditions: 1,
            ..Default::default()
        };
        let decode = vec![CodecDepth {
            codec: "hevc".into(),
            bit_depth: 8,
        }];
        let card = Vaapi {
            device: "/dev/dri/renderD128".into(),
            caps: GpuCaps {
                decode,
                ..Default::default()
            },
            cpu_decode: false,
            decode_off: Vec::new(),
        };
        let software = Software {
            preset: "ultrafast".into(),
        };
        let m =
            TranscodeManager::start_with_fallback(config, Arc::new(card), Some(Arc::new(software)))
                .await
                .unwrap();
        let server = Server {
            m,
            work,
            store,
            _root: root,
        };
        let spec = transcode_spec();
        let top = server.planned(&spec).await.remove(0);
        // On the real clock, like the run that fails.
        let key = key();
        let making = server.m.make(&spec, &key, &top.id);
        let failed = tokio::time::timeout(Duration::from_secs(10), making)
            .await
            .expect("a making ends when its encoder fails");
        assert!(
            matches!(&failed, Err(MakeError::Failed(why)) if why.contains("VAAPI")),
            "{failed:?}"
        );
        assert_eq!(tried(&server), ["card card"]);
        assert_eq!(stored_names(&server), [prepared::SOURCE_FILE]);
    }

    /// A making that is interrupted: its caller stops waiting, or its ffmpeg hangs. The
    /// encoder stops, and the rendition has no folder.
    #[tokio::test(start_paused = true)]
    async fn a_making_that_is_interrupted_leaves_nothing() {
        let hanging = TranscodeConfig {
            ffmpeg_path: NOTING_FFMPEG.into(),
            max_cpu_transcodes: 0,
            ..Default::default()
        };
        let server = server(hanging).await;
        let m = &server.m;
        let spec = transcode_spec();
        let top = server.planned(&spec).await.remove(0);
        let nothing_left = async |what: &str| {
            // The encoder gets a moment to go before its folder does, on the test's clock.
            sleep(Duration::from_secs(1)).await;
            until(what, async || {
                stored_names(&server) == [prepared::SOURCE_FILE]
            })
            .await;
            assert!(!server.planned(&spec).await[0].prepared, "{what}");
        };

        // The caller gives up after a minute.
        let key = key();
        let making = m.make(&spec, &key, &top.id);
        let given_up = tokio::time::timeout(Duration::from_secs(60), making).await;
        assert!(given_up.is_err(), "it was still being made");
        let runs = noted_makings(&server);
        assert_eq!(runs.len(), 1);
        assert_eq!(runs[0].1, 0, "it is made from the first segment on");
        nothing_left("given up").await;
        until("its encoder to stop", async || !is_running(runs[0].0)).await;

        // Nobody gives up: an encoder that writes nothing is waited for, and then stopped.
        let waited = tokio::time::Instant::now();
        let failed = m.make(&spec, &key, &top.id).await;
        assert_eq!(
            failed,
            Err(MakeError::Failed(
                "timed out waiting for the encoder".into()
            ))
        );
        assert!(waited.elapsed() >= Duration::from_secs(30 * 60));
        let runs = noted_makings(&server);
        assert_eq!(runs.len(), 2);
        nothing_left("timed out").await;
        until("its encoder to stop", async || !is_running(runs[1].0)).await;
    }

    /// Makings asked for at the same time: one runs at a time, and two of the same rendition
    /// are one making.
    #[tokio::test(start_paused = true)]
    async fn one_rendition_is_made_at_a_time_and_none_twice() {
        let hanging = TranscodeConfig {
            ffmpeg_path: NOTING_FFMPEG.into(),
            max_cpu_transcodes: 0,
            ..Default::default()
        };
        let server = server(hanging).await;
        let spec = transcode_spec();
        let planned = server.planned(&spec).await;
        let (top, low) = (planned[0].id.clone(), planned[1].id.clone());
        let make = |rendition: String| {
            let (m, spec) = (server.m.clone(), spec.clone());
            tokio::spawn(async move { m.make(&spec, &key(), &rendition).await })
        };
        let first = make(top.clone());
        until("the first encoder", async || {
            noted_makings(&server).len() == 1
        })
        .await;
        let same = make(top);
        let other = make(low);

        // Well into the first making: its twin and the other rendition have started nothing.
        sleep(Duration::from_secs(20 * 60)).await;
        let runs = noted_makings(&server);
        assert_eq!(runs.len(), 1, "{runs:?}");
        assert!(is_running(runs[0].0));

        // The first one's encoder never writes: both callers get that answer, and then the
        // other rendition has its turn.
        let timed_out = Err(MakeError::Failed(
            "timed out waiting for the encoder".into(),
        ));
        assert_eq!(first.await.unwrap(), timed_out);
        assert_eq!(same.await.unwrap(), timed_out);
        until("the other rendition's encoder", async || {
            noted_makings(&server).len() == 2
        })
        .await;
        until("the first encoder to stop", async || !is_running(runs[0].0)).await;
        assert_eq!(other.await.unwrap(), timed_out);
        assert_eq!(noted_makings(&server).len(), 2, "no third encoder");
    }
}

/// Real ffmpeg against the sample media, as in `ffmpeg.rs`: `TRUCKBED_SAMPLE_MEDIA` points at
/// it, and `dev/truckbed check` runs these.
mod with_ffmpeg {
    use super::*;
    use truckbed_core::model::StreamKind;
    use truckbed_library::Prober;
    use truckbed_transcode::decision::{self, ClientCapabilities, Request};
    use truckbed_transcode::session::Rendition;
    use truckbed_transcode::{mp4, tail};

    fn sample(rel: &str) -> PathBuf {
        let root = std::env::var("TRUCKBED_SAMPLE_MEDIA")
            .expect("TRUCKBED_SAMPLE_MEDIA points at the sample media (dev/truckbed gen-media)");
        Path::new(&root).join(rel)
    }

    /// The playback of `path` on a client with `caps`, as the playback route starts it.
    async fn spec_of(path: &Path, caps: &ClientCapabilities, req: Request) -> SessionSpec {
        let prober = Prober::new("ffprobe");
        let probe = prober.probe(path).await.unwrap();
        let keyframes = prober
            .keyframes(path, Duration::from_secs(60))
            .await
            .unwrap();
        let file = truckbed_db::media::MediaFile {
            id: 1,
            item_id: 1,
            path: path.to_string_lossy().into_owned(),
            size: 0,
            mtime_ms: 0,
            container: probe.container.clone(),
            duration_ms: probe.duration_ms,
            bitrate: probe.bitrate,
            probed_at: Some(1),
            probe_error: None,
            keyframes_at: Some(1),
        };
        let streams = probe.streams;
        let req = Request {
            has_keyframes: true,
            ..req
        };
        let d = decision::decide(&file, &streams, caps, &req).unwrap();
        let video = streams
            .iter()
            .find(|s| s.kind == Some(StreamKind::Video))
            .unwrap();
        let audio = streams
            .iter()
            .find(|s| Some(s.index) == d.audio_index)
            .and_then(|s| s.codec.clone());
        let duration_ms = file.duration_ms.unwrap();
        SessionSpec {
            user_id: 1,
            item_id: 1,
            file_id: 1,
            input: path.to_path_buf(),
            decision: d,
            start_ms: 0,
            duration_ms,
            last_frame_ms: tail::last_frame_ms(&prober, path, duration_ms).await,
            keyframes_ms: Some(keyframes),
            seeks_by_position: decision::seeks_by_position(file.container.as_deref()),
            source_width: video.width.unwrap() as u32,
            source_height: video.height.unwrap() as u32,
            source_codec: video.codec.clone().unwrap(),
            source_bit_depth: video.bit_depth.unwrap_or(8) as u32,
            source_audio_codec: audio,
            frame_rate: video.frame_rate,
            source_bitrate: file.bitrate.map(|b| b as u64),
            source_hdr: video.hdr.is_some(),
            codec_switch: true,
        }
    }

    /// Where each track of each segment of a rendition starts, in the track's own ticks, as
    /// the files in `folder` say; with the bytes of the init segment.
    fn starts_in(folder: &Path, segments: usize) -> (Vec<u8>, Vec<Vec<(u32, u64)>>) {
        let init = std::fs::read(folder.join("init.mp4")).unwrap();
        let tracks = mp4::parse_init(&init);
        let starts = (0..segments)
            .map(|index| {
                let segment = std::fs::read(folder.join(format!("{index}.m4s"))).unwrap();
                let times = mp4::decode_times(&segment);
                let first = |track: &mp4::Track| {
                    *times
                        .iter()
                        .find(|(id, _)| *id == track.id)
                        .unwrap_or_else(|| panic!("segment {index} has no track {}", track.id))
                };
                tracks.iter().map(first).collect()
            })
            .collect();
        (init, starts)
    }

    /// Where each segment starts on the playlist's timeline, in ms: its video's first frame.
    fn in_ms(init: &[u8], starts: &[Vec<(u32, u64)>]) -> Vec<i64> {
        let tracks = mp4::parse_init(init);
        let video = tracks.iter().position(mp4::Track::is_video).unwrap();
        let offset_ms = truckbed_transcode::command::MEDIA_TIME_OFFSET_MS;
        starts
            .iter()
            .map(|tracks_of| {
                let ticks = tracks_of[video].1 as i64;
                ticks * 1000 / i64::from(tracks[video].timescale) - offset_ms
            })
            .collect()
    }

    /// Asks a live session's rendition for its segments in this `order`, and reads them back.
    async fn played(r: &Arc<Rendition>, order: &[usize]) -> (Vec<u8>, Vec<Vec<(u32, u64)>>) {
        r.init_segment().await.unwrap();
        for &index in order {
            r.segment(index).await.unwrap();
        }
        starts_in(r.dir(), r.plan.len())
    }

    /// Settings of a server that keeps every segment it makes, so a whole rendition can be
    /// read back.
    fn keeping() -> TranscodeConfig {
        let long = Duration::from_secs(1_000_000);
        TranscodeConfig {
            segment_wait: Duration::from_secs(60),
            throttle_ahead: long,
            keep_behind: long,
            rendition_idle: long,
            ..Default::default()
        }
    }

    /// Makes the renditions `picks` of `spec`'s ladder (the first is the playback's own) on
    /// a server that converts nothing while it plays, and plays them on a server that has no
    /// ffmpeg at all. Each is then held against what live sessions of the same request serve:
    /// one that starts at the beginning, and one whose player asks for a late segment first
    /// and goes backwards from there, a job at a time.
    ///
    /// A job stamps its segments from the point it started at, so segments of different jobs
    /// agree on where each one starts to within `tolerance_ms(pick)`, not to the tick.
    async fn made_played_and_compared(
        what: &str,
        spec: SessionSpec,
        picks: &[usize],
        tolerance_ms: impl Fn(usize) -> i64,
    ) {
        let off = TranscodeConfig {
            max_cpu_transcodes: 0,
            max_gpu_transcodes: 0,
            ..Default::default()
        };
        let maker = server(off.clone()).await;
        let size = std::fs::metadata(&spec.input).unwrap().len();
        let key = Key::for_file(&spec.input, size).unwrap();
        let planned = maker.m.renditions(&spec, Some(&key)).await.unwrap();
        let minutes = spec.duration_ms as f64 / 60_000.0;
        let mut folders = Vec::new();
        for &pick in picks {
            let rendition = &planned[pick];
            assert!(!rendition.prepared);
            let started = std::time::Instant::now();
            let made = maker.m.make(&spec, &key, &rendition.id).await.unwrap();
            let took = started.elapsed();
            assert!(!made.was_there);
            let made_files = files(&made.folder);
            let bytes: usize = made_files.values().map(Vec::len).sum();
            println!(
                "{what}: made {} in {took:.1?}: {} files, {bytes} bytes, {:.1} MB per minute of video",
                rendition.id,
                made_files.len(),
                bytes as f64 / 1e6 / minutes
            );
            let again = maker.m.make(&spec, &key, &rendition.id).await.unwrap();
            assert_eq!((again.was_there, &again.folder), (true, &made.folder));
            assert_eq!(files(&made.folder), made_files);
            folders.push(made.folder);
        }
        // The folders have their names, and nothing else is left: no job's own files.
        let dir = prepared::key_dir(&maker.store, &key);
        let mut names: Vec<String> = std::fs::read_dir(&dir)
            .unwrap()
            .map(|e| e.unwrap().file_name().to_string_lossy().into_owned())
            .collect();
        names.sort();
        let mut expected: Vec<String> = picks
            .iter()
            .map(|&pick| prepared::folder_name(&planned[pick].id, &planned[pick].recipe))
            .chain([prepared::SOURCE_FILE.to_owned()])
            .collect();
        expected.sort();
        assert_eq!(names, expected);
        assert_eq!(maker.session_folders(), Vec::<PathBuf>::new());
        let before = files(&maker.store);

        // A server that converts nothing and can start no ffmpeg plays them, from the facts
        // the store holds of the file.
        let player = maker
            .beside(TranscodeConfig {
                ffmpeg_path: "/nonexistent/ffmpeg".into(),
                ..off
            })
            .await;
        let facts = player.m.prepared_source(&key).await.unwrap();
        assert_eq!(
            (facts.duration_ms, facts.last_frame_ms),
            (spec.duration_ms, spec.last_frame_ms)
        );
        let from_facts = SessionSpec {
            duration_ms: facts.duration_ms,
            last_frame_ms: facts.last_frame_ms,
            ..spec.clone()
        };
        let session = player
            .m
            .create_keyed(from_facts, Some(&key))
            .await
            .expect("no encoder is needed");
        let offered: Vec<&str> = session.renditions().iter().map(|r| r.id.as_str()).collect();
        let made: Vec<&str> = picks.iter().map(|&p| planned[p].id.as_str()).collect();
        assert_eq!(offered, made, "the prepared qualities, and no other");
        let master = session.master_playlist().await.unwrap();
        assert_eq!(
            master.matches("/index.m3u8").count(),
            picks.len(),
            "{master}"
        );
        assert!(master.contains("CODECS=\"avc1."), "{master}");
        let segments = session.plan.len();
        for (r, folder) in session.renditions().iter().zip(&folders) {
            assert_eq!(r.media_playlist().matches(".m4s").count(), segments);
            assert_eq!(r.init_segment().await.unwrap(), folder.join("init.mp4"));
            for index in 0..segments {
                let path = r.segment(index).await.unwrap();
                assert_eq!(path, folder.join(format!("{index}.m4s")));
                assert!(std::fs::metadata(&path).unwrap().len() > 0);
            }
            let info = r.info().await;
            assert_eq!(
                (info.encoder.as_str(), info.active, info.segments_ready),
                ("prepared", false, segments)
            );
        }
        player.m.stop_all().await;
        assert_eq!(
            files(&player.store),
            before,
            "playing changed nothing there"
        );

        // Against live sessions of the same request, on a server that converts as it plays.
        let live = server(keeping()).await;
        let plan: Vec<i64> = (0..segments).map(|i| session.plan.start_ms(i)).collect();
        println!("{what}: {segments} segments, planned at {plan:?}");
        for (&pick, folder) in picks.iter().zip(&folders) {
            let id = &planned[pick].id;
            let (init, prepared) = starts_in(folder, segments);
            let prepared_ms = in_ms(&init, &prepared);

            // From the beginning, in order: the same segments, to the tick.
            let from_start = live.m.create(spec.clone()).await.unwrap();
            assert_eq!(from_start.plan.len(), segments);
            let r = from_start.rendition(id).unwrap().clone();
            let in_order: Vec<usize> = (0..segments).collect();
            let (live_init, live_starts) = played(&r, &in_order).await;
            assert_eq!(mp4::parse_init(&live_init), mp4::parse_init(&init), "{id}");
            assert_eq!(live_starts, prepared, "{id}");
            live.m.stop_all().await;

            // A late segment first, then backwards: a job each.
            let late = if segments > 2 {
                segments - 2
            } else {
                segments - 1
            };
            let late_first = SessionSpec {
                start_ms: session.plan.start_ms(late) + 1,
                ..spec.clone()
            };
            let from_late = live.m.create(late_first).await.unwrap();
            assert_eq!(from_late.plan.len(), segments);
            let r = from_late.rendition(id).unwrap().clone();
            let mut order = vec![late];
            order.extend((0..segments).rev().filter(|index| *index != late));
            let (late_init, late_starts) = played(&r, &order).await;
            let late_ms = in_ms(&late_init, &late_starts);
            println!(
                "{what}: {id}: prepared at {prepared_ms:?}, live from segment {late} at \
                 {late_ms:?}; init segments equal: {}",
                late_init == init
            );
            assert_eq!(mp4::parse_init(&late_init), mp4::parse_init(&init), "{id}");
            for index in 0..segments {
                let (made, live) = (prepared_ms[index], late_ms[index]);
                assert!(
                    (made - live).abs() <= tolerance_ms(pick),
                    "{id}: segment {index} starts at {made} ms prepared and at {live} ms live"
                );
                assert_eq!(
                    (r.plan.nearest_index(made), r.plan.nearest_index(live)),
                    (index, index),
                    "{id}: both are the plan's segment {index}"
                );
            }
            live.m.stop_all().await;
        }
    }

    /// How long a frame of `spec`'s video lasts, in ms, rounded up.
    fn frame_ms(spec: &SessionSpec) -> i64 {
        (1000.0 / spec.frame_rate.unwrap()).ceil() as i64
    }

    #[tokio::test]
    #[ignore = "needs TRUCKBED_SAMPLE_MEDIA (dev/truckbed check sets it)"]
    async fn a_converted_quality_made_ahead_is_what_a_live_session_serves() {
        let path = sample("movies/Test Pattern One (2024)/Test Pattern One (2024).mkv");
        let caps = ClientCapabilities {
            max_height: Some(480),
            ..Default::default()
        };
        let spec = spec_of(&path, &caps, Request::default()).await;
        assert_eq!(spec.decision.mode, PlayMode::Transcode);
        assert!(
            matches!(spec.decision.video, VideoPlan::Encode { height: 480, .. }),
            "{:?}",
            spec.decision.video
        );
        // A converted job starts counting at the frame it starts with, which the file shows
        // up to a frame later than the segment's planned start.
        let frame = frame_ms(&spec);
        made_played_and_compared("converted 480p", spec, &[0], |_| frame).await;
    }

    #[tokio::test]
    #[ignore = "needs TRUCKBED_SAMPLE_MEDIA (dev/truckbed check sets it)"]
    async fn a_copied_video_made_ahead_is_what_a_live_session_serves() {
        for clip in [
            "movies/Test Pattern One (2024)/Test Pattern One (2024).mkv",
            "conversion/long-sound.mkv",
        ] {
            let caps = ClientCapabilities::default();
            let spec = spec_of(&sample(clip), &caps, Request::default()).await;
            assert_eq!(
                (spec.decision.mode, &spec.decision.video),
                (PlayMode::Remux, &VideoPlan::Copy),
                "{clip}"
            );
            // The copy, and the lowest quality under it, which is cut at the copy's keyframes.
            let ladder = server(no_ffmpeg()).await.planned(&spec).await;
            assert!(ladder.len() > 1, "{clip}: {ladder:?}");
            let lowest = ladder.len() - 1;
            // A copy's job that starts late seeks 1 ms past its keyframe. A converted one
            // counts from the frame it starts with, and the first job from the file's first
            // frame, which the keyframes show a little after 0.
            let first_keyframe = spec.keyframes_ms.as_ref().unwrap()[0];
            let converted = frame_ms(&spec) + first_keyframe;
            let what = format!("copied {}", Path::new(clip).file_name().unwrap().display());
            made_played_and_compared(&what, spec, &[0, lowest], |pick| match pick {
                0 => 1,
                _ => converted,
            })
            .await;
        }
    }
}
