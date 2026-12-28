//! Playing from the store of prepared qualities (`transcoding.prepared_dir`).
//!
//! The store is filled by the transcode manager's own `make`, with real ffmpeg, from the
//! session the playback route would ask for: both sides get it from
//! [`truckbed_api::stream_plan`]. The servers that play from it convert nothing and have no
//! ffmpeg, so an encoder that started would show as an error.

use std::io::Write;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use axum::Router;
use axum::http::StatusCode;
use serde_json::{Value, json};
use truckbed_api::AppState;
use truckbed_api::stream_plan::{self, Counted};
use truckbed_db::{media, sqlx};
use truckbed_library::Prober;
use truckbed_transcode::decision::{BurnSource, ClientCapabilities};
use truckbed_transcode::subtitles::SubtitleKey;
use truckbed_transcode::{Software, TranscodeConfig, TranscodeManager, prepared, tail};

use crate::common::{Harness, Resp, direct, movie};

/// 1080p H.264 in Matroska with two audio tracks: 20 s, a keyframe every 250 frames.
const PATTERN: &str = "movies/Test Pattern One (2024)/Test Pattern One (2024).mkv";
/// 720p H.264 with a text subtitle (stream 2) and an image subtitle (stream 3).
const SUBTITLED: &str = "movies/Subtitle Test (2022)/Subtitle Test (2022).mkv";

fn sample(clip: &str) -> PathBuf {
    let samples = std::env::var("TRUCKBED_SAMPLE_MEDIA")
        .expect("TRUCKBED_SAMPLE_MEDIA points at the sample media (dev/truckbed gen-media)");
    Path::new(&samples).join(clip)
}

/// The servers' encoder, and the one that fills the store: a folder's name follows it.
fn encoder() -> Arc<Software> {
    Arc::new(Software {
        preset: "ultrafast".into(),
    })
}

/// A store of prepared qualities, and what fills it.
struct Store {
    maker: TranscodeManager,
    dir: tempfile::TempDir,
}

impl Store {
    /// An empty store. Its maker has the real ffmpeg, and converts nothing while it plays
    /// either: making a rendition takes none of a server's conversions.
    async fn new() -> Self {
        let dir = tempfile::tempdir().unwrap();
        std::fs::create_dir(dir.path().join("store")).unwrap();
        let config = TranscodeConfig {
            work_dir: dir.path().join("work"),
            prepared_dir: Some(dir.path().join("store")),
            max_cpu_transcodes: 0,
            max_gpu_transcodes: 0,
            ..Default::default()
        };
        let maker = TranscodeManager::start(config, encoder()).await.unwrap();
        Self { maker, dir }
    }

    fn path(&self) -> PathBuf {
        self.dir.path().join("store")
    }

    /// A server that reads this store, converts `conversions` videos at once and runs
    /// `ffmpeg`.
    async fn server(&self, conversions: usize, ffmpeg: &str) -> Harness {
        let harness = Harness::builder()
            .conversions_at_once(conversions)
            .ffmpeg(ffmpeg);
        with_store(harness.build().await, self.path()).await
    }

    /// A server that reads this store, converts nothing and has no ffmpeg.
    async fn player(&self) -> Harness {
        self.server(0, "/nonexistent/ffmpeg").await
    }

    /// Makes the renditions `picks` (all of them without) of the ladder that the playback
    /// request `body` for `item` leads to, as the server `h` would plan it once they are
    /// there. Returns their folders' names, best first.
    async fn make(&self, h: &Harness, item: i64, body: &Value, picks: Option<&[usize]>) -> Made {
        let db = &h.state.db;
        let file = media::files_for_item(db, item).await.unwrap().remove(0);
        let streams = media::streams(db, file.id).await.unwrap();
        let keyframes = media::keyframes(db, file.id).await.unwrap();
        let source = stream_plan::Source {
            file: &file,
            streams: &streams,
            keyframes: keyframes.as_deref(),
        };
        let capabilities: ClientCapabilities =
            serde_json::from_value(body["capabilities"].clone()).unwrap();
        let burn_subtitle = body["burnSubtitle"].as_str().map(|key| {
            let Some(SubtitleKey::Stream(index)) = SubtitleKey::parse(key) else {
                panic!("{key} names no stream of the file");
            };
            BurnSource::Stream(index)
        });
        let asked = stream_plan::Asked {
            capabilities: &capabilities,
            audio_stream_index: body["audioStreamIndex"].as_i64().map(|i| i as i32),
            burn_subtitle,
            subtitle_offset_ms: body["subtitleOffsetMs"].as_i64().unwrap_or(0),
            preferred_max_height: body["preferredMaxHeight"].as_u64().map(|h| h as u32),
            force_transcode: body["forceTranscode"] == true,
        };
        let key = stream_plan::key(&file).unwrap();
        // The file's facts: the store's own once it has them, as for a playback.
        let ends = match self.maker.prepared_source(&key).await {
            Some(ends) => ends,
            None => {
                let duration_ms = stream_plan::duration_ms(&file, None).unwrap();
                let prober = Prober::new("ffprobe");
                let path = Path::new(&file.path);
                prepared::Source {
                    duration_ms,
                    last_frame_ms: tail::last_frame_ms(&prober, path, duration_ms).await,
                }
            }
        };
        let folder = stream_plan::Folder::new(&self.maker, key.clone(), ends);
        // The harness's servers: no height limit, no card, no bitrate limit for remote streams.
        let server = stream_plan::Server::default();
        let start = stream_plan::Start::default();
        let adaptive = body["adaptive"] == true;
        let stored = folder
            .plan(source, &asked, adaptive, &server, &start, Counted::All)
            .await
            .unwrap();
        let session = stored.session.expect("the request isn't played as it is");
        let mut made = Made {
            key: key.to_string(),
            folders: Vec::new(),
            ids: Vec::new(),
        };
        for (index, rendition) in session.renditions.iter().enumerate() {
            if picks.is_some_and(|picks| !picks.contains(&index)) {
                continue;
            }
            let id = &rendition.id;
            self.maker.make(&session.spec, &key, id).await.unwrap();
            let name = prepared::folder_name(id, &rendition.recipe);
            made.folders.push(name);
            made.ids.push(id.clone());
        }
        made
    }
}

/// What [`Store::make`] made for one request.
struct Made {
    /// The file's key in the store.
    key: String,
    /// The renditions' folders there, best first.
    folders: Vec<String>,
    /// Their ids, as a playback's URLs name them.
    ids: Vec<String>,
}

/// `h` with its transcode manager reading `store`, set up as it was otherwise.
async fn with_store(mut h: Harness, store: PathBuf) -> Harness {
    // The router holds the state too.
    h.app = Router::new();
    let mut state = Arc::into_inner(h.state.0).expect("nothing else uses the state yet");
    let config = TranscodeConfig {
        prepared_dir: Some(store),
        ..state.transcoder.config().clone()
    };
    state.transcoder = TranscodeManager::start(config, encoder()).await.unwrap();
    h.state = AppState(Arc::new(state));
    h.app = truckbed_api::router(h.state.clone());
    h
}

/// A movie whose file is the sample `clip`, with what a scan and the library index store of
/// it: its size, its analysis and its keyframes.
async fn indexed(h: &Harness, title: &str, clip: &str) -> i64 {
    let clip = sample(clip);
    let (_, film) = movie(h, title).await;
    let size = std::fs::metadata(&clip).unwrap().len() as i64;
    let file = sqlx::query_scalar(
        "UPDATE media_files SET path = ?, size = ? WHERE item_id = ? RETURNING id",
    )
    .bind(clip.to_str().unwrap())
    .bind(size)
    .bind(film)
    .fetch_one(h.state.db.pool())
    .await
    .unwrap();
    let prober = Prober::new("ffprobe");
    let probe = prober.probe(&clip).await.unwrap();
    media::set_probe(&h.state.db, file, &probe).await.unwrap();
    let limit = Duration::from_secs(60);
    let keyframes = prober.keyframes(&clip, limit).await.unwrap();
    media::set_keyframes(&h.state.db, file, &keyframes)
        .await
        .unwrap();
    film
}

/// Asks to play `item` as `body` says.
async fn ask(h: &Harness, token: &str, item: i64, body: &Value) -> Resp {
    let uri = format!("/api/v1/items/{item}/playback");
    h.post(&uri, Some(token), body.clone()).await
}

/// Fetches everything a started playback offers: its master playlist, and each rendition's
/// playlist, init segment and segments. Every one has to answer 200 with something in it.
/// Returns the renditions' ids, as the master playlist lists them.
async fn fetch_all(h: &Harness, token: &str, info: &Value) -> Vec<String> {
    let get = async |uri: &str| {
        let answer = h.get(uri, Some(token)).await;
        assert_eq!(answer.status, StatusCode::OK, "{uri}: {}", answer.text());
        assert!(!answer.body.is_empty(), "{uri} is empty");
        answer
    };
    let session = info["sessionId"].as_str().unwrap();
    let master = get(info["url"].as_str().unwrap()).await.text();
    let renditions: Vec<String> = master
        .lines()
        .filter_map(|line| line.strip_suffix("/index.m3u8"))
        .map(str::to_owned)
        .collect();
    assert!(!renditions.is_empty(), "{master}");
    for rendition in &renditions {
        let folder = format!("/api/v1/playback/{session}/{rendition}");
        let playlist = get(&format!("{folder}/index.m3u8")).await.text();
        let segments: Vec<&str> = playlist
            .lines()
            .filter(|line| line.ends_with(".m4s"))
            .collect();
        assert!(!segments.is_empty(), "{playlist}");
        get(&format!("{folder}/init.mp4")).await;
        for segment in segments {
            get(&format!("{folder}/{segment}")).await;
        }
    }
    renditions
}

/// Every playback in progress, as the admin's Activity page gets it.
async fn playing(h: &Harness, admin: &str) -> Value {
    h.get("/api/v1/playback", Some(admin)).await.json_ok()
}

/// The refusal of a playback that needs a conversion nobody made.
#[track_caller]
fn assert_conversion_off(answer: &Resp) {
    let error = answer.json_at(StatusCode::UNPROCESSABLE_ENTITY);
    assert_eq!(error["code"], "conversion_off", "{error}");
}

/// What the server logs on this thread while this lives, a line per event.
struct Logged {
    text: Arc<Mutex<Vec<u8>>>,
    _guard: tracing::subscriber::DefaultGuard,
}

/// Writes a log line to the buffer it shares with [`Logged`].
struct Line(Arc<Mutex<Vec<u8>>>);

impl Write for Line {
    fn write(&mut self, bytes: &[u8]) -> std::io::Result<usize> {
        self.0.lock().unwrap().extend_from_slice(bytes);
        Ok(bytes.len())
    }

    fn flush(&mut self) -> std::io::Result<()> {
        Ok(())
    }
}

impl Logged {
    fn start() -> Self {
        let text = Arc::new(Mutex::new(Vec::new()));
        let buffer = text.clone();
        let subscriber = tracing_subscriber::fmt()
            .with_ansi(false)
            .with_writer(move || Line(buffer.clone()))
            .finish();
        let _guard = tracing::subscriber::set_default(subscriber);
        Self { text, _guard }
    }

    /// The lines logged since the last call that say a playback was refused.
    fn refusals(&self) -> Vec<String> {
        let text = std::mem::take(&mut *self.text.lock().unwrap());
        let text = String::from_utf8(text).unwrap();
        let refused = text.lines().filter(|l| l.contains("playback refused"));
        refused.map(str::to_owned).collect()
    }
}

/// A browser that plays H.264 and AAC in MP4, limited to 480 lines: the pattern is converted.
fn at_480p() -> Value {
    let mut body = direct();
    body["capabilities"]["maxHeight"] = json!(480);
    body
}

#[tokio::test]
#[ignore = "needs TRUCKBED_SAMPLE_MEDIA (dev/truckbed check sets it)"]
async fn a_server_that_converts_nothing_plays_a_prepared_quality() {
    let store = Store::new().await;
    let h = store.player().await;
    let admin = h.admin().await;
    let film = indexed(&h, "Pattern", PATTERN).await;
    let body = at_480p();

    // Not there yet: refused, as on a server without a store.
    assert_conversion_off(&ask(&h, &admin, film, &body).await);
    assert_eq!(playing(&h, &admin).await, json!([]));

    let made = store.make(&h, film, &body, Some(&[0])).await;
    let info = ask(&h, &admin, film, &body).await.json_ok();
    assert_eq!(info["mode"], "transcode", "{info}");
    assert_eq!(info["video"]["height"], 480, "{info}");
    assert_eq!(info["encoder"], "prepared", "{info}");
    assert_eq!(fetch_all(&h, &admin, &info).await, made.ids);

    let activity = playing(&h, &admin).await;
    assert_eq!(activity.as_array().unwrap().len(), 1, "{activity}");
    let session = &activity[0];
    assert_eq!(session["id"], info["sessionId"], "{session}");
    assert_eq!(session["encoder"], "prepared", "{session}");
    let rendition = &session["renditions"][0];
    assert_eq!(rendition["encoder"], "prepared", "{session}");
    assert_eq!(rendition["active"], false, "no encoder runs: {session}");
    assert_eq!(
        rendition["segmentsReady"], session["segmentCount"],
        "{session}"
    );
    // Nothing was written beside the store: the session has no folder of its own.
    let transcodes = h.state.transcoder.config().work_dir.clone();
    let sessions = std::fs::read_dir(&transcodes).unwrap().count();
    assert_eq!(sessions, 0, "{}", transcodes.display());
    h.state.transcoder.stop_all().await;
}

/// A client that plays the pattern's file as it is: Matroska, H.264 and AAC.
fn plays_matroska() -> Value {
    json!({"capabilities": {"containers": ["mkv"], "videoCodecs": ["h264"], "audioCodecs": ["aac"]}})
}

/// A player that keeps running out of buffer asks for qualities to switch between. A server
/// that converts nothing has them only as far as they were made ahead of time.
#[tokio::test]
#[ignore = "needs TRUCKBED_SAMPLE_MEDIA (dev/truckbed check sets it)"]
async fn qualities_to_switch_between_are_offered_once_two_are_prepared() {
    let store = Store::new().await;
    let h = store.player().await;
    let admin = h.admin().await;
    let film = indexed(&h, "Pattern", PATTERN).await;
    let mut body = plays_matroska();
    body["adaptive"] = json!(true);

    // The repackaged video alone: nothing to switch to, so the file plays as it is, as on
    // a server set to one rendition per playback.
    let top = store.make(&h, film, &body, Some(&[0])).await;
    assert!(top.ids[0].starts_with("copy-"), "{:?}", top.ids);
    let info = ask(&h, &admin, film, &body).await.json_ok();
    assert_eq!(info["mode"], "direct", "{info}");

    // With one quality below it: those two, and both from the store.
    let lower = store.make(&h, film, &body, Some(&[2])).await;
    let info = ask(&h, &admin, film, &body).await.json_ok();
    assert_eq!(info["mode"], "remux", "{info}");
    assert_eq!(info["reasons"], json!(["adaptive_requested"]), "{info}");
    assert_eq!(info["encoder"], Value::Null, "the video is copied: {info}");
    let offered = fetch_all(&h, &admin, &info).await;
    assert_eq!(offered, [top.ids[0].clone(), lower.ids[0].clone()]);
    let activity = playing(&h, &admin).await;
    let session = activity
        .as_array()
        .unwrap()
        .iter()
        .find(|s| s["id"] == info["sessionId"])
        .unwrap_or_else(|| panic!("{activity}"));
    for rendition in session["renditions"].as_array().unwrap() {
        assert_eq!(rendition["encoder"], "prepared", "{session}");
    }

    // With all of them.
    let all = store.make(&h, film, &body, None).await;
    assert!(all.ids.len() > 2, "{:?}", all.ids);
    let info = ask(&h, &admin, film, &body).await.json_ok();
    assert_eq!(fetch_all(&h, &admin, &info).await, all.ids);

    // The same request without the wish: the file as it is, whatever the store holds.
    let info = ask(&h, &admin, film, &plays_matroska()).await.json_ok();
    assert_eq!(info["mode"], "direct", "{info}");
    h.state.transcoder.stop_all().await;
}

/// Without a store, and with one that holds nothing of the file, a server that converts
/// nothing answers the wish for qualities as it always did: with the one it has.
#[tokio::test]
#[ignore = "needs TRUCKBED_SAMPLE_MEDIA (dev/truckbed check sets it)"]
async fn without_prepared_qualities_there_is_one_to_offer() {
    let store = Store::new().await;
    for (what, h) in [
        ("no store", without_conversion().await),
        ("an empty store", store.server(0, "ffmpeg").await),
    ] {
        let admin = h.admin().await;
        let film = indexed(&h, "Pattern", PATTERN).await;
        let mut body = direct();
        body["adaptive"] = json!(true);
        let info = ask(&h, &admin, film, &body).await.json_ok();
        assert_eq!(info["mode"], "remux", "{what}: {info}");
        let offered = fetch_all(&h, &admin, &info).await;
        assert_eq!(offered.len(), 1, "{what}: {offered:?}");
        let activity = playing(&h, &admin).await;
        assert_eq!(activity[0]["encoder"], "copy", "{what}: {activity}");
        h.state.transcoder.stop_all().await;
    }
    assert_eq!(std::fs::read_dir(store.path()).unwrap().count(), 0);
}

/// A server that converts nothing, with the real ffmpeg: what it repackages plays.
async fn without_conversion() -> Harness {
    Harness::builder().conversions_at_once(0).build().await
}

/// What can't be made ahead of time is refused where nothing is converted, and the log says
/// which folder the server looked for.
#[tokio::test]
#[ignore = "needs TRUCKBED_SAMPLE_MEDIA (dev/truckbed check sets it)"]
async fn a_refusal_names_the_folder_the_store_does_not_hold() {
    let store = Store::new().await;
    let h = store.player().await;
    let admin = h.admin().await;
    let film = indexed(&h, "Subtitled", SUBTITLED).await;
    let unprepared = indexed(&h, "Pattern", PATTERN).await;
    let burned = |key: &str, offset_ms: i64| {
        let mut body = direct();
        body["burnSubtitle"] = json!(key);
        body["subtitleOffsetMs"] = json!(offset_ms);
        body
    };

    // The image subtitle, drawn in at its own timing: made, and played.
    let made = store.make(&h, film, &burned("s3", 0), Some(&[0])).await;
    assert!(made.ids[0].ends_with("-burn-s3"), "{:?}", made.ids);
    let logged = Logged::start();
    let info = ask(&h, &admin, film, &burned("s3", 0)).await.json_ok();
    assert_eq!(info["burnSubtitle"], "s3", "{info}");
    assert_eq!(info["encoder"], "prepared", "{info}");
    fetch_all(&h, &admin, &info).await;
    assert_eq!(logged.refusals(), Vec::<String>::new());

    // Half a second later: the timing is a free number, so that one was never made. The
    // rendition has the same id and another folder.
    let late = ask(&h, &admin, film, &burned("s3", 500)).await;
    assert_conversion_off(&late);
    let lines = logged.refusals();
    assert_eq!(lines.len(), 1, "{lines:?}");
    let named = |line: &str, field: &str| {
        let (_, value) = line
            .split_once(&format!(" {field}="))
            .unwrap_or_else(|| panic!("no {field} in: {line}"));
        let value = value.trim_start_matches('"');
        let end = value.find(['"', '\n']).unwrap_or(value.len());
        value[..end].trim_end().to_owned()
    };
    assert!(lines[0].contains(&format!("item={film} ")), "{}", lines[0]);
    assert!(lines[0].contains(&made.key), "{}", lines[0]);
    let looked_for = named(&lines[0], "folder");
    let (id, recipe) = looked_for.rsplit_once('.').unwrap();
    assert_eq!(id, made.ids[0], "{}", lines[0]);
    assert_eq!(recipe.len(), 16, "{}", lines[0]);
    assert_ne!(looked_for, made.folders[0], "{}", lines[0]);
    let held = std::fs::read_dir(store.path().join(&made.key)).unwrap();
    let held: Vec<String> = held
        .map(|e| e.unwrap().file_name().to_string_lossy().into_owned())
        .collect();
    assert!(!held.contains(&looked_for), "{held:?}");
    assert!(held.contains(&made.folders[0]), "{held:?}");

    // The text subtitle drawn in: what it says isn't in a folder's name, so it is never
    // made ahead of time.
    let text = ask(&h, &admin, film, &burned("s2", 0)).await;
    assert_conversion_off(&text);
    let lines = logged.refusals();
    assert_eq!(lines.len(), 1, "{lines:?}");
    assert!(lines[0].contains(&made.key), "{}", lines[0]);
    let looked_for = named(&lines[0], "folder");
    assert!(looked_for.contains("-burn-s2."), "{}", lines[0]);

    // A file nothing was made of: the store has no folder for it, so the line names the
    // rendition by its id.
    let nothing = ask(&h, &admin, unprepared, &at_480p()).await;
    assert_conversion_off(&nothing);
    let lines = logged.refusals();
    assert_eq!(lines.len(), 1, "{lines:?}");
    assert!(
        lines[0].contains(&format!("item={unprepared} ")),
        "{lines:?}"
    );
    assert!(
        lines[0].contains("Test Pattern One (2024).mkv."),
        "{lines:?}"
    );
    let rendition = named(&lines[0], "rendition");
    assert!(rendition.starts_with("h264-480p-"), "{lines:?}");
    assert!(!lines[0].contains(&admin), "{lines:?}");
    h.state.transcoder.stop_all().await;
}

/// A server without a store says nothing of one when it refuses.
#[tokio::test]
#[ignore = "needs TRUCKBED_SAMPLE_MEDIA (dev/truckbed check sets it)"]
async fn a_refusal_without_a_store_names_no_folder() {
    let h = Harness::builder()
        .conversions_at_once(0)
        .ffmpeg("/nonexistent/ffmpeg")
        .build()
        .await;
    let admin = h.admin().await;
    let film = indexed(&h, "Pattern", PATTERN).await;
    let logged = Logged::start();
    assert_conversion_off(&ask(&h, &admin, film, &at_480p()).await);
    assert_eq!(logged.refusals(), Vec::<String>::new());
}
