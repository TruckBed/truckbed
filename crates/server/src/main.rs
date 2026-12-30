use std::path::PathBuf;
use std::time::Duration;

use anyhow::Context;
use clap::{Parser, Subcommand};
use truckbed_api::dto::Problem;
use truckbed_server::config::{self, Dirs, LoggingSettings, ServerSettings};

/// The TruckBed media server.
#[derive(Debug, Parser)]
#[command(version, about)]
struct Cli {
    /// Directory holding truckbed.toml.
    #[arg(long, env = "TRUCKBED_CONFIG_DIR", global = true)]
    config_dir: Option<PathBuf>,
    /// Directory for the database, metadata and images.
    #[arg(long, env = "TRUCKBED_DATA_DIR", global = true)]
    data_dir: Option<PathBuf>,
    /// Directory for transcodes and other disposable files.
    #[arg(long, env = "TRUCKBED_CACHE_DIR", global = true)]
    cache_dir: Option<PathBuf>,

    #[command(subcommand)]
    command: Option<Command>,
}

#[derive(Debug, Subcommand)]
enum Command {
    /// Run the server (default).
    Serve,
    /// Print the OpenAPI document (source of openapi.json).
    Openapi,
    /// Print the JSON Schema of all settings (source of settings.schema.json).
    SettingsSchema,
    /// Print the effective settings after file and env overrides, as JSON.
    Settings,
    /// Exit 0 if a server is answering on the configured bind address (container HEALTHCHECK).
    Healthcheck,
    /// Make the qualities of the videos under the given folders ahead of time.
    ///
    /// They go into the folder `transcoding.prepared_dir` names, where a server with the
    /// same settings finds them and plays them without converting anything. Every quality,
    /// audio track and image subtitle the web player can ask for is made, one at a time,
    /// and what is there already is left as it is. Exits with 1 if a making failed.
    ///
    /// Run it with the settings and the environment the server runs with, and one at a
    /// time. It never touches the server's database, so the server may be running.
    Prepare {
        /// List what isn't there yet and make nothing. Exits with 1 if anything is missing.
        #[arg(long, conflicts_with_all = ["dry_run", "prune"])]
        check: bool,
        /// List every quality the folders need, each with the room it takes at most.
        /// Makes and writes nothing.
        #[arg(long, conflicts_with = "prune")]
        dry_run: bool,
        /// Remove what the store holds beyond what the folders need: what a stopped run
        /// left half made, qualities nothing asks for any more, and the qualities of files
        /// that are gone. Give every library folder: a file under none of them counts as
        /// gone. A folder that isn't there or holds no video is refused, and nothing is
        /// removed.
        #[arg(long)]
        prune: bool,
        /// The library folders.
        #[arg(required = true)]
        folders: Vec<PathBuf>,
    },
}

/// The stack the command runs on. A debug build takes more than 1 MiB of it to build the
/// API's router.
const STACK_SIZE: usize = 8 * 1024 * 1024;

/// Runs the command on a thread of its own. The first thread's stack is as large as the
/// system says (`ulimit -s`), which can be too small, so nothing else happens on it.
fn main() -> anyhow::Result<()> {
    let command = std::thread::Builder::new()
        .name("main".into())
        .stack_size(STACK_SIZE)
        .spawn(run)
        .context("cannot start the thread the command runs on")?;
    command
        .join()
        .unwrap_or_else(|panic| std::panic::resume_unwind(panic))
}

fn run() -> anyhow::Result<()> {
    let Cli {
        config_dir,
        data_dir,
        cache_dir,
        command,
    } = Cli::parse();
    let registry = config::registry();
    // The settings as the file and the environment set them; the commands that only print
    // the contract don't read them.
    let load = || -> anyhow::Result<(Dirs, truckbed_settings::Loaded)> {
        let dirs = Dirs::resolve(config_dir, data_dir, cache_dir)?;
        let loaded = registry
            .load(Some(&dirs.config_file()))
            .context("cannot load settings")?;
        Ok((dirs, loaded))
    };

    match command.unwrap_or(Command::Serve) {
        Command::Openapi => {
            println!("{}", truckbed_api::openapi().to_pretty_json()?);
            Ok(())
        }
        Command::SettingsSchema => {
            println!("{}", serde_json::to_string_pretty(&registry.json_schema())?);
            Ok(())
        }
        Command::Settings => {
            let (_, loaded) = load()?;
            let effective = registry.redact(loaded.settings.to_json());
            println!("{}", serde_json::to_string_pretty(&effective)?);
            Ok(())
        }
        Command::Healthcheck => {
            let (_, loaded) = load()?;
            let server: ServerSettings = loaded.settings.get();
            let bind = server.bind_addr().map_err(anyhow::Error::msg)?;
            tokio::runtime::Runtime::new()?.block_on(truckbed_server::healthcheck(
                truckbed_server::probe_addr(bind),
            ))
        }
        Command::Prepare {
            check,
            dry_run,
            prune,
            folders,
        } => {
            use truckbed_server::prepare::{self, Mode};
            let (dirs, loaded) = load()?;
            // The listing goes to stdout, so the log goes to stderr.
            tracing_subscriber::fmt()
                .with_writer(std::io::stderr)
                .with_env_filter(prepare::log_filter(&loaded.settings.get()))
                .init();
            for warning in &loaded.warnings {
                tracing::warn!("{warning}");
            }
            let mode = match (check, dry_run, prune) {
                (true, _, _) => Mode::Check,
                (_, true, _) => Mode::DryRun,
                (_, _, true) => Mode::Prune,
                _ => Mode::Make,
            };
            let runtime = tokio::runtime::Runtime::new()?;
            let well = runtime.block_on(prepare::run(&dirs, &loaded.settings, mode, &folders))?;
            runtime.shutdown_timeout(Duration::from_secs(5));
            if !well {
                std::process::exit(1);
            }
            Ok(())
        }
        Command::Serve => {
            let (dirs, loaded) = load()?;
            let runtime = tokio::runtime::Runtime::new()?;
            let (logs, problem) =
                truckbed_server::init_logging(&loaded.settings.get::<LoggingSettings>())?;
            for warning in &loaded.warnings {
                tracing::warn!("{warning}");
            }
            let unknown = loaded.unknown.iter();
            let problems = problem
                .into_iter()
                .chain(unknown.map(truckbed_server::startup::setting_unknown))
                .collect();
            let lock = truckbed_server::startup::FolderLock::take(&dirs, &loaded.settings)?;
            let running = serve(&dirs, &loaded.settings, &lock, logs, problems);
            let restart = runtime.block_on(running)?;
            // Connections, encoders and the database are closed by now; background workers
            // (scans) get a moment to notice, then are dropped.
            runtime.shutdown_timeout(Duration::from_secs(5));
            // Before a restart: the new copy takes the folders itself.
            drop(lock);
            if restart {
                tracing::warn!("restarting");
                return Err(truckbed_server::restart_process());
            }
            Ok(())
        }
    }
}

/// Runs the server until it stops. `problems`: what went wrong before it. `true`: it stopped to restart.
async fn serve(
    dirs: &Dirs,
    settings: &truckbed_settings::Settings,
    lock: &truckbed_server::startup::FolderLock,
    logs: truckbed_events::LogBuffer,
    problems: Vec<Problem>,
) -> anyhow::Result<bool> {
    let server: ServerSettings = settings.get();
    tracing::info!(
        version = env!("CARGO_PKG_VERSION"),
        config = %dirs.config.display(),
        data = %dirs.data.display(),
        cache = %dirs.cache.display(),
        "starting TruckBed"
    );
    let bind = server.bind_addr().map_err(anyhow::Error::msg)?;
    // First, so a port that is taken ends startup before it changes anything. Connections
    // made while the server starts wait until it answers.
    let listener = tokio::net::TcpListener::bind(bind)
        .await
        .with_context(|| format!("cannot listen on {bind}"))?;
    let started = truckbed_server::startup::start(dirs, settings, lock, logs, problems).await?;
    tracing::info!(addr = %listener.local_addr()?, "listening");
    let app = truckbed_server::app(started.state.clone(), &server);
    // Queued before the first connection is taken, so no answer comes before it.
    truckbed_server::startup::scan_on_start(settings, &started.state.library).await;
    let (lifecycle, draining) = (started.state.clone(), started.state.clone());
    let result = truckbed_server::serve(
        listener,
        app,
        Duration::from_secs(server.shutdown_grace_secs),
        async move { lifecycle.lifecycle.requested().await },
        move || draining.lifecycle.begin_shutdown(),
    )
    .await;
    // Playbacks still running end here, so their watch history entries are finished.
    truckbed_api::playbacks::finish_all(&started.state).await;
    started.state.transcoder.stop_all().await;
    // The samples still in memory are written before the database closes.
    started.state.metrics.stop().await;
    // Notifications being sent get a moment; the subscriber's database reads finish first.
    started.state.notifications.stop().await;
    started.db.close().await;
    result.map(|()| started.state.lifecycle.restart_requested())
}
