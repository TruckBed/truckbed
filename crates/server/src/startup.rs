//! Building the running server from settings: database, event bus, metadata, library
//! worker, watcher and first-run setup.

use std::collections::BTreeSet;
use std::fs::{File, OpenOptions, TryLockError};
use std::os::unix::fs::MetadataExt;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use anyhow::Context;
use truckbed_api::dto::{Problem, Severity};
use truckbed_api::{AppState, AppStateInner, AuthConfig};
use truckbed_auth::LoginLimiter;
use truckbed_db::Db;
use truckbed_events::EventBus;
use truckbed_library::{LibraryManager, LibraryWatcher, ScanOptions};
use truckbed_metadata::tmdb::TmdbClient;
use truckbed_metadata::{MetadataOptions, MetadataService, built_in_tmdb_key};
use truckbed_settings::{Settings, UnknownKey};

use crate::config::{
    AuthSettings, Dirs, LibrarySettings, MetadataSettings, MetricsSettings, PluginsSettings,
    ServerSettings, TranscodingSettings,
};

pub struct Started {
    pub state: AppState,
    pub db: Db,
}

/// Keeps other servers off this one's folders while it lives: the data folder, the cache folder
/// and the one conversions are written to. A second server on them would delete the folders of
/// running playbacks and replace the setup token.
///
/// The lock is the operating system's, on an empty file that stays behind in each folder, so
/// it is gone when the process is, however that ended.
pub struct FolderLock {
    files: Vec<(FileId, File)>,
    /// Where conversions are written: the folder `transcoding.transcode_dir` names, or one in
    /// the cache. Chosen once, with its lock, so a server never writes into one that another
    /// had when this one started.
    conversions: PathBuf,
    /// The folder the setting names and why it isn't used, where it isn't.
    passed_over: Option<String>,
}

/// The device and inode of a file, which the system tells locks apart by.
type FileId = (u64, u64);

/// The lock files this process has locked: to the system, a lock of its own is as taken as
/// another server's.
static HELD: Mutex<BTreeSet<FileId>> = Mutex::new(BTreeSet::new());

impl FolderLock {
    /// Creates the folders of a server with these settings where they don't exist and locks
    /// them. A conversion folder the settings name that can't be used, or that another server
    /// has, is passed over for the default one ([`start`] reports it). Fails when another
    /// server has one of the others. Blocks.
    pub fn take(dirs: &Dirs, settings: &Settings) -> anyhow::Result<Self> {
        dirs.create_all()
            .context("cannot create server directories")?;
        let mut lock = Self {
            files: Vec::new(),
            conversions: dirs.cache.join("transcodes"),
            passed_over: None,
        };
        lock.add_own(&dirs.data)?;
        lock.add_own(&dirs.cache)?;
        let transcoding: TranscodingSettings = settings.get();
        if let Some(named) = crate::config::folder(&transcoding.transcode_dir) {
            match lock.add_named(named) {
                Ok(()) => {
                    lock.conversions = named.to_path_buf();
                    return Ok(lock);
                }
                Err(reason) => {
                    lock.passed_over = Some(format!("{}: {reason}", named.display()));
                }
            }
        }
        let default = lock.conversions.clone();
        std::fs::create_dir_all(&default)
            .with_context(|| format!("cannot create {}", default.display()))?;
        lock.add_own(&default)?;
        Ok(lock)
    }

    /// Locks a folder the server can't do without.
    fn add_own(&mut self, dir: &Path) -> anyhow::Result<()> {
        if self.add(dir) {
            return Ok(());
        }
        anyhow::bail!(
            "{} is in use by another TruckBed server: stop that one, or give this one folders of its own",
            dir.display()
        )
    }

    /// Creates and locks the conversion folder the settings name, or says why it can't be
    /// used. Nothing is written into one that another server has.
    fn add_named(&mut self, dir: &Path) -> Result<(), String> {
        let taken = || "in use by another TruckBed server".to_owned();
        if in_use_by_another(dir) {
            return Err(taken());
        }
        crate::config::try_folder(dir).map_err(|e| e.to_string())?;
        // Another server can have come first since.
        self.add(dir).then_some(()).ok_or_else(taken)
    }

    /// Locks a folder that exists. `false`: another server has it.
    fn add(&mut self, dir: &Path) -> bool {
        match try_lock(dir, true) {
            Ok((id, Some(file))) => {
                HELD.lock().expect("not poisoned").insert(id);
                self.files.push((id, file));
                true
            }
            // One folder can be several of a server's.
            Ok((id, None)) => self.files.iter().any(|(held, _)| *held == id),
            // Some network shares have no locks; the server works there all the same.
            Err(e) => {
                tracing::warn!(
                    dir = %dir.display(),
                    "the folder can't be locked, so a second server using it wouldn't be noticed: {e}"
                );
                true
            }
        }
    }
}

impl Drop for FolderLock {
    fn drop(&mut self) {
        let mut held = HELD.lock().expect("not poisoned");
        for (id, _) in &self.files {
            held.remove(id);
        }
    }
}

/// Locks the file in `dir` that stands for the folder, which `create` makes where it isn't
/// there. Gives its id, and the file while it is open and locked; no file when it is locked
/// already. Blocks.
fn try_lock(dir: &Path, create: bool) -> std::io::Result<(FileId, Option<File>)> {
    let file = OpenOptions::new()
        .write(true)
        .create(create)
        .truncate(false)
        .open(dir.join("truckbed.lock"))?;
    let metadata = file.metadata()?;
    let id = (metadata.dev(), metadata.ino());
    match file.try_lock() {
        Ok(()) => Ok((id, Some(file))),
        Err(TryLockError::WouldBlock) => Ok((id, None)),
        Err(TryLockError::Error(e)) => Err(e),
    }
}

/// Whether another server has `dir` as one of its folders, as far as locks tell
/// ([`FolderLock`]). Writes nothing. Blocks.
pub(crate) fn in_use_by_another(dir: &Path) -> bool {
    match try_lock(dir, false) {
        Ok((id, None)) => !HELD.lock().expect("not poisoned").contains(&id),
        Ok((_, Some(_))) | Err(_) => false,
    }
}

/// Opens everything and starts the background workers, in the folders `lock` keeps other
/// servers off ([`FolderLock::take`] with the same `dirs` and `settings`). `logs` is the
/// in-memory log the dashboard reads and `problems` what is already known to be wrong (both
/// from [`crate::init_logging`]).
pub async fn start(
    dirs: &Dirs,
    settings: &Settings,
    lock: &FolderLock,
    logs: truckbed_events::LogBuffer,
    mut problems: Vec<Problem>,
) -> anyhow::Result<Started> {
    let server: ServerSettings = settings.get();
    let auth: AuthSettings = settings.get();
    let library: LibrarySettings = settings.get();
    let metadata: MetadataSettings = settings.get();
    let mut transcoding: TranscodingSettings = settings.get();
    let plugin_settings: PluginsSettings = settings.get();
    let metrics_settings: MetricsSettings = settings.get();
    let registry = Arc::new(crate::config::registry());

    let db_path = dirs.data.join("truckbed.db");
    let db = Db::open(&db_path)
        .await
        .with_context(|| format!("cannot open database {}", db_path.display()))?;
    // One-off data upgrades whose rules live in Rust (not SQL migrations).
    let resorted = truckbed_db::items::upgrade_sort_titles(&db)
        .await
        .context("cannot upgrade sort keys")?;
    if resorted > 0 {
        tracing::info!(items = resorted, "recomputed sort keys");
    }
    let color_db = db.clone();
    tokio::spawn(async move {
        match truckbed_metadata::fill_image_colors(&color_db).await {
            Ok(0) => {}
            Ok(n) => tracing::info!(images = n, "computed image placeholder colors"),
            Err(e) => tracing::warn!("computing image colors failed: {e}"),
        }
    });
    let bus = EventBus::default();

    // Plugins: each one's settings are read from `[plugin.<id>]` whenever it (re)starts.
    let plugins = if plugin_settings.enabled {
        let dir = crate::config::folder(&plugin_settings.directory)
            .map_or_else(|| dirs.data.join("plugins"), Path::to_path_buf);
        let source = plugin_settings_source(registry.clone(), dirs.config_file());
        match truckbed_plugin_host::PluginHost::start(
            db.clone(),
            &bus,
            dir.clone(),
            truckbed_plugin_host::Limits::default(),
            source,
        )
        .await
        {
            Ok(host) => Some(Arc::new(host)),
            Err(e) => {
                tracing::error!(dir = %dir.display(), "plugins can't run: {e}");
                problems.push(
                    Problem::new("plugins_unavailable", Severity::Error)
                        .param("path", dir.display().to_string())
                        .detail(e.to_string()),
                );
                None
            }
        }
    } else {
        tracing::info!("plugins are turned off (plugins.enabled)");
        None
    };

    let tmdb = metadata.tmdb_enabled.then(|| {
        let own_key = metadata
            .tmdb_api_key
            .as_deref()
            .map(str::trim)
            .filter(|k| !k.is_empty());
        TmdbClient::new(own_key.unwrap_or(built_in_tmdb_key()), &metadata.language)
    });
    let metadata_service = MetadataService::new(
        db.clone(),
        bus.clone(),
        tmdb,
        MetadataOptions {
            images_dir: dirs.data.join("metadata"),
            download_images: metadata.download_images,
            language: metadata.language.clone(),
        },
    );
    let metadata_service = match &plugins {
        Some(host) => metadata_service.with_plugins(host.clone()),
        None => metadata_service,
    };
    let metadata_service = Arc::new(metadata_service);

    let options = scan_options(&library);
    let manager = LibraryManager::start(db.clone(), bus.clone(), options, metadata_service.clone());
    match manager.prober().version().await {
        Ok(version) => tracing::info!(%version, "ffprobe found"),
        Err(e) => {
            tracing::error!(
                "{e}. Media files can't be analyzed until ffprobe is installed or library.ffprobe_path is set."
            );
            problems.push(
                Problem::new("ffprobe_missing", Severity::Error)
                    .param("path", library.ffprobe_path.clone())
                    .detail(e.to_string()),
            );
        }
    }

    let watcher = library
        .watch_files
        .then(|| LibraryWatcher::start(manager.clone()));

    // First run: no users yet. Only someone who can read the log or the config folder can
    // claim the server.
    let (setup_token, setup_token_file) = if truckbed_db::users::count(&db).await? == 0 {
        let token = truckbed_auth::new_setup_token();
        let file = dirs.config.join("setup-token");
        if let Err(e) = write_private(&file, &token) {
            tracing::warn!(path = %file.display(), "cannot write setup token file: {e}");
        }
        tracing::warn!(
            "\n\n    TruckBed is not set up yet. Open the web UI and enter this setup token:\n\n        {token}\n\n    (also saved in {})\n",
            file.display()
        );
        (Some(token), Some(file))
    } else {
        (None, None)
    };

    if let Some(reason) = &lock.passed_over {
        let problem = setting_fallback("transcoding.transcode_dir", reason.clone());
        problems.push(problem);
    }
    problems.extend(drop_unusable_prepared_dir(&mut transcoding).await);
    let work_dir = lock.conversions.clone();
    let (transcoder, hardware) = transcoder(&transcoding, work_dir, &dirs.cache).await?;
    match tokio::process::Command::new(&transcoding.ffmpeg_path)
        .arg("-version")
        .output()
        .await
    {
        Ok(out) if out.status.success() => {
            let version = String::from_utf8_lossy(&out.stdout);
            tracing::info!(
                version = version.lines().next().unwrap_or(""),
                "ffmpeg found"
            );
        }
        _ => {
            tracing::error!(
                path = %transcoding.ffmpeg_path,
                "ffmpeg not found: only direct play will work. Install it or set transcoding.ffmpeg_path."
            );
            problems.push(
                Problem::new("ffmpeg_missing", Severity::Error)
                    .param("path", transcoding.ffmpeg_path.clone()),
            );
        }
    }
    let metrics = truckbed_metrics::Metrics::new(metrics_settings.config());
    start_metrics(&metrics, &db, &hardware).await;
    if let Some(problem) = &hardware.problem {
        problems.push(Problem::new("gpu_unavailable", Severity::Warning).detail(problem.clone()));
    }

    // The settings were validated when loaded, so this shouldn't fail; if it does, sign-in
    // falls back to the defaults (no sign-up, no email) rather than refusing to start.
    let account_policy = crate::config::account_policy(settings).unwrap_or_else(|e| {
        tracing::error!("account settings can't be applied: {e}");
        truckbed_api::accounts::AccountPolicy::default()
    });
    let notifications = truckbed_notifications::Notifier::new(
        db.clone(),
        Arc::new(truckbed_notifications::HttpTransport::new(
            truckbed_auth::mail::Mailer::Smtp,
        )),
        truckbed_notifications::Options {
            server_name: server.name.clone(),
            ..Default::default()
        },
    );
    let state = AppState(Arc::new(AppStateInner {
        server_name: server.name.clone(),
        db: db.clone(),
        bus,
        library: manager.clone(),
        metadata: metadata_service,
        watcher,
        auth: AuthConfig {
            session_ttl: Duration::from_secs(u64::from(auth.session_days) * 86_400),
            secure_cookies: auth.secure_cookies,
        },
        limiter: LoginLimiter::default(),
        setup_token: Mutex::new(setup_token),
        setup_token_file,
        image_cache: dirs.cache.join("images"),
        branding: truckbed_api::branding::Branding::load(dirs.data.join("branding")).await,
        subtitle_cache: dirs.cache.join("subtitles"),
        transcoder,
        hardware,
        settings: Some(truckbed_api::state::SettingsAdmin {
            registry,
            config_file: dirs.config_file(),
            running: settings.to_json(),
            write_lock: tokio::sync::Mutex::new(()),
            account_policy: Some(crate::config::account_policy),
            playback_policy: Some(crate::config::playback_policy),
            allow_plugin_scripts: Some(crate::config::allow_plugin_scripts),
        }),
        max_transcode_height: transcoding.max_height,
        lifecycle: truckbed_api::Lifecycle::restartable(),
        logs,
        startup_problems: problems,
        accounts: truckbed_api::accounts::Accounts::new(
            account_policy,
            truckbed_auth::mail::Mailer::Smtp,
        ),
        plugins,
        allow_plugin_scripts: plugin_settings.allow_scripts.into(),
        stream_tokens: Default::default(),
        playbacks: Default::default(),
        metrics,
        notifications,
    }));
    state
        .playbacks
        .set_policy(crate::config::playback_policy(settings));
    // Only lists the libraries: the watches are set up in the background while the server
    // starts listening and answering.
    state.sync_watcher().await;

    // Expired sessions pile up otherwise.
    let cleanup_db = db.clone();
    tokio::spawn(async move {
        let mut ticker = tokio::time::interval(Duration::from_secs(6 * 3600));
        loop {
            ticker.tick().await;
            if let Err(e) = truckbed_db::sessions::delete_expired(&cleanup_db).await {
                tracing::warn!("session cleanup failed: {e}");
            }
            if let Err(e) = truckbed_db::accounts::delete_expired_email_tokens(&cleanup_db).await {
                tracing::warn!("email link cleanup failed: {e}");
            }
        }
    });

    // Demo visitors go once they have been idle for a day.
    let weak = Arc::downgrade(&state.0);
    tokio::spawn(async move {
        let limits = truckbed_api::demo::Limits::default();
        let mut ticker = tokio::time::interval(Duration::from_secs(3600));
        loop {
            ticker.tick().await;
            let Some(state) = weak.upgrade().map(AppState) else {
                break;
            };
            if let Err(e) = truckbed_api::demo::clean_up(&state, &limits).await {
                tracing::warn!("demo visitor cleanup failed: {e}");
            }
        }
    });

    Ok(Started { state, db })
}

/// Queues a scan of every library when `library.scan_on_start` asks for it. The scans run in
/// the background, one after the other.
///
/// Call it between [`crate::app`] and [`crate::serve`]. Notifications listen for what a scan
/// finds from when the app is built, and no request is answered before it is served: from the
/// first answer on, the library activity shows these scans as queued or running until they are
/// over.
pub async fn scan_on_start(settings: &Settings, library: &LibraryManager) {
    if settings.get::<LibrarySettings>().scan_on_start {
        tracing::info!("scanning every library, as at each start (library.scan_on_start)");
        library.queue_scan_all(false).await;
    }
}

/// Reads a plugin's `[plugin.<id>]` settings from the config file each time the plugin host
/// asks (when the plugin starts or its settings change). The read blocks: the host makes it
/// on a blocking thread ([`truckbed_plugin_host::read_settings`]).
fn plugin_settings_source(
    registry: Arc<truckbed_settings::SettingsRegistry>,
    config_file: PathBuf,
) -> truckbed_plugin_host::SettingsSource {
    Arc::new(move |id| {
        registry
            .table(Some(&config_file), "plugin", id)
            .unwrap_or_else(|e| {
                tracing::warn!(plugin = id, "cannot read the plugin's settings: {e}");
                Default::default()
            })
    })
}

/// Reports a setting whose value can't be used, so the server starts with its default:
/// a warning in the log and a problem for the dashboard. `setting` is its full key.
pub(crate) fn setting_fallback(setting: &str, reason: String) -> Problem {
    tracing::warn!("{setting} can't be used, so its default is: {reason}");
    Problem::new("setting_fallback", Severity::Warning)
        .param("setting", setting)
        .detail(reason)
}

/// Reports a key that names no setting, which the server started without: a warning in the
/// log and a problem for the dashboard.
pub fn setting_unknown(unknown: &UnknownKey) -> Problem {
    let UnknownKey { key, place } = unknown;
    tracing::warn!(
        "{key} (from {place}) names no setting, so it's ignored: correct it, or remove it there"
    );
    Problem::new("setting_unknown", Severity::Warning)
        .param("setting", key)
        .param("place", place)
}

/// Unsets `transcoding.prepared_dir` when that folder isn't there or can't be listed, so the
/// server plays as it does without one: a playback then looks nothing up. Returns the problem
/// to list. The folder is read only, so it is never created here.
async fn drop_unusable_prepared_dir(transcoding: &mut TranscodingSettings) -> Option<Problem> {
    let dir = crate::config::folder(&transcoding.prepared_dir)?.to_path_buf();
    let tried = dir.clone();
    let reason = match tokio::task::spawn_blocking(move || crate::config::list_folder(&tried)).await
    {
        Ok(Ok(())) => return None,
        Ok(Err(e)) => e.to_string(),
        Err(e) => e.to_string(),
    };
    transcoding.prepared_dir = None;
    Some(setting_fallback(
        "transcoding.prepared_dir",
        format!("{}: {reason}", dir.display()),
    ))
}

/// How a server with these settings reads its libraries' files.
pub fn scan_options(library: &LibrarySettings) -> ScanOptions {
    ScanOptions {
        ffprobe_path: library.ffprobe_path.clone(),
        probe_concurrency: library.probe_concurrency as usize,
        extract_keyframes: library.extract_keyframes,
        scan_interval: library.scan_interval(),
        ..ScanOptions::default()
    }
}

/// Starts the transcode manager of a server with these settings, working in `work_dir`: with
/// the encoder the settings and this machine lead to, and the report of its hardware.
///
/// The server's startup and `truckbed-server prepare` both get theirs here. A rendition in
/// the store of prepared qualities is found under a name that follows the encoder and its
/// settings, so the two have to set it up alike.
pub async fn transcoder(
    transcoding: &TranscodingSettings,
    work_dir: PathBuf,
    cache_dir: &Path,
) -> anyhow::Result<(
    truckbed_transcode::TranscodeManager,
    truckbed_transcode::HardwareInfo,
)> {
    let software: Arc<dyn truckbed_transcode::VideoEncoder> =
        Arc::new(truckbed_transcode::Software {
            preset: transcoding.software_preset.as_str().into(),
        });
    let (gpu, hardware) = pick_gpu(transcoding, cache_dir).await;
    let (encoder, fallback) = match gpu {
        Some(gpu) => (gpu, Some(software)),
        None => (software, None),
    };
    let transcoder = truckbed_transcode::TranscodeManager::start_with_fallback(
        truckbed_transcode::TranscodeConfig {
            ffmpeg_path: transcoding.ffmpeg_path.clone(),
            work_dir,
            max_cpu_transcodes: transcoding.max_cpu_transcodes as usize,
            max_gpu_transcodes: transcoding.max_gpu_transcodes as usize,
            max_transcodes_per_user: transcoding.max_transcodes_per_user as usize,
            abr_renditions: transcoding.abr_renditions as usize,
            prepared_dir: crate::config::folder(&transcoding.prepared_dir).map(Path::to_path_buf),
            ..Default::default()
        },
        encoder,
        fallback,
    )
    .await
    .context("cannot prepare the transcode folder")?;
    Ok((transcoder, hardware))
}

/// Finds what this machine lets the server measure (the GPU among the cards the transcoder
/// found), then starts the metrics sampler.
async fn start_metrics(
    metrics: &truckbed_metrics::Metrics,
    db: &Db,
    hardware: &truckbed_transcode::HardwareInfo,
) {
    use truckbed_metrics::{SystemProbe, gpu};
    let nvidia = truckbed_transcode::nvenc::present().await;
    let hardware = hardware.clone();
    let probe = tokio::task::spawn_blocking(move || {
        let root = std::path::Path::new("/");
        SystemProbe::detect(root, gpu::detect(root, &hardware, nvidia))
    })
    .await;
    match probe {
        Ok(probe) => {
            let sources = truckbed_metrics::Probe::sources(&probe);
            tracing::info!(
                enabled = metrics.config().enabled,
                cpu = sources.cpu,
                memory = sources.memory,
                memory_limit = sources.memory_limit,
                gpu = ?sources.gpu.as_ref().map(|g| g.vendor),
                no_gpu = ?sources.gpu_unavailable,
                "system metrics"
            );
            metrics.start(db.clone(), Box::new(probe));
        }
        Err(e) => tracing::warn!("system metrics can't be measured: {e}"),
    }
}

type Gpu = (
    Option<Arc<dyn truckbed_transcode::VideoEncoder>>,
    truckbed_transcode::HardwareInfo,
);

/// The GPU encoder to use, per the settings and what actually works on this machine, and the
/// report of it.
async fn pick_gpu(settings: &TranscodingSettings, cache_dir: &std::path::Path) -> Gpu {
    let (gpu, mut info) = probe_gpu(settings, cache_dir).await;
    info.set_codec_switches(&settings.hardware_decode_off);
    (gpu, info)
}

/// Probes the GPU the settings ask for. `auto` prefers an NVIDIA card (through NVENC) when
/// its driver is there, then VAAPI.
async fn probe_gpu(settings: &TranscodingSettings, cache_dir: &std::path::Path) -> Gpu {
    use crate::config::HardwareAcceleration as Hw;
    use truckbed_transcode::{HardwareInfo, nvenc, vaapi};
    let mut info = HardwareInfo {
        encoder: "software".into(),
        render_nodes: vaapi::render_nodes(),
        ..Default::default()
    };
    let wanted = settings.hardware_acceleration;
    if wanted == Hw::None {
        tracing::info!("hardware acceleration off: transcoding on the CPU");
        return (None, info);
    }

    if wanted == Hw::Nvenc || (wanted == Hw::Auto && nvenc::present().await) {
        let compute_cache = cache_dir.join("cuda");
        match nvenc::probe(&settings.ffmpeg_path, Some(&compute_cache)).await {
            Ok(nvenc::Probed { model, caps }) => {
                tracing::info!(
                    driver = %caps.driver,
                    decode = ?decode_list(&caps),
                    encode = ?caps.encode,
                    tonemap_on_gpu = caps.tonemap,
                    "transcoding with NVENC"
                );
                info.encoder = "nvenc".into();
                info.device = model;
                info.gpu = Some(caps.clone());
                let nvenc = truckbed_transcode::Nvenc {
                    caps,
                    compute_cache: Some(compute_cache),
                    cpu_decode: false,
                    decode_off: settings.hardware_decode_off.clone(),
                };
                return (Some(Arc::new(nvenc)), info);
            }
            Err(e) => {
                let hint = match e {
                    nvenc::ProbeError::NoDriver => {
                        ". In Docker, pass the card in with the NVIDIA Container Toolkit: --gpus all"
                    }
                    nvenc::ProbeError::Encode(_) => "",
                };
                if wanted == Hw::Nvenc {
                    tracing::error!("NVENC doesn't work ({e}): transcoding on the CPU{hint}");
                } else {
                    tracing::warn!("NVENC doesn't work ({e}){hint}");
                }
                info.problem = Some(format!("NVENC: {e}"));
                if wanted == Hw::Nvenc {
                    return (None, info);
                }
            }
        }
    }

    let explicit = wanted == Hw::Vaapi;
    let device = settings
        .vaapi_device
        .clone()
        .filter(|d| !d.trim().is_empty())
        .or_else(|| info.render_nodes.first().cloned());
    let Some(device) = device else {
        if explicit {
            tracing::error!(
                "VAAPI requested, but there's no GPU render node (/dev/dri/renderD*): transcoding on the CPU. In Docker, pass the device: --device /dev/dri"
            );
            info.problem = Some("no GPU render node found (/dev/dri/renderD*)".into());
        } else {
            tracing::info!("no usable GPU found: transcoding on the CPU");
        }
        return (None, info);
    };
    match vaapi::probe(&settings.ffmpeg_path, "vainfo", &device).await {
        Ok(caps) => {
            tracing::info!(
                %device,
                driver = %caps.driver,
                decode = ?decode_list(&caps),
                encode = ?caps.encode,
                tonemap_on_gpu = caps.tonemap,
                "transcoding with VAAPI"
            );
            info.encoder = "vaapi".into();
            info.device = Some(device.clone());
            info.gpu = Some(caps.clone());
            info.problem = None;
            (
                Some(Arc::new(truckbed_transcode::Vaapi {
                    device,
                    caps,
                    cpu_decode: false,
                    decode_off: settings.hardware_decode_off.clone(),
                })),
                info,
            )
        }
        Err(e) => {
            let msg = format!("VAAPI on {device} doesn't work ({e}): transcoding on the CPU");
            if explicit {
                tracing::error!("{msg}");
            } else {
                tracing::warn!("{msg}");
            }
            // An NVIDIA card that failed above is the likelier thing to fix.
            info.problem.get_or_insert(format!("{device}: {e}"));
            (None, info)
        }
    }
}

/// What a card decodes, for the log ("hevc/10bit").
fn decode_list(caps: &truckbed_transcode::GpuCaps) -> Vec<String> {
    caps.decode
        .iter()
        .map(|c| format!("{}/{}bit", c.codec, c.bit_depth))
        .collect()
}

fn write_private(path: &std::path::Path, contents: &str) -> std::io::Result<()> {
    use std::io::Write;
    use std::os::unix::fs::OpenOptionsExt;
    let mut file = std::fs::OpenOptions::new()
        .write(true)
        .create(true)
        .truncate(true)
        .mode(0o600)
        .open(path)?;
    file.write_all(contents.as_bytes())?;
    file.write_all(b"\n")
}

#[cfg(test)]
mod tests {
    use super::*;

    fn plugin_settings_file() -> (tempfile::TempDir, truckbed_plugin_host::SettingsSource) {
        let dir = tempfile::tempdir().unwrap();
        let file = dir.path().join("truckbed.toml");
        std::fs::write(&file, "[plugin.probe]\ngreeting = \"hi\"\n").unwrap();
        let source = plugin_settings_source(Arc::new(crate::config::registry()), file);
        (dir, source)
    }

    /// The way the plugin host asks for a plugin's settings.
    async fn read_plugin_settings() {
        let (_dir, source) = plugin_settings_file();
        let read = |id| truckbed_plugin_host::read_settings(&source, id);
        assert_eq!(read("probe").await.unwrap()["greeting"], "hi");
        assert!(read("other").await.unwrap().is_empty());
    }

    #[tokio::test(flavor = "multi_thread")]
    async fn plugin_settings_are_read_on_a_multi_threaded_runtime() {
        read_plugin_settings().await;
    }

    #[tokio::test]
    async fn plugin_settings_are_read_on_a_single_threaded_runtime() {
        read_plugin_settings().await;
    }

    #[test]
    fn plugin_settings_are_read_outside_a_runtime() {
        let (_dir, source) = plugin_settings_file();
        assert_eq!(source("probe")["greeting"], "hi");
        assert!(source("other").is_empty());
    }

    /// The folders are told apart by what they are, not by how they are written.
    #[test]
    fn one_folder_can_be_all_of_a_servers_folders() {
        let dir = tempfile::tempdir().unwrap();
        let folder = dir.path().join("all");
        let link = dir.path().join("link");
        std::os::unix::fs::symlink(&folder, &link).unwrap();
        let file = dir.path().join("truckbed.toml");
        let transcodes = format!("transcoding.transcode_dir = \"{}\"\n", link.display());
        std::fs::write(&file, transcodes).unwrap();
        let settings = crate::config::registry().load(Some(&file)).unwrap();
        let (data, cache) = (folder.clone(), folder.clone());
        let dirs = Dirs::resolve(Some(folder.clone()), Some(data), Some(cache)).unwrap();
        let lock = FolderLock::take(&dirs, &settings.settings).unwrap();
        assert_eq!(lock.conversions, link);
        assert!(!in_use_by_another(&link), "it is this server's own");
        assert!(FolderLock::take(&dirs, &settings.settings).is_err());
        drop(lock);
        FolderLock::take(&dirs, &settings.settings).unwrap();
    }

    /// Another server can end between the two steps of this one's start.
    #[tokio::test]
    async fn a_folder_another_server_had_at_the_locking_stays_unused() {
        let dir = tempfile::tempdir().unwrap();
        let folder = |name| Some(dir.path().join(name));
        let dirs = Dirs::resolve(folder("config"), folder("data"), folder("cache")).unwrap();
        let shared = dir.path().join("shared");
        let segment = shared.join("session-1/0.m4s");
        std::fs::create_dir_all(segment.parent().unwrap()).unwrap();
        std::fs::write(&segment, "video").unwrap();
        let file = dir.path().join("truckbed.toml");
        let named = format!("transcoding.transcode_dir = \"{}\"\n", shared.display());
        std::fs::write(&file, named).unwrap();
        let settings = crate::config::registry()
            .load(Some(&file))
            .unwrap()
            .settings;

        // Locked as another process does it: this one's list of its locks doesn't have it.
        let (_, other) = try_lock(&shared, true).unwrap();
        assert!(other.is_some());
        let lock = FolderLock::take(&dirs, &settings).unwrap();
        drop(other);
        assert!(!in_use_by_another(&shared), "the other server is gone");
        let started = start(&dirs, &settings, &lock, Default::default(), vec![])
            .await
            .unwrap();

        let used = &started.state.transcoder.config().work_dir;
        assert_eq!(*used, dirs.cache.join("transcodes"));
        assert!(segment.exists(), "the other server's playback is gone");
        let problems = started.state.startup_problems.iter();
        let fallbacks: Vec<_> = problems.filter(|p| p.code == "setting_fallback").collect();
        assert_eq!(fallbacks.len(), 1, "{fallbacks:?}");
        assert_eq!(fallbacks[0].params["setting"], "transcoding.transcode_dir");
        let reason = format!("{}: in use by another TruckBed server", shared.display());
        assert_eq!(fallbacks[0].detail, Some(reason));
    }

    /// The cleanup runs in a server that is no demo any more, too: the first round is at its
    /// start.
    #[tokio::test]
    async fn a_started_server_deletes_the_idle_demo_visitors() {
        let dir = tempfile::tempdir().unwrap();
        let folder = |name| Some(dir.path().join(name));
        let dirs = Dirs::resolve(folder("config"), folder("data"), folder("cache")).unwrap();
        let settings = crate::config::registry().load(None).unwrap().settings;
        let lock = FolderLock::take(&dirs, &settings).unwrap();
        let db = Db::open(&dirs.data.join("truckbed.db")).await.unwrap();
        let mut ids = Vec::new();
        for name in ["visitor-idle", "visitor-active"] {
            let new = truckbed_db::users::NewVisitor {
                username: name.into(),
                display_name: "Visitor".into(),
                password_hash: truckbed_auth::NO_PASSWORD.into(),
            };
            let entered = truckbed_db::users::enter(&db, &new, 9, 0).await.unwrap();
            ids.push(entered.unwrap().id);
        }
        let two_days_ago = truckbed_db::now_ms() - 2 * 24 * 3_600_000;
        truckbed_db::sqlx::query("UPDATE users SET created_at = ? WHERE id = ?")
            .bind(two_days_ago)
            .bind(ids[0])
            .execute(db.pool())
            .await
            .unwrap();

        let started = start(&dirs, &settings, &lock, Default::default(), vec![])
            .await
            .unwrap();
        let mut bus = started.state.bus.subscribe();
        let is_there = async |id| truckbed_db::users::get(&db, id).await.unwrap().is_some();
        let deadline = tokio::time::Instant::now() + Duration::from_secs(10);
        while is_there(ids[0]).await {
            let next = tokio::time::timeout_at(deadline, bus.recv()).await;
            next.expect("the idle visitor is deleted within 10 s")
                .unwrap();
        }
        assert!(is_there(ids[1]).await, "the active one stays");
    }
}
