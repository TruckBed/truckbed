//! Renditions made ahead of time ([`truckbed_transcode::prepared`]): a session serves what it
//! finds finished in the store without an encoder or a conversion slot, and deletes nothing
//! there.
//!
//! The store's folders are written by hand here (`fixtures/store.rs`), and the servers' ffmpeg
//! doesn't exist, so a job that starts shows as an error. Where a job has to run, a script
//! stands in for ffmpeg, as in `idle.rs`.

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::Duration;

use tokio::time::sleep;
use truckbed_transcode::decision::{AudioPlan, Burn, Decision, PlayMode, Reason, VideoPlan};
use truckbed_transcode::prepared::{self, Key};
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

/// Tests in which an encoder runs: a script stands in for ffmpeg.
#[cfg(unix)]
mod with_a_stand_in {
    use super::*;
    use truckbed_transcode::EncoderKind;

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
}
