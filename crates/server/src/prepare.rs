//! Making a library's qualities ahead of time (`truckbed-server prepare`), for the store
//! `transcoding.prepared_dir` names ([`truckbed_transcode::prepared`]).

use std::collections::{BTreeMap, BTreeSet};
use std::path::{Path, PathBuf};
use std::time::Instant;

use anyhow::Context;
use serde::{Deserialize, Serialize};
use tracing_subscriber::EnvFilter;
use truckbed_api::stream_plan::{self, Counted, Folder, PlanError, StoredSession};
use truckbed_core::model::{ItemKind, LibraryKind, StreamKind};
use truckbed_db::media::{self, MediaFile, MediaStream};
use truckbed_db::{Db, items, libraries};
use truckbed_library::probe::ProbeError;
use truckbed_library::scan::{self, FoundFile};
use truckbed_library::{Prober, ScanOptions};
use truckbed_settings::Settings;
use truckbed_transcode::decision::BurnSource;
use truckbed_transcode::prepared::{self, Key};
use truckbed_transcode::subtitles::{self, SubtitleFormat, SubtitleKey};
use truckbed_transcode::{ClientCapabilities, HardwareInfo, SessionSpec, TranscodeManager, tail};

use crate::config::{
    self, Dirs, LibrarySettings, LoggingSettings, ServerSettings, TranscodingSettings,
};
use crate::startup;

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

/// What `truckbed-server prepare` does about the renditions the given folders' files need.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Mode {
    /// Makes the ones the store doesn't hold.
    Make,
    /// Lists the ones the store doesn't hold.
    Check,
    /// Lists every one, with the room it takes.
    DryRun,
    /// Removes what the store holds beyond them.
    Prune,
}

/// Runs `truckbed-server prepare` over the videos under `folders`, as a server with these
/// `settings` would play them. A line per rendition goes to stdout, tab-separated: what
/// happened, its folder under the store, and its size.
///
/// `Ok(false)`: a rendition is missing ([`Mode::Check`]) or something failed; the command
/// ends with status 1.
///
/// Nothing of a running server is touched: not its database, its lock or its work folder.
/// The command works in a folder of its own under the cache folder and removes it.
pub async fn run(
    dirs: &Dirs,
    settings: &Settings,
    mode: Mode,
    folders: &[PathBuf],
) -> anyhow::Result<bool> {
    let store = store(settings)?;
    let files = videos(folders, mode).await?;
    if mode == Mode::Make {
        tokio::fs::create_dir_all(&store)
            .await
            .with_context(|| format!("cannot create {}", store.display()))?;
    }
    let go = async |prepare: &Prepare<'_>| prepare.go(mode, &files).await;
    with_prepare(dirs, settings, &store, go).await
}

/// What [`run`] plans for one request shape of a file.
#[derive(Debug, Clone, PartialEq)]
pub struct Ladder {
    pub shape: Shape,
    /// The ids of the renditions a playback that asks this is offered once the store holds
    /// them, best first. None where the file is played as it is, or can't be.
    pub renditions: Vec<String>,
}

/// The ladders [`run`] makes the renditions of, by the path of each video under `folders`:
/// one for each request shape, and one more for a remote playback where
/// `playback.remote_max_bitrate_mbps` limits those. Makes and prints nothing.
pub async fn ladders(
    dirs: &Dirs,
    settings: &Settings,
    folders: &[PathBuf],
) -> anyhow::Result<Vec<(PathBuf, Vec<Ladder>)>> {
    let files = videos(folders, Mode::Check).await?;
    let plan = async |prepare: &Prepare<'_>| {
        let mut planned = Vec::new();
        for found in &files {
            let mut ladders = Vec::new();
            let each = |_: &MediaFile, shape: &Shape, session: Option<StoredSession>| {
                let renditions = session.into_iter().flat_map(|session| session.renditions);
                ladders.push(Ladder {
                    shape: shape.clone(),
                    renditions: renditions.map(|rendition| rendition.id).collect(),
                });
            };
            prepare.playbacks(found, each).await?;
            planned.push((found.path.clone(), ladders));
        }
        Ok(planned)
    };
    with_prepare(dirs, settings, &store(settings)?, plan).await
}

/// The folder of the store these settings name.
fn store(settings: &Settings) -> anyhow::Result<PathBuf> {
    let transcoding: TranscodingSettings = settings.get();
    let Some(store) = config::folder(&transcoding.prepared_dir) else {
        anyhow::bail!(
            "transcoding.prepared_dir is empty: set it to the folder the qualities are kept in \
             (in truckbed.toml, or as TRUCKBED__TRANSCODING__PREPARED_DIR)"
        );
    };
    std::path::absolute(store).with_context(|| format!("{} can't be a folder", store.display()))
}

/// Does `work` with what plans and makes renditions as a server with these settings would.
async fn with_prepare<T>(
    dirs: &Dirs,
    settings: &Settings,
    store: &Path,
    work: impl AsyncFnOnce(&Prepare<'_>) -> anyhow::Result<T>,
) -> anyhow::Result<T> {
    let transcoding: TranscodingSettings = settings.get();
    // Starting a manager empties its work folder, so the server's own is never used.
    let folder = dirs.cache.join(format!("prepare-{}", std::process::id()));
    let (transcoder, hardware) =
        startup::transcoder(&transcoding, folder.clone(), &dirs.cache).await?;
    let library: LibrarySettings = settings.get();
    let done = async {
        let prepare = Prepare {
            analyzer: Analyzer::new(startup::scan_options(&library)).await?,
            shapes: Shapes::built_in()?,
            servers: servers(settings, transcoding.max_height, &hardware),
            transcoder: &transcoder,
            store,
        };
        work(&prepare).await
    }
    .await;
    transcoder.stop_all().await;
    if let Err(e) = tokio::fs::remove_dir_all(&folder).await
        && e.kind() != std::io::ErrorKind::NotFound
    {
        tracing::warn!(folder = %folder.display(), "cannot remove the work folder: {e}");
    }
    done
}

/// What the command logs: what a server with these settings would, and `RUST_LOG` over them.
pub fn log_filter(logging: &LoggingSettings) -> EnvFilter {
    let env = std::env::var("RUST_LOG").ok().filter(|v| !v.is_empty());
    let wanted = match &env {
        Some(env) => EnvFilter::try_new(env).ok(),
        None => config::log_filter(&logging.level).ok(),
    };
    wanted.unwrap_or_else(|| EnvFilter::new(LoggingSettings::default().level))
}

/// The video files under `folders`, as a scan of a library with these folders finds them.
///
/// A folder that can't be read is refused. [`Mode::Prune`] also refuses one that holds no
/// video file, or holds a folder that can't be read: a library that isn't mounted would
/// otherwise empty the store.
async fn videos(folders: &[PathBuf], mode: Mode) -> anyhow::Result<Vec<FoundFile>> {
    let mut found = Vec::new();
    for folder in folders {
        // A rendition's job runs in its own folder: it needs the whole path to the file.
        let root = std::path::absolute(folder)
            .with_context(|| format!("{} can't be a folder", folder.display()))?;
        let walked = root.clone();
        let walk = tokio::task::spawn_blocking(move || scan::walk(&walked)).await?;
        if walk.unreadable {
            anyhow::bail!("{} isn't a folder that can be read", root.display());
        }
        for error in &walk.errors {
            tracing::warn!("{error}");
        }
        if mode == Mode::Prune && (walk.files.is_empty() || !walk.unread.is_empty()) {
            let why = match walk.unread.first() {
                Some(unread) => format!("{} in it can't be read", unread.display()),
                None => "it holds no video file".to_owned(),
            };
            anyhow::bail!(
                "nothing is removed: {why} ({}). Is the library there? Give every library \
                 folder, each with its videos.",
                root.display()
            );
        }
        found.extend(walk.files);
    }
    Ok(found)
}

/// The servers a playback can meet, by what it may be sent: a local one, and where
/// `playback.remote_max_bitrate_mbps` sets a limit, a remote one. Without
/// `server.local_networks` every playback is remote.
fn servers(
    settings: &Settings,
    max_height: Option<u32>,
    hardware: &HardwareInfo,
) -> Vec<stream_plan::Server> {
    let limit = config::playback_policy(settings).remote_max_bitrate();
    let server: ServerSettings = settings.get();
    let local = limit.is_none() || !server.local_networks.is_empty();
    let rates = local.then_some(None).into_iter().chain(limit.map(Some));
    rates
        .map(|rate| stream_plan::Server::of(max_height, hardware, rate))
        .collect()
}

impl Shape {
    /// The shape as the playback route reads it from a request.
    fn asked(&self) -> stream_plan::Asked<'_> {
        let drawn = self.burn_subtitle.as_deref().and_then(SubtitleKey::parse);
        stream_plan::Asked {
            capabilities: &self.capabilities,
            audio_stream_index: self.audio_stream_index,
            burn_subtitle: match drawn {
                Some(SubtitleKey::Stream(index)) => Some(BurnSource::Stream(index)),
                Some(SubtitleKey::External(_)) | None => None,
            },
            subtitle_offset_ms: self.subtitle_offset_ms,
            preferred_max_height: Some(self.preferred_max_height),
            force_transcode: self.force_transcode,
        }
    }
}

/// A rendition the store should hold.
struct Wanted {
    /// Its id in the session it belongs to.
    id: String,
    /// A session whose ladder holds it.
    spec: SessionSpec,
    /// Bits per second it is made for at most, where that is known.
    bitrate: Option<u64>,
    /// The store holds it.
    prepared: bool,
}

/// What the store should hold of one file.
struct FilePlan {
    key: Key,
    duration_ms: i64,
    /// By the name of each one's folder.
    renditions: BTreeMap<String, Wanted>,
}

/// One run of the command.
struct Prepare<'a> {
    analyzer: Analyzer,
    shapes: Shapes,
    servers: Vec<stream_plan::Server>,
    transcoder: &'a TranscodeManager,
    store: &'a Path,
}

impl Prepare<'_> {
    async fn go(&self, mode: Mode, files: &[FoundFile]) -> anyhow::Result<bool> {
        let mut well = true;
        if mode == Mode::Make {
            well &= self.remove_leftovers().await?;
        }
        // What the store should hold, by file: only the names, for what is removed.
        let mut kept: BTreeMap<String, BTreeSet<String>> = BTreeMap::new();
        for found in files {
            let plan = match self.plan(found).await {
                Ok(plan) => plan,
                // Without its plan, what the store holds of the file can't be told from
                // what it shouldn't.
                Err(e) if mode == Mode::Prune => {
                    return Err(e.context(format!(
                        "nothing is removed: {} can't be read",
                        found.path.display()
                    )));
                }
                Err(e) => {
                    println!("failed\t{}\t{e:#}", found.path.display());
                    well = false;
                    continue;
                }
            };
            match mode {
                Mode::Make => well &= self.make(&plan).await,
                Mode::Check => well &= check(&plan),
                Mode::DryRun => dry_run(&plan),
                Mode::Prune => {
                    // Two files of one name and size share a folder in the store.
                    let names = kept.entry(plan.key.to_string()).or_default();
                    names.extend(plan.renditions.into_keys());
                }
            }
        }
        if mode == Mode::Prune {
            well &= self.prune(&kept).await?;
        }
        Ok(well)
    }

    /// Every rendition the shapes lead to for one file, looked up in the store.
    async fn plan(&self, found: &FoundFile) -> anyhow::Result<FilePlan> {
        let mut renditions = BTreeMap::new();
        let each = |file: &MediaFile, _: &Shape, session: Option<StoredSession>| {
            let Some(session) = session else { return };
            for rendition in session.renditions {
                let name = prepared::folder_name(&rendition.id, &rendition.recipe);
                renditions.entry(name).or_insert_with(|| Wanted {
                    bitrate: stream_plan::sent_bitrate(&rendition.decision, file.bitrate),
                    id: rendition.id,
                    spec: session.spec.clone(),
                    prepared: rendition.prepared,
                });
            }
        };
        let folder = self.playbacks(found, each).await?;
        Ok(FilePlan {
            key: folder.key,
            duration_ms: folder.ends.duration_ms,
            renditions,
        })
    }

    /// Plans the playback each shape leads to for one file, on each server it can meet, and
    /// hands `each` the shape and the session with what the store holds of it: none where the
    /// file is played as it is, or can't be. Returns the file's folder in the store.
    async fn playbacks(
        &self,
        found: &FoundFile,
        mut each: impl FnMut(&MediaFile, &Shape, Option<StoredSession>),
    ) -> anyhow::Result<Folder<'_>> {
        let analyzed = self.analyzer.analyze(found).await?;
        let file = &analyzed.file;
        // As a playback does: with the facts the store has of the file, once it has them.
        let folder = match Folder::of(self.transcoder, file).await {
            Some(folder) => folder,
            None => {
                let key = stream_plan::key(file)
                    .context("its name and size can't name a folder in the store")?;
                let duration_ms =
                    stream_plan::duration_ms(file, None).context("its duration is unknown")?;
                let prober = self.analyzer.prober();
                let ends = prepared::Source {
                    duration_ms,
                    last_frame_ms: tail::last_frame_ms(prober, &found.path, duration_ms).await,
                };
                Folder::new(self.transcoder, key, ends)
            }
        };
        let source = stream_plan::Source {
            file,
            streams: &analyzed.streams,
            keyframes: analyzed.keyframes.as_deref(),
        };
        let start = stream_plan::Start::default();
        for shape in self.shapes.of(&analyzed.streams) {
            let asked = shape.asked();
            for server in &self.servers {
                let all = Counted::All;
                let planned = folder.plan(source, &asked, shape.adaptive, server, &start, all);
                let session = match planned.await {
                    Ok(stored) => stored.session,
                    // A playback that asks this is answered that the file can't be played:
                    // there is nothing to make for it.
                    Err(PlanError::Decision(_)) => None,
                    Err(PlanError::Session(e)) => return Err(e.into()),
                };
                each(file, &shape, session);
            }
        }
        Ok(folder)
    }

    /// Makes what the store doesn't hold of one file, one rendition at a time. A making that
    /// fails is said and the next one goes on. `false`: one failed.
    async fn make(&self, plan: &FilePlan) -> bool {
        let mut well = true;
        for (name, wanted) in &plan.renditions {
            let path = format!("{}/{name}", plan.key);
            let started = Instant::now();
            let made = self.transcoder.make(&wanted.spec, &plan.key, &wanted.id);
            match made.await {
                Ok(made) => {
                    let size = readable(folder_size(&made.folder).await);
                    let took = started.elapsed().as_secs_f64();
                    match made.was_there {
                        true => println!("was there\t{path}\t{size}"),
                        false => println!("made\t{path}\t{size}\t{took:.1} s"),
                    }
                }
                Err(e) => {
                    println!("failed\t{path}\t{e}");
                    well = false;
                }
            }
        }
        well
    }

    /// Removes the folders a making that was killed left in the store. `false`: one couldn't
    /// be removed.
    async fn remove_leftovers(&self) -> anyhow::Result<bool> {
        let mut well = true;
        for file in folders_in(self.store).await? {
            for (name, path) in folders_in(&file.1).await? {
                if prepared::is_making(&name) {
                    well &= remove(&path).await;
                }
            }
        }
        Ok(well)
    }

    /// Removes what the store holds beyond `kept` (the folder names by file): the folders a
    /// making left behind, the renditions no shape leads to, and the folders of files that
    /// aren't under the given folders. What isn't a file's folder is left alone.
    async fn prune(&self, kept: &BTreeMap<String, BTreeSet<String>>) -> anyhow::Result<bool> {
        let mut well = true;
        for (key, folder) in folders_in(self.store).await? {
            let Some(renditions) = kept.get(&key) else {
                // Only what the store made: a file's folder has its facts in it.
                let source = folder.join(prepared::SOURCE_FILE);
                if tokio::fs::try_exists(&source).await.unwrap_or(false) {
                    well &= remove(&folder).await;
                }
                continue;
            };
            for (name, path) in folders_in(&folder).await? {
                if prepared::is_making(&name) || !renditions.contains(&name) {
                    well &= remove(&path).await;
                }
            }
        }
        Ok(well)
    }
}

/// Lists what the store doesn't hold of one file. `false`: something.
fn check(plan: &FilePlan) -> bool {
    let missing = plan
        .renditions
        .iter()
        .filter(|(_, wanted)| !wanted.prepared);
    let mut well = true;
    for (name, _) in missing {
        println!("missing\t{}/{name}", plan.key);
        well = false;
    }
    well
}

/// Lists every rendition one file needs, with the room it takes at most: its bitrate over
/// the file's duration.
fn dry_run(plan: &FilePlan) {
    for (name, wanted) in &plan.renditions {
        let state = if wanted.prepared { "there" } else { "missing" };
        let seconds = u64::try_from(plan.duration_ms).unwrap_or(0) / 1000;
        let size = match wanted.bitrate {
            Some(bitrate) => format!("about {}", readable(bitrate / 8 * seconds)),
            None => "size unknown".to_owned(),
        };
        println!("{state}\t{}/{name}\t{size}", plan.key);
    }
}

/// The folders in `dir`, by name, sorted. None where `dir` isn't there.
async fn folders_in(dir: &Path) -> anyhow::Result<Vec<(String, PathBuf)>> {
    let mut entries = match tokio::fs::read_dir(dir).await {
        Ok(entries) => entries,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(Vec::new()),
        Err(e) => return Err(e).with_context(|| format!("cannot list {}", dir.display())),
    };
    let mut folders = Vec::new();
    while let Some(entry) = entries.next_entry().await? {
        if entry.file_type().await?.is_dir() {
            let name = entry.file_name().to_string_lossy().into_owned();
            folders.push((name, entry.path()));
        }
    }
    folders.sort();
    Ok(folders)
}

/// Removes a folder of the store and says so. `false`: it couldn't be removed.
async fn remove(folder: &Path) -> bool {
    match tokio::fs::remove_dir_all(folder).await {
        Ok(()) => {
            println!("removed\t{}", folder.display());
            true
        }
        Err(e) => {
            println!("failed\t{}\tcannot remove it: {e}", folder.display());
            false
        }
    }
}

/// The bytes of the files in `folder`.
async fn folder_size(folder: &Path) -> u64 {
    let mut size = 0;
    let Ok(mut entries) = tokio::fs::read_dir(folder).await else {
        return size;
    };
    while let Ok(Some(entry)) = entries.next_entry().await {
        size += entry.metadata().await.map_or(0, |file| file.len());
    }
    size
}

/// A size in the unit it reads best in.
fn readable(bytes: u64) -> String {
    const UNITS: [(u64, &str); 3] = [(1_000_000_000, "GB"), (1_000_000, "MB"), (1_000, "kB")];
    match UNITS.iter().find(|(unit, _)| bytes >= *unit) {
        Some((unit, name)) => format!("{:.1} {name}", bytes as f64 / *unit as f64),
        None => format!("{bytes} B"),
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
        assert_eq!(captured, ["chromium"]);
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
