//! The server binary, run as a separate process: its commands, and starting with settings
//! it can't use.

use std::io::{BufRead, BufReader, Read, Write};
use std::net::{SocketAddr, TcpStream};
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::sync::mpsc;
use std::time::{Duration, Instant};

use serde_json::{Value, json};

/// The server binary with every folder in `dir` and `env` set.
fn server(dir: &Path, env: &[(&str, &str)]) -> Command {
    server_with(dir, &dir.join("data"), &dir.join("cache"), env)
}

/// The server binary with these folders and `env` set. It asks nothing of the metadata
/// provider unless `env` turns that on: a test's result and time must not depend on the network.
fn server_with(config: &Path, data: &Path, cache: &Path, env: &[(&str, &str)]) -> Command {
    let mut command = Command::new(env!("CARGO_BIN_EXE_truckbed-server"));
    command
        .arg("--config-dir")
        .arg(config)
        .arg("--data-dir")
        .arg(data)
        .arg("--cache-dir")
        .arg(cache)
        .env_remove("RUST_LOG")
        .env_remove("TRUCKBED__LOGGING__LEVEL")
        .env_remove("TRUCKBED__TRANSCODING__TRANSCODE_DIR")
        .env_remove("TRUCKBED__TRANSCODING__PREPARED_DIR")
        .env("TRUCKBED__METADATA__TMDB_ENABLED", "false");
    for (key, value) in env {
        command.env(key, value);
    }
    command
}

/// `truckbed-server settings` with `dir` as the config folder and `env` set, parsed.
fn effective_settings(dir: &Path, env: &[(&str, &str)]) -> serde_json::Value {
    let out = server(dir, env)
        .arg("settings")
        .output()
        .expect("the server binary runs");
    assert!(
        out.status.success(),
        "settings failed: {}",
        String::from_utf8_lossy(&out.stderr)
    );
    serde_json::from_slice(&out.stdout).expect("the settings command prints JSON")
}

#[test]
fn the_transcode_folder_comes_from_the_file_or_the_environment() {
    let dir = tempfile::tempdir().unwrap();
    std::fs::write(
        dir.path().join("truckbed.toml"),
        "[transcoding]\ntranscode_dir = \"/from/file\"\n",
    )
    .unwrap();
    let from_file = effective_settings(dir.path(), &[]);
    assert_eq!(from_file["transcoding"]["transcode_dir"], "/from/file");
    let from_env = effective_settings(
        dir.path(),
        &[("TRUCKBED__TRANSCODING__TRANSCODE_DIR", "/from/env")],
    );
    assert_eq!(from_env["transcoding"]["transcode_dir"], "/from/env");
}

#[test]
fn a_password_of_digits_works_from_the_environment_and_is_never_printed() {
    let dir = tempfile::tempdir().unwrap();
    let env = [
        ("TRUCKBED__EMAIL__SMTP_PASSWORD", "12345678"),
        ("TRUCKBED__SERVER__NAME", "1984"),
        ("TRUCKBED__SERVER__SHUTDOWN_GRACE_SECS", "7"),
    ];
    let settings = effective_settings(dir.path(), &env);
    assert_eq!(settings["email"]["smtp_password"], "********");
    assert_eq!(settings["server"]["name"], "1984");
    assert_eq!(settings["server"]["shutdown_grace_secs"], 7);

    // In the file it has to be a string; the error says so without printing it.
    let file = dir.path().join("truckbed.toml");
    std::fs::write(&file, "email.smtp_password = 12345678\n").unwrap();
    let out = server(dir.path(), &[]).output().unwrap();
    assert!(!out.status.success());
    let printed = [out.stdout, out.stderr].concat();
    let printed = String::from_utf8_lossy(&printed);
    assert!(printed.contains("email.smtp_password"), "{printed}");
    assert!(!printed.contains("12345678"), "{printed}");
}

/// Writes the config file of a server that [`Running::run`] can follow, with `settings` added:
/// it listens on a free port and logs as JSON.
fn configure(dir: &Path, settings: &str) {
    std::fs::write(
        dir.join("truckbed.toml"),
        format!("server.bind = \"127.0.0.1:0\"\nlogging.format = \"json\"\n{settings}"),
    )
    .unwrap();
}

/// A running server, stopped when dropped.
struct Running {
    child: Child,
    addr: SocketAddr,
    /// The log lines up to "listening".
    log: Vec<Value>,
    /// The lines after it.
    lines: mpsc::Receiver<String>,
    /// The first admin's token.
    token: String,
}

impl Drop for Running {
    fn drop(&mut self) {
        let _ = self.child.kill();
        let _ = self.child.wait();
    }
}

impl Running {
    /// Starts the server on a free port with `settings` added to its config file, waits until
    /// it listens and creates the admin. Fails when the server ends instead.
    fn start(dir: &Path, settings: &str, env: &[(&str, &str)]) -> Self {
        let mut running = Self::launch(dir, settings, env);
        running.set_up(dir);
        running
    }

    /// [`start`](Self::start) without creating the admin.
    fn launch(dir: &Path, settings: &str, env: &[(&str, &str)]) -> Self {
        configure(dir, settings);
        Self::run(server(dir, env))
    }

    /// Runs `server`, whose folder is [`configure`]d, and waits until it listens.
    fn run(mut server: Command) -> Self {
        let mut child = server
            .env("TRUCKBED__TRANSCODING__HARDWARE_ACCELERATION", "none")
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .spawn()
            .expect("the server binary runs");
        let stdout = BufReader::new(child.stdout.take().unwrap());
        let (sender, lines) = mpsc::channel();
        // Reads until the server ends, so its log never fills the pipe.
        std::thread::spawn(move || {
            for line in stdout.lines().map_while(Result::ok) {
                let _ = sender.send(line);
            }
        });
        let mut running = Self {
            child,
            addr: SocketAddr::from(([127, 0, 0, 1], 0)),
            log: Vec::new(),
            lines,
            token: String::new(),
        };
        running.wait_until_listening();
        running
    }

    /// Reads the log until the server says it listens, and notes the address.
    fn wait_until_listening(&mut self) {
        let deadline = Instant::now() + Duration::from_secs(60);
        loop {
            let left = deadline.saturating_duration_since(Instant::now());
            let Ok(line) = self.lines.recv_timeout(left) else {
                let stderr = self.stop();
                panic!(
                    "the server didn't start listening: {stderr}\n{:#?}",
                    self.log
                );
            };
            let line: Value = serde_json::from_str(&line).expect("the log is JSON");
            let addr = (line["message"] == "listening")
                .then(|| line["addr"].as_str().unwrap().parse().unwrap());
            self.log.push(line);
            if let Some(addr) = addr {
                self.addr = addr;
                return;
            }
        }
    }

    /// Kills the server, unless it has ended; what it wrote to stderr.
    fn stop(&mut self) -> String {
        let _ = self.child.kill();
        let mut stderr = String::new();
        let pipe = self.child.stderr.as_mut().unwrap();
        pipe.read_to_string(&mut stderr).unwrap();
        stderr
    }

    /// Creates the first admin with the setup token in the config folder.
    fn set_up(&mut self, dir: &Path) {
        let setup_token = std::fs::read_to_string(dir.join("setup-token")).unwrap();
        let (status, admin) = self.request(
            "POST",
            "/setup",
            Some(json!({
                "setupToken": setup_token.trim(),
                "username": "admin",
                "password": "correct horse battery",
            })),
        );
        assert_eq!(status, 201, "{admin}");
        self.token = admin["token"].as_str().unwrap().to_owned();
    }

    /// Sends a request to the API as the admin; the status and the JSON answer.
    fn request(&self, method: &str, path: &str, body: Option<Value>) -> (u16, Value) {
        let body = body.map(|b| b.to_string()).unwrap_or_default();
        let auth = if self.token.is_empty() {
            String::new()
        } else {
            format!("Authorization: Bearer {}\r\n", self.token)
        };
        let mut stream = TcpStream::connect(self.addr).unwrap();
        stream
            .set_read_timeout(Some(Duration::from_secs(30)))
            .unwrap();
        write!(
            stream,
            "{method} /api/v1{path} HTTP/1.1\r\nHost: localhost\r\n{auth}\
             Content-Type: application/json\r\nContent-Length: {}\r\n\
             Connection: close\r\n\r\n{body}",
            body.len()
        )
        .unwrap();
        let mut response = String::new();
        stream.read_to_string(&mut response).unwrap();
        let (head, body) = response.split_once("\r\n\r\n").expect("a response head");
        let status = head
            .split(' ')
            .nth(1)
            .and_then(|s| s.parse().ok())
            .unwrap_or_else(|| panic!("no status in {head}"));
        if body.is_empty() {
            return (status, Value::Null);
        }
        let body = serde_json::from_str(body)
            .unwrap_or_else(|e| panic!("the answer isn't JSON ({e}): {response}"));
        (status, body)
    }

    /// Fetches a path of the server as the admin: the status, and the body as it was sent.
    fn fetch(&self, path: &str) -> (u16, Vec<u8>) {
        let mut stream = TcpStream::connect(self.addr).unwrap();
        stream
            .set_read_timeout(Some(Duration::from_secs(30)))
            .unwrap();
        let token = &self.token;
        write!(
            stream,
            "GET {path} HTTP/1.1\r\nHost: localhost\r\nAuthorization: Bearer {token}\r\n\
             Connection: close\r\n\r\n"
        )
        .unwrap();
        let mut response = Vec::new();
        stream.read_to_end(&mut response).unwrap();
        let end = response.windows(4).position(|bytes| bytes == b"\r\n\r\n");
        let end = end.expect("a response head");
        let head = String::from_utf8_lossy(&response[..end]).into_owned();
        let status = head.split(' ').nth(1).and_then(|s| s.parse().ok());
        let status = status.unwrap_or_else(|| panic!("no status in {head}"));
        (status, response.split_off(end + 4))
    }

    /// What the library workers are doing.
    fn activity(&self) -> Value {
        let (status, activity) = self.request("GET", "/libraries/activity", None);
        assert_eq!(status, 200, "{activity}");
        activity
    }

    /// Waits until no scan runs or waits and `done` says so of the activity too.
    fn wait_until(&self, what: &str, done: impl Fn(&Value) -> bool) {
        let deadline = Instant::now() + Duration::from_secs(120);
        loop {
            let activity = self.activity();
            if !is_scanning(&activity) && done(&activity) {
                return;
            }
            assert!(
                Instant::now() < deadline,
                "{what}: not within two minutes: {activity}"
            );
            std::thread::sleep(Duration::from_millis(50));
        }
    }

    /// Waits until every library is scanned and the index has read each of its `files`.
    fn wait_until_indexed(&self, files: usize) {
        self.wait_until("the library is indexed", |activity| {
            let index = &activity["index"];
            index["state"] == "done" && index["files"] == files
        });
    }

    /// Waits until every scan asked for so far is over.
    fn wait_until_scanned(&self) {
        self.wait_until("the libraries are scanned", |_| true);
    }

    /// Adds a library of movies; its id.
    fn add_movies(&self, name: &str, folder: &Path) -> i64 {
        let library = json!({"name": name, "kind": "movies", "paths": [folder]});
        let (status, library) = self.request("POST", "/libraries", Some(library));
        assert_eq!(status, 201, "{library}");
        library["id"].as_i64().unwrap()
    }

    /// The titles a library lists, sorted.
    fn titles(&self, library: i64) -> Vec<String> {
        let (status, page) = self.request("GET", &format!("/libraries/{library}/items"), None);
        assert_eq!(status, 200, "{page}");
        let titles = page["items"].as_array().unwrap().iter();
        let mut titles: Vec<String> = titles
            .map(|title| title["title"].as_str().unwrap().to_owned())
            .collect();
        titles.sort();
        titles
    }

    /// The `setting_fallback` problems the dashboard lists.
    fn fallbacks(&self) -> Vec<Value> {
        self.problems("setting_fallback")
    }

    /// The problems with this code the dashboard lists.
    fn problems(&self, code: &str) -> Vec<Value> {
        let (status, problems) = self.request("GET", "/system/problems", None);
        assert_eq!(status, 200, "{problems}");
        let problems = problems.as_array().unwrap().iter();
        problems.filter(|p| p["code"] == code).cloned().collect()
    }

    /// Checks that the server started without exactly these keys, each with the place that
    /// sets it: one warning in the log and one entry in the dashboard's list for each.
    #[track_caller]
    fn left_out(&self, keys: &[(&str, &str)]) {
        let listed = self.problems("setting_unknown");
        assert!(listed.iter().all(|p| p["severity"] == "warning"));
        let listed: Vec<&Value> = listed.iter().map(|p| &p["params"]).collect();
        let wanted: Vec<Value> = keys
            .iter()
            .map(|(key, place)| json!({"setting": key, "place": place}))
            .collect();
        assert_eq!(listed, wanted.iter().collect::<Vec<_>>());
        let warnings: Vec<&str> = self
            .log
            .iter()
            .filter(|line| line["level"] == "WARN")
            .filter_map(|line| line["message"].as_str())
            .filter(|message| message.contains("names no setting"))
            .collect();
        assert_eq!(warnings.len(), keys.len(), "{warnings:?}");
        for ((key, place), warning) in keys.iter().zip(warnings) {
            assert!(
                warning.contains(key) && warning.contains(place),
                "{key}, {place}: {warning}"
            );
        }
    }

    /// Whether a warning before "listening" contains `text`.
    fn warned(&self, text: &str) -> bool {
        self.log.iter().any(|line| {
            line["level"] == "WARN" && line["message"].as_str().is_some_and(|m| m.contains(text))
        })
    }
}

/// Whether the library activity shows a scan, running or queued.
fn is_scanning(activity: &Value) -> bool {
    !activity["running"].is_null() || activity["queued"] != json!([])
}

/// Runs a server that has to end by itself with an error; what it printed.
fn refused(mut server: Command) -> String {
    let mut child = server
        .env("TRUCKBED__TRANSCODING__HARDWARE_ACCELERATION", "none")
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .expect("the server binary runs");
    let (ended, rx) = mpsc::channel();
    let (mut stdout, mut stderr) = (child.stdout.take().unwrap(), child.stderr.take().unwrap());
    // Both pipes close when the server ends.
    std::thread::spawn(move || {
        let mut printed = String::new();
        let read = stdout
            .read_to_string(&mut printed)
            .and_then(|_| stderr.read_to_string(&mut printed));
        let _ = ended.send(read.map(|_| printed));
    });
    let Ok(printed) = rx.recv_timeout(Duration::from_secs(20)) else {
        let _ = child.kill();
        let _ = child.wait();
        panic!("the server went on running");
    };
    let printed = printed.unwrap();
    assert!(!child.wait().unwrap().success(), "{printed}");
    printed
}

/// Whether a server answers `/health` at `addr`, asked the way the container does.
fn healthy(dir: &Path, addr: SocketAddr) -> bool {
    server(dir, &[("TRUCKBED__SERVER__BIND", &addr.to_string())])
        .arg("healthcheck")
        .output()
        .expect("the server binary runs")
        .status
        .success()
}

/// Puts a playback's folder into a conversion folder; the segment in it.
fn add_playback(conversions: &Path) -> PathBuf {
    let segment = conversions.join("session-1/0.m4s");
    std::fs::create_dir_all(segment.parent().unwrap()).unwrap();
    std::fs::write(&segment, "video").unwrap();
    segment
}

#[test]
fn a_second_server_on_the_same_folders_is_refused_and_touches_nothing() {
    let dir = tempfile::tempdir().unwrap();
    let mut first = Running::launch(dir.path(), "", &[]);
    let token = std::fs::read_to_string(dir.path().join("setup-token")).unwrap();
    let segment = add_playback(&dir.path().join("cache/transcodes"));

    let same = first.addr.to_string();
    let other = tempfile::tempdir().unwrap();
    let other_address = [("TRUCKBED__SERVER__BIND", "127.0.0.1:0")];
    for (what, second) in [
        (
            "the same address",
            server(dir.path(), &[("TRUCKBED__SERVER__BIND", &same)]),
        ),
        ("another address", server(dir.path(), &other_address)),
        (
            "only the same cache",
            server_with(
                other.path(),
                other.path(),
                &dir.path().join("cache"),
                &other_address,
            ),
        ),
    ] {
        let printed = refused(second);
        assert!(
            printed.contains("is in use by another"),
            "{what}: {printed}"
        );
        assert!(segment.exists(), "{what}: the playback's folder is gone");
        assert_eq!(
            std::fs::read_to_string(dir.path().join("setup-token")).unwrap(),
            token,
            "{what}"
        );
        assert!(healthy(dir.path(), first.addr), "{what}");
    }

    // The token still works, and what a killed server leaves behind blocks nothing.
    first.set_up(dir.path());
    drop(first);
    let again = Running::launch(dir.path(), "", &[]);
    assert!(healthy(dir.path(), again.addr));
}

/// A server deletes the playbacks it finds in its conversion folder when it starts. Two servers
/// with folders of their own can still be given one conversion folder: the one the first
/// server's settings name, or the one it has in its cache. The second leaves it alone, says so
/// and converts in its own cache folder.
#[test]
fn a_second_server_on_the_same_conversion_folder_starts_on_its_own() {
    for named in [true, false] {
        let (first_dir, dir) = (tempfile::tempdir().unwrap(), tempfile::tempdir().unwrap());
        let (settings, folder) = if named {
            let folder = first_dir.path().join("conversions");
            let settings = format!("transcoding.transcode_dir = {}\n", json!(folder));
            (settings, folder)
        } else {
            (String::new(), first_dir.path().join("cache/transcodes"))
        };
        let first = Running::launch(first_dir.path(), &settings, &[]);
        let segment = add_playback(&folder);
        // A file made in the folder and removed again changes this too.
        let changed = || std::fs::metadata(&folder).unwrap().modified().unwrap();
        let before = changed();

        let shared = format!("transcoding.transcode_dir = {}\n", json!(folder));
        let left_over = add_playback(&dir.path().join("cache/transcodes"));
        let second = Running::start(dir.path(), &shared, &[]);
        assert!(healthy(dir.path(), second.addr));
        assert!(segment.exists(), "the playback's folder is gone");
        assert_eq!(changed(), before, "the second server wrote into the folder");
        assert!(healthy(first_dir.path(), first.addr));
        assert!(!left_over.exists(), "the second server has another folder");

        let problems = second.fallbacks();
        assert_eq!(problems.len(), 1, "{problems:?}");
        assert_eq!(problems[0]["severity"], "warning");
        assert_eq!(
            problems[0]["params"],
            json!({"setting": "transcoding.transcode_dir"})
        );
        let reason = format!("{}: in use by another TruckBed server", folder.display());
        assert_eq!(problems[0]["detail"], json!(reason));
        assert!(second.warned("transcoding.transcode_dir can't be used"));

        // What a killed server leaves behind blocks nothing.
        let token = second.token.clone();
        drop((first, second));
        let mut second = Running::launch(dir.path(), &shared, &[]);
        second.token = token;
        assert!(healthy(dir.path(), second.addr));
        assert_eq!(second.fallbacks(), [] as [Value; 0]);
        assert!(!segment.exists(), "a playback that is over is still there");
    }
}

/// Another server's settings can name the conversion folder this one has in its cache. There
/// is no other to use then, also where this one's settings name the same.
#[test]
fn a_server_whose_default_conversion_folder_another_has_is_refused_and_touches_nothing() {
    let (first_dir, dir) = (tempfile::tempdir().unwrap(), tempfile::tempdir().unwrap());
    let folder = dir.path().join("cache/transcodes");
    let named = format!("transcoding.transcode_dir = {}\n", json!(folder));
    let first = Running::launch(first_dir.path(), &named, &[]);
    let segment = add_playback(&folder);
    for settings in ["", &named] {
        configure(dir.path(), settings);
        let printed = refused(server(dir.path(), &[]));
        let wanted = format!(
            "{} is in use by another TruckBed server: stop that one",
            folder.display()
        );
        assert!(printed.contains(&wanted), "{printed}");
        assert!(segment.exists(), "the playback's folder is gone");
        assert!(!dir.path().join("data/truckbed.db").exists());
        assert!(!dir.path().join("setup-token").exists());
        assert!(healthy(first_dir.path(), first.addr));
    }
}

/// A server doesn't use a conversion folder another one has, so it can't be saved. The server's
/// own can, and a new one is the server's from its restart on.
#[test]
fn a_conversion_folder_is_saved_unless_another_server_has_it() {
    let (first_dir, dir) = (tempfile::tempdir().unwrap(), tempfile::tempdir().unwrap());
    let folder = first_dir.path().join("conversions");
    let settings = format!("transcoding.transcode_dir = {}\n", json!(folder));
    let mut first = Running::start(first_dir.path(), &settings, &[]);
    let second = Running::start(dir.path(), "", &[]);
    let file = dir.path().join("truckbed.toml");
    let before = std::fs::read_to_string(&file).unwrap();
    let save = |server: &Running, folder: &Path| {
        let fields = json!({"transcode_dir": folder});
        server.request("PUT", "/settings/transcoding", Some(fields))
    };
    let import = json!({"toml": settings});
    for (status, error) in [
        save(&second, &folder),
        second.request("POST", "/settings/import", Some(import)),
    ] {
        assert_eq!(status, 400, "{error}");
        let message = error["message"].as_str().unwrap();
        let wanted = format!("transcode_dir: `{}` is in use by another", folder.display());
        assert!(message.contains(&wanted), "{message}");
        assert_eq!(std::fs::read_to_string(&file).unwrap(), before);
    }

    let (status, view) = save(&first, &folder);
    assert_eq!(status, 200, "{view}");
    let new = first_dir.path().join("new");
    let (status, view) = save(&first, &new);
    assert_eq!(status, 200, "{view}");
    let (status, error) = save(&second, &folder);
    assert_eq!(
        status, 400,
        "it is the first server's until that restarts: {error}"
    );
    let (status, _) = first.request("POST", "/system/restart", None);
    assert_eq!(status, 202);
    first.wait_until_listening();
    let (status, error) = save(&second, &new);
    assert_eq!(status, 400, "{error}");
    let (status, view) = save(&second, &folder);
    assert_eq!(status, 200, "{view}");
}

/// The restarted server is the same process, so the test can follow it.
#[test]
fn a_restart_takes_the_folders_again() {
    let dir = tempfile::tempdir().unwrap();
    let mut server = Running::start(dir.path(), "", &[]);
    let (status, _) = server.request("POST", "/system/restart", None);
    assert_eq!(status, 202);
    server.wait_until_listening();
    assert!(healthy(dir.path(), server.addr));
    assert!(refused(self::server(dir.path(), &[])).contains("is in use by another"));
}

/// `server`, started where the system gives a process's first thread 1 MiB of stack.
fn with_a_small_stack(server: &Command) -> Command {
    let mut shell = Command::new("sh");
    shell
        .args(["-c", "ulimit -s 1024 && exec \"$0\" \"$@\""])
        .arg(server.get_program())
        .args(server.get_args());
    for (key, value) in server.get_envs() {
        match value {
            Some(value) => shell.env(key, value),
            None => shell.env_remove(key),
        };
    }
    shell
}

/// Building the API's router and describing the API each take more than that in a debug build.
#[test]
fn a_small_stack_from_the_system_is_enough() {
    let dir = tempfile::tempdir().unwrap();
    configure(dir.path(), "");
    let mut running = Running::run(with_a_small_stack(&server(dir.path(), &[])));
    let answers = healthy(dir.path(), running.addr);
    assert!(answers, "it doesn't answer: {}", running.stop());

    let mut openapi = server(dir.path(), &[]);
    openapi.arg("openapi");
    let out = with_a_small_stack(&openapi).output().unwrap();
    assert!(out.status.success(), "{}: {}", out.status, said(&out));
    let contract: Value = serde_json::from_slice(&out.stdout).expect("the contract is JSON");
    assert!(contract["paths"].is_object());
}

/// Docker kills a container 10 seconds after asking it to stop. A connection that never
/// finishes, like a paused video's, uses up the whole grace period, and the server still has
/// watch history, conversions and the database to close after it.
#[test]
fn a_stop_with_a_connection_open_ends_before_docker_kills_it() {
    let dir = tempfile::tempdir().unwrap();
    let mut server = Running::start(dir.path(), "", &[]);
    // A request whose body never comes. The server asks for it, so it is being handled.
    let mut open = TcpStream::connect(server.addr).unwrap();
    open.set_read_timeout(Some(Duration::from_secs(30)))
        .unwrap();
    write!(
        open,
        "POST /api/v1/auth/login HTTP/1.1\r\nHost: localhost\r\nExpect: 100-continue\r\n\
         Content-Type: application/json\r\nContent-Length: 10\r\n\r\n"
    )
    .unwrap();
    let mut answer = [0; 12];
    open.read_exact(&mut answer).unwrap();
    assert_eq!(&answer, b"HTTP/1.1 100");

    let asked = Instant::now();
    let pid = server.child.id().to_string();
    assert!(
        Command::new("kill")
            .args(["-TERM", &pid])
            .status()
            .unwrap()
            .success()
    );
    let status = server.child.wait().unwrap();
    let took = asked.elapsed();
    assert!(status.success(), "{status}");
    assert!(took < Duration::from_secs(10), "{took:?}");
    let wal = dir.path().join("data/truckbed.db-wal");
    assert!(!wal.exists(), "the database was closed");
}

#[test]
fn a_taken_port_ends_startup_before_anything_is_written() {
    let dir = tempfile::tempdir().unwrap();
    let taken = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
    let addr = taken.local_addr().unwrap().to_string();
    let printed = refused(server(dir.path(), &[("TRUCKBED__SERVER__BIND", &addr)]));
    assert!(
        printed.contains(&format!("cannot listen on {addr}")),
        "{printed}"
    );
    assert!(!dir.path().join("data/truckbed.db").exists());
    assert!(!dir.path().join("setup-token").exists());
}

/// A path no platform can create a folder at: below a regular file.
fn uncreatable(dir: &Path) -> String {
    let file = dir.join("a-file");
    std::fs::write(&file, "").unwrap();
    file.join("transcodes").to_str().unwrap().to_owned()
}

#[test]
fn an_unusable_conversion_folder_falls_back_to_the_cache() {
    let dir = tempfile::tempdir().unwrap();
    let folder = uncreatable(dir.path());
    let settings = format!("transcoding.transcode_dir = {}\n", json!(folder));
    let server = Running::start(dir.path(), &settings, &[]);
    let problems = server.fallbacks();
    assert_eq!(problems.len(), 1, "{problems:?}");
    assert_eq!(problems[0]["severity"], "warning");
    assert_eq!(
        problems[0]["params"],
        json!({"setting": "transcoding.transcode_dir"})
    );
    let detail = problems[0]["detail"].as_str().unwrap();
    assert!(detail.starts_with(&folder), "{detail}");
    assert!(server.warned("transcoding.transcode_dir can't be used"));
    assert!(dir.path().join("cache/transcodes").is_dir());

    // Another setting of the section can still be saved, and the folder can be cleared.
    for fields in [json!({"max_height": 1080}), json!({"transcode_dir": null})] {
        let (status, view) = server.request("PUT", "/settings/transcoding", Some(fields));
        assert_eq!(status, 200, "{view}");
    }
}

#[test]
fn an_unusable_conversion_folder_from_the_environment_falls_back_too() {
    let dir = tempfile::tempdir().unwrap();
    let folder = uncreatable(dir.path());
    let env = [("TRUCKBED__TRANSCODING__TRANSCODE_DIR", folder.as_str())];
    let server = Running::start(dir.path(), "", &env);
    assert_eq!(server.fallbacks().len(), 1);
}

/// The folder of prepared qualities is one the server reads and never makes. One that isn't
/// there (a disk that is away, a mount that is missing) doesn't stop the server: it says so
/// once and goes on without the folder.
#[test]
fn a_missing_prepared_folder_is_reported_once_and_left_out() {
    let dir = tempfile::tempdir().unwrap();
    let folder = dir.path().join("prepared");
    let settings = format!("transcoding.prepared_dir = {}\n", json!(folder));
    let server = Running::start(dir.path(), &settings, &[]);
    let problems = server.fallbacks();
    assert_eq!(problems.len(), 1, "{problems:?}");
    assert_eq!(problems[0]["severity"], "warning");
    assert_eq!(
        problems[0]["params"],
        json!({"setting": "transcoding.prepared_dir"})
    );
    let detail = problems[0]["detail"].as_str().unwrap();
    assert!(detail.starts_with(folder.to_str().unwrap()), "{detail}");
    let warnings = server.log.iter().filter(|line| {
        let message = line["message"].as_str().unwrap_or_default();
        line["level"] == "WARN" && message.contains("transcoding.prepared_dir can't be used")
    });
    assert_eq!(warnings.count(), 1, "{:#?}", server.log);
    assert!(!folder.exists(), "the server doesn't create the folder");

    // Saving it again is refused, with the folder and why; once it is there, it is accepted,
    // and nothing is written into it.
    let name_it = json!({"prepared_dir": folder});
    let put = |fields: &Value| server.request("PUT", "/settings/transcoding", Some(fields.clone()));
    let (status, error) = put(&name_it);
    assert_eq!(status, 400, "{error}");
    let message = error["message"].as_str().unwrap();
    let named = format!("prepared_dir: `{}` can't be listed (", folder.display());
    assert!(message.contains(&named), "{message}");
    std::fs::create_dir(&folder).unwrap();
    let (status, view) = put(&name_it);
    assert_eq!(status, 200, "{view}");
    assert_eq!(std::fs::read_dir(&folder).unwrap().count(), 0);
}

#[test]
fn a_bad_log_filter_falls_back_to_info() {
    let dir = tempfile::tempdir().unwrap();
    let bad = "logging.level = \"info,truckbed_api=loud\"\n";
    let server = Running::start(dir.path(), bad, &[]);
    let problems = server.fallbacks();
    assert_eq!(problems.len(), 1, "{problems:?}");
    assert_eq!(problems[0]["params"], json!({"setting": "logging.level"}));
    let detail = problems[0]["detail"].as_str().unwrap();
    assert!(detail.contains("info,truckbed_api=loud"), "{detail}");
    assert!(server.warned("logging.level can't be used"));
}

/// Read as the name of a part of the server, a misspelled level would silence the log.
#[test]
fn a_misspelled_log_level_in_the_file_falls_back_to_info() {
    let dir = tempfile::tempdir().unwrap();
    let server = Running::start(dir.path(), "logging.level = \"inof\"\n", &[]);
    let problems = server.fallbacks();
    assert_eq!(problems.len(), 1, "{problems:?}");
    assert_eq!(problems[0]["params"], json!({"setting": "logging.level"}));
    assert!(server.warned("logging.level can't be used"));
}

/// `RUST_LOG` wins over the setting, and one that doesn't parse only leaves a warning: it
/// isn't a setting the dashboard could change.
#[test]
fn rust_log_wins_and_a_bad_one_falls_back() {
    let dir = tempfile::tempdir().unwrap();
    let bad = "logging.level = \"info,truckbed_api=loud\"\n";
    let server = Running::start(dir.path(), bad, &[("RUST_LOG", "debug")]);
    assert_eq!(server.fallbacks(), [] as [Value; 0]);
    assert!(server.log.iter().any(|line| line["level"] == "DEBUG"));

    let dir = tempfile::tempdir().unwrap();
    let server = Running::start(dir.path(), "", &[("RUST_LOG", "info,truckbed_api=loud")]);
    assert_eq!(server.fallbacks(), [] as [Value; 0]);
    assert!(server.warned("RUST_LOG can't be used"));
}

/// A key an earlier version had, or a mistyped one: the server starts without it and says so.
/// The next save of its section takes it out of the file, and nothing else.
#[test]
fn a_key_in_the_file_that_names_no_setting_is_left_out() {
    let dir = tempfile::tempdir().unwrap();
    let settings = "# Mine\n[transcoding]\n# Small screens\nmax_height = 720\n\
                    # Why this one\nno_such_key = 5 # five\nsoftware_preset = \"fast\"\n\n\
                    [metrics]\nno_such_key = \"s3cret\"\nretention_days = 3\n";
    let server = Running::start(dir.path(), settings, &[]);
    let file = dir.path().join("truckbed.toml");
    let place = file.to_str().unwrap();
    server.left_out(&[
        ("metrics.no_such_key", place),
        ("transcoding.no_such_key", place),
    ]);
    assert!(!server.log.iter().any(|l| l.to_string().contains("s3cret")));

    // What the sections do have applies.
    let (status, view) = server.request("GET", "/settings", None);
    assert_eq!(status, 200, "{view}");
    assert_eq!(view["values"]["transcoding"]["max_height"], 720);
    assert_eq!(view["values"]["metrics"]["retention_days"], 3);
    assert!(!view.to_string().contains("no_such_key"), "{view}");

    let before = std::fs::read_to_string(&file).unwrap();
    let change = json!({"max_height": 1080});
    let (status, view) = server.request("PUT", "/settings/transcoding", Some(change));
    assert_eq!(status, 200, "{view}");
    assert_eq!(
        std::fs::read_to_string(&file).unwrap(),
        before
            .replace("no_such_key = 5 # five\n", "")
            .replace("max_height = 720", "max_height = 1080")
    );
}

#[test]
fn a_variable_that_names_no_setting_is_left_out() {
    let dir = tempfile::tempdir().unwrap();
    let unknown = "TRUCKBED__TRANSCODING__NO_SUCH_KEY";
    let split = "TRUCKBED__TRANSCODING__MAX__HEIGHT";
    let env = [
        (unknown, "5"),
        (split, "1080"),
        ("TRUCKBED__TRANSCODING__MAX_HEIGHT", "720"),
    ];
    let server = Running::start(dir.path(), "", &env);
    server.left_out(&[
        ("transcoding.max.height", split),
        ("transcoding.no_such_key", unknown),
    ]);
    let (status, view) = server.request("GET", "/settings", None);
    assert_eq!(status, 200, "{view}");
    assert_eq!(view["values"]["transcoding"]["max_height"], 720);
    assert_eq!(
        view["envOverrides"],
        json!([
            "metadata.tmdb_enabled",
            "transcoding.hardware_acceleration",
            "transcoding.max_height"
        ])
    );

    // The section can still be saved. A key a request brings is refused as ever, also when
    // the environment has the same one.
    let change = json!({"software_preset": "fast"});
    let (status, view) = server.request("PUT", "/settings/transcoding", Some(change));
    assert_eq!(status, 200, "{view}");
    unknown_keys_are_refused(&server, dir.path());
}

/// Settings that earlier versions had, as `section.key` with a value they took, sorted.
const REMOVED: [(&str, &str); 6] = [
    ("metrics.sample_seconds", "30"),
    ("transcoding.hardware_encode_off", "[\"h264\"]"),
    ("transcoding.idle_timeout_seconds", "60"),
    ("transcoding.max_transcodes", "2"),
    ("transcoding.segment_seconds", "4"),
    ("transcoding.throttle_seconds", "120"),
];

/// A server whose file, or environment, still sets removed settings starts without them.
#[test]
fn removed_settings_are_left_out() {
    let dir = tempfile::tempdir().unwrap();
    let file = dir.path().join("truckbed.toml");
    let lines: String = REMOVED
        .iter()
        .map(|(key, value)| format!("{key} = {value}\n"))
        .collect();
    let server = Running::start(dir.path(), &lines, &[]);
    server.left_out(&REMOVED.map(|(key, _)| (key, file.to_str().unwrap())));
    drop(server);

    let variables =
        REMOVED.map(|(key, _)| format!("TRUCKBED__{}", key.to_uppercase().replace('.', "__")));
    let env: Vec<(&str, &str)> = variables
        .iter()
        .zip(REMOVED)
        .map(|(variable, (_, value))| (variable.as_str(), value))
        .collect();
    let dir = tempfile::tempdir().unwrap();
    let server = Running::start(dir.path(), "", &env);
    let left_out: Vec<(&str, &str)> = REMOVED
        .iter()
        .zip(&variables)
        .map(|((key, _), variable)| (*key, variable.as_str()))
        .collect();
    server.left_out(&left_out);
}

/// Checks that a save and an import that bring a key no setting has are refused, name it, and
/// leave the config file as it was.
#[track_caller]
fn unknown_keys_are_refused(server: &Running, dir: &Path) {
    let file = dir.join("truckbed.toml");
    let before = std::fs::read_to_string(&file).unwrap();
    for (method, path, body) in [
        (
            "PUT",
            "/settings/transcoding",
            json!({"software_preset": "slow", "no_such_key": 5}),
        ),
        (
            "POST",
            "/settings/import",
            json!({"toml": "[transcoding]\nsoftware_preset = \"slow\"\nno_such_key = 5\n"}),
        ),
    ] {
        let (status, error) = server.request(method, path, Some(body));
        assert_eq!(status, 400, "{path}: {error}");
        assert_eq!(error["code"], "invalid_settings");
        let message = error["message"].as_str().unwrap();
        let (start, end) = (
            "invalid settings: unknown field: found `no_such_key`, expected `one of `ffmpeg_path`, ",
            " for key \"default.transcoding.no_such_key\" in TOML source string",
        );
        assert!(
            message.starts_with(start) && message.ends_with(end),
            "{message}"
        );
        assert_eq!(std::fs::read_to_string(&file).unwrap(), before, "{path}");
    }
}

#[test]
fn a_request_with_a_key_that_names_no_setting_is_refused() {
    let dir = tempfile::tempdir().unwrap();
    let server = Running::start(dir.path(), "[transcoding]\nmax_height = 720\n", &[]);
    unknown_keys_are_refused(&server, dir.path());
}

/// Saving and importing refuse a value the server couldn't start with, name the field, and
/// leave the config file as it was.
#[test]
fn unusable_values_are_refused_when_saved_or_imported() {
    let dir = tempfile::tempdir().unwrap();
    let folder = uncreatable(dir.path());
    let server = Running::start(dir.path(), "# keep me\n", &[]);
    let file = dir.path().join("truckbed.toml");
    let before = std::fs::read_to_string(&file).unwrap();
    let toml =
        |setting: &str, value: &str| json!({"toml": format!("{setting} = {}\n", json!(value))});
    let level = "info,truckbed_api=loud";
    let misspelled = json!({"level": "inof"});
    for (method, path, body, field) in [
        (
            "PUT",
            "/settings/transcoding",
            json!({"transcode_dir": folder}),
            "transcode_dir",
        ),
        ("PUT", "/settings/logging", json!({"level": level}), "level"),
        ("PUT", "/settings/logging", misspelled, "level"),
        (
            "POST",
            "/settings/import",
            toml("transcoding.transcode_dir", &folder),
            "transcode_dir",
        ),
        (
            "POST",
            "/settings/import",
            toml("logging.level", level),
            "level",
        ),
    ] {
        let (status, error) = server.request(method, path, Some(body));
        assert_eq!(status, 400, "{path} {field}: {error}");
        assert_eq!(error["code"], "invalid_settings");
        let message = error["message"].as_str().unwrap();
        assert!(message.contains(&format!("{field}: ")), "{message}");
        assert_eq!(std::fs::read_to_string(&file).unwrap(), before, "{field}");
    }

    // Ones that work are saved; the folder is created and left empty.
    let good = dir.path().join("new/transcodes");
    for (path, body) in [
        (
            "/settings/transcoding",
            json!({"transcode_dir": good.to_str().unwrap()}),
        ),
        (
            "/settings/logging",
            json!({"level": "info,truckbed_api=debug"}),
        ),
    ] {
        let (status, view) = server.request("PUT", path, Some(body));
        assert_eq!(status, 200, "{path}: {view}");
    }
    assert_eq!(std::fs::read_dir(&good).unwrap().count(), 0);
}

/// The folders the server creates are its owner's alone; one that exists keeps its mode.
#[test]
fn new_folders_and_the_database_are_private() {
    use std::os::unix::fs::PermissionsExt;
    let mode = |path: &Path| std::fs::metadata(path).unwrap().permissions().mode() & 0o777;
    let dir = tempfile::tempdir().unwrap();
    let config = dir.path().join("config");
    std::fs::create_dir(&config).unwrap();
    std::fs::set_permissions(&config, std::fs::Permissions::from_mode(0o755)).unwrap();
    let _server = Running::start(&config, "", &[]);
    assert_eq!(mode(&config), 0o755);
    assert_eq!(mode(&config.join("data")), 0o700);
    assert_eq!(mode(&config.join("data/truckbed.db")), 0o600);
}

/// A folder that exists but can't be written, e.g. one owned by another user in a container.
#[test]
fn a_read_only_conversion_folder_is_refused() {
    use std::os::unix::fs::PermissionsExt;
    let dir = tempfile::tempdir().unwrap();
    let folder = dir.path().join("read-only");
    std::fs::create_dir(&folder).unwrap();
    std::fs::set_permissions(&folder, std::fs::Permissions::from_mode(0o555)).unwrap();
    let tried = truckbed_server::config::try_folder(&folder);
    // Root writes anywhere, so there the folder is usable.
    let root = std::fs::write(folder.join("probe"), "").is_ok();
    assert_eq!(tried.is_ok(), root, "{tried:?}");
}

/// A server that finds changes in its folders by a scan only: no watching, no timer, and
/// nothing asked of the metadata provider.
const SCANS_ONLY: &str = "library.watch_files = false\nlibrary.scan_interval_minutes = 0\n\
                          metadata.tmdb_enabled = false\n";
/// Turns the scan at the start on, as a container's environment does.
const SCAN_ON_START: [(&str, &str); 1] = [("TRUCKBED__LIBRARY__SCAN_ON_START", "true")];

/// Puts a film's file into `folder`, in a folder of its own, and returns that.
fn add_film(folder: &Path, name: &str) -> PathBuf {
    let film = folder.join(name);
    std::fs::create_dir_all(&film).unwrap();
    std::fs::write(film.join(format!("{name}.mkv")), "not a video").unwrap();
    film
}

/// A folder that changed while the server was stopped. With `library.scan_on_start` the first
/// time the server says that no scan runs or waits, its titles are the folder's. Without it
/// they are the old ones until somebody asks for a scan.
#[test]
fn a_server_scans_its_libraries_when_it_starts_if_told_to() {
    let dir = tempfile::tempdir().unwrap();
    let (films, more) = (dir.path().join("films"), dir.path().join("more"));
    let gone = add_film(&films, "Alien (1979)");
    add_film(&films, "Brazil (1985)");
    add_film(&more, "Heat (1995)");
    let server = Running::start(dir.path(), SCANS_ONLY, &[]);
    let first = server.add_movies("Films", &films);
    let second = server.add_movies("More films", &more);
    server.wait_until_scanned();
    assert_eq!(server.titles(first), ["Alien", "Brazil"]);
    assert_eq!(server.titles(second), ["Heat"]);
    let token = server.token.clone();
    drop(server);

    std::fs::remove_dir_all(gone).unwrap();
    add_film(&films, "Clue (1985)");
    add_film(&more, "Ran (1985)");
    let mut server = Running::launch(dir.path(), SCANS_ONLY, &[]);
    server.token.clone_from(&token);
    // Scans run in the order they are asked for: one of the first library would be over too.
    let scan = format!("/libraries/{second}/scan");
    let (status, answer) = server.request("POST", &scan, None);
    assert_eq!(status, 202, "{answer}");
    server.wait_until_scanned();
    assert_eq!(server.titles(second), ["Heat", "Ran"]);
    assert_eq!(server.titles(first), ["Alien", "Brazil"]);
    drop(server);

    let mut server = Running::launch(dir.path(), SCANS_ONLY, &SCAN_ON_START);
    server.token = token;
    server.wait_until_scanned();
    assert_eq!(server.titles(first), ["Brazil", "Clue"]);
}

/// The first answer such a server gives shows its scan as queued or running, and so does every
/// one until the scan is over. The test holds the scan open: the new film's description is a
/// pipe, which nobody has written to yet.
#[test]
fn the_first_answer_shows_the_scan_of_the_start() {
    let dir = tempfile::tempdir().unwrap();
    let films = dir.path().join("films");
    add_film(&films, "Brazil (1985)");
    let server = Running::start(dir.path(), SCANS_ONLY, &[]);
    let library = server.add_movies("Films", &films);
    server.wait_until_scanned();
    let token = server.token.clone();
    drop(server);

    let description = add_film(&films, "Clue (1985)").join("movie.nfo");
    let made = Command::new("mkfifo").arg(&description).status().unwrap();
    assert!(made.success());
    let mut server = Running::launch(dir.path(), SCANS_ONLY, &SCAN_ON_START);
    server.token = token;
    let first = server.activity();
    assert!(is_scanning(&first), "{first}");
    // The scan has found the film, and is at its description.
    let deadline = Instant::now() + Duration::from_secs(60);
    loop {
        let activity = server.activity();
        assert!(is_scanning(&activity), "{activity}");
        if activity["running"]["phase"] == "metadata" {
            break;
        }
        assert!(Instant::now() < deadline, "not within a minute: {activity}");
        std::thread::sleep(Duration::from_millis(20));
    }

    // Writing waits for a reader, so it has a thread of its own.
    let text = "<movie><title>Clue, as described</title></movie>";
    std::thread::spawn(move || std::fs::write(description, text));
    server.wait_until_scanned();
    assert_eq!(server.titles(library), ["Brazil", "Clue, as described"]);
}

/// The sample media (`dev/truckbed gen-media`).
fn samples() -> PathBuf {
    let samples = std::env::var("TRUCKBED_SAMPLE_MEDIA")
        .expect("TRUCKBED_SAMPLE_MEDIA points at the sample media (dev/truckbed gen-media)");
    PathBuf::from(samples)
}

/// `truckbed-server prepare` reads the files, not the server's database. What it reads of a
/// file has to be what a library that scanned and indexed the same folder holds of it: the
/// decision and every ffmpeg argument follow from these values.
#[tokio::test]
#[ignore = "needs TRUCKBED_SAMPLE_MEDIA (dev/truckbed check sets it)"]
async fn prepare_reads_a_file_as_a_scanned_library_holds_it() {
    use truckbed_core::model::LibraryKind;
    use truckbed_db::{Db, libraries, media};
    use truckbed_library::{LibraryManager, NoMetadata, ScanOptions, scan};
    use truckbed_server::prepare::{Analyzed, Analyzer};

    // Without the ids and the times of the analysis, which are each database's own.
    let facts = |mut read: Analyzed| {
        read.file.id = 0;
        read.file.item_id = 0;
        read.file.probed_at = read.file.probed_at.map(|_| 0);
        read.file.keyframes_at = read.file.keyframes_at.map(|_| 0);
        read
    };
    let mut compared = 0;
    for (kind, folder) in [
        (LibraryKind::Movies, "movies"),
        (LibraryKind::Shows, "tv"),
        (LibraryKind::Movies, "conversion"),
    ] {
        let root = samples().join(folder);
        let db = Db::in_memory().await.unwrap();
        let options = ScanOptions::default();
        let bus = truckbed_events::EventBus::default();
        let none = std::sync::Arc::new(NoMetadata);
        let manager = LibraryManager::start(db.clone(), bus, options.clone(), none);
        let paths = [root.to_str().unwrap().to_owned()];
        let library = libraries::create(&db, folder, kind, &paths).await.unwrap();
        manager.scan(library, false).await.unwrap();
        let deadline = Instant::now() + Duration::from_secs(120);
        loop {
            let index = media::index_progress(&db).await.unwrap();
            if index.files > 0 && index.analyzed == index.files && index.keyframes == index.files {
                break;
            }
            assert!(
                Instant::now() < deadline,
                "{folder} wasn't indexed within two minutes: {index:?}"
            );
            tokio::time::sleep(Duration::from_millis(25)).await;
        }

        let walked = root.clone();
        let walk = tokio::task::spawn_blocking(move || scan::walk(&walked));
        let found = walk.await.unwrap().files;
        let scanned = media::library_file_paths(&db, library).await.unwrap();
        assert_eq!(found.len(), scanned.len(), "{folder}: {scanned:?}");
        let analyzer = Analyzer::new(options).await.unwrap();
        for file in &found {
            let path = file.path.to_str().unwrap();
            let (id, _) = scanned
                .iter()
                .find(|(_, scanned)| scanned == path)
                .unwrap_or_else(|| panic!("{path} isn't in the scanned library"));
            let held = Analyzed {
                file: media::file(&db, *id).await.unwrap().unwrap(),
                streams: media::streams(&db, *id).await.unwrap(),
                keyframes: media::keyframes(&db, *id).await.unwrap(),
            };
            assert!(held.file.probe_error.is_none(), "{path}: {held:?}");
            let read = analyzer.analyze(file).await.unwrap();
            assert_eq!(facts(read), facts(held), "{path}");
            compared += 1;
        }
    }
    assert!(compared > 10, "{compared} files compared");
}

/// 1080p H.264 with two audio tracks: 20 s.
const PATTERN: &str = "movies/Test Pattern One (2024)/Test Pattern One (2024).mkv";
/// 720p H.264 with a text subtitle and an image subtitle: 20 s.
const SUBTITLED: &str = "movies/Subtitle Test (2022)/Subtitle Test (2022).mkv";
/// 480p H.264 with one audio track: 14 s.
const SHORT: &str = "conversion/long-sound.mkv";

/// A library folder in `dir` that holds these samples, each in a folder of its name.
fn library(dir: &Path, samples_in: &[&str]) -> PathBuf {
    let library = dir.join("library");
    for sample in samples_in {
        let from = samples().join(sample);
        let folder = library.join(from.file_stem().unwrap());
        std::fs::create_dir_all(&folder).unwrap();
        std::fs::copy(&from, folder.join(from.file_name().unwrap())).unwrap();
    }
    library
}

/// The settings of a server that converts nothing and reads its qualities from `store`, and
/// of the `prepare` that fills that folder.
fn converts_nothing(store: &Path) -> String {
    format!(
        "transcoding.prepared_dir = {}\ntranscoding.software_preset = \"ultrafast\"\n\
         transcoding.max_cpu_transcodes = 0\ntranscoding.max_gpu_transcodes = 0\n\
         transcoding.hardware_acceleration = \"none\"\n",
        json!(store)
    )
}

/// Runs `truckbed-server prepare` with `flags` over `folders`, on the settings in `dir`.
fn prepare(dir: &Path, flags: &[&str], folders: &[&Path]) -> std::process::Output {
    server(
        dir,
        &[("TRUCKBED__TRANSCODING__HARDWARE_ACCELERATION", "none")],
    )
    .arg("prepare")
    .args(flags)
    .args(folders)
    .output()
    .expect("the server binary runs")
}

/// What `prepare` printed: a line per rendition, split at its tabs.
fn printed(out: &std::process::Output) -> Vec<Vec<String>> {
    let lines = String::from_utf8(out.stdout.clone()).unwrap();
    let fields = |line: &str| line.split('\t').map(str::to_owned).collect();
    lines.lines().map(fields).collect()
}

/// What a command said beside what it printed.
fn said(out: &std::process::Output) -> String {
    String::from_utf8_lossy(&out.stderr).into_owned()
}

/// Every folder and file under `dir`, each file with its size and when it last changed.
fn listing(
    dir: &Path,
) -> std::collections::BTreeMap<PathBuf, Option<(u64, std::time::SystemTime)>> {
    let mut found = std::collections::BTreeMap::new();
    let mut folders = vec![dir.to_path_buf()];
    while let Some(folder) = folders.pop() {
        for entry in std::fs::read_dir(&folder).unwrap() {
            let entry = entry.unwrap();
            let file = entry.metadata().unwrap();
            if file.is_dir() {
                folders.push(entry.path());
                found.insert(entry.path(), None);
            } else {
                let changed = file.modified().unwrap();
                found.insert(entry.path(), Some((file.len(), changed)));
            }
        }
    }
    found
}

#[test]
fn prepare_says_which_setting_is_empty_and_takes_one_flag() {
    let dir = tempfile::tempdir().unwrap();
    let out = prepare(dir.path(), &[], &[dir.path()]);
    assert_eq!(out.status.code(), Some(1), "{}", said(&out));
    assert!(
        said(&out).contains("transcoding.prepared_dir is empty"),
        "{}",
        said(&out)
    );
    assert!(out.stdout.is_empty(), "{:?}", printed(&out));
    // It refused before it made a folder anywhere.
    assert!(!dir.path().join("cache").exists());
    assert!(!dir.path().join("data").exists());

    let two = prepare(dir.path(), &["--check", "--prune"], &[dir.path()]);
    assert_eq!(two.status.code(), Some(2), "{}", said(&two));
    let none = prepare(dir.path(), &["--check"], &[]);
    assert_eq!(none.status.code(), Some(2), "{}", said(&none));
}

#[test]
#[ignore = "needs TRUCKBED_SAMPLE_MEDIA (dev/truckbed check sets it)"]
fn prepare_lists_what_is_missing_makes_it_and_finds_it_made() {
    let dir = tempfile::tempdir().unwrap();
    let library = library(dir.path(), &[SHORT]);
    let store = dir.path().join("store");
    std::fs::write(dir.path().join("truckbed.toml"), converts_nothing(&store)).unwrap();
    let names = |lines: &[Vec<String>]| -> Vec<String> {
        lines.iter().map(|line| line[1].clone()).collect()
    };
    let all = |lines: &[Vec<String>], what: &str| lines.iter().all(|line| line[0] == what);

    // Nothing is there: every rendition is listed, and nothing is written.
    let check = prepare(dir.path(), &["--check"], &[&library]);
    assert_eq!(check.status.code(), Some(1), "{}", said(&check));
    let missing = printed(&check);
    assert!(missing.len() > 1, "{missing:?}");
    assert!(all(&missing, "missing"), "{missing:?}");
    assert!(!store.exists());

    let dry = prepare(dir.path(), &["--dry-run"], &[&library]);
    assert_eq!(dry.status.code(), Some(0), "{}", said(&dry));
    let needed = printed(&dry);
    assert_eq!(names(&needed), names(&missing));
    assert!(all(&needed, "missing"), "{needed:?}");
    for line in &needed {
        assert!(line[2].starts_with("about "), "{line:?}");
    }
    assert!(!store.exists());

    // Made: the same folders, each whole.
    let make = prepare(dir.path(), &[], &[&library]);
    assert_eq!(make.status.code(), Some(0), "{}", said(&make));
    let made = printed(&make);
    assert_eq!(names(&made), names(&missing));
    assert!(all(&made, "made"), "{made:?}");
    for line in &made {
        let folder = store.join(&line[1]);
        assert!(folder.join("prepared.json").is_file(), "{line:?}");
        assert!(folder.join("init.mp4").is_file(), "{line:?}");
        assert!(line[3].ends_with(" s"), "{line:?}");
    }
    let held = listing(&store);

    let check = prepare(dir.path(), &["--check"], &[&library]);
    assert_eq!(check.status.code(), Some(0), "{}", said(&check));
    assert_eq!(printed(&check), Vec::<Vec<String>>::new());
    let dry = prepare(dir.path(), &["--dry-run"], &[&library]);
    assert!(all(&printed(&dry), "there"), "{:?}", printed(&dry));

    // Again: no encoder runs, and nothing in the store changes.
    let again = prepare(dir.path(), &[], &[&library]);
    assert_eq!(again.status.code(), Some(0), "{}", said(&again));
    let there = printed(&again);
    assert_eq!(names(&there), names(&missing));
    assert!(all(&there, "was there"), "{there:?}");
    assert_eq!(listing(&store), held);
    // Its work folder is gone, and the server's folders were never made.
    let cache = listing(&dir.path().join("cache"));
    assert!(cache.is_empty(), "{cache:?}");
    assert!(!dir.path().join("data").exists());
}

#[test]
#[ignore = "needs TRUCKBED_SAMPLE_MEDIA (dev/truckbed check sets it)"]
fn prune_removes_what_nothing_leads_to_and_refuses_a_library_that_is_not_there() {
    let dir = tempfile::tempdir().unwrap();
    let library = library(dir.path(), &[SHORT]);
    let store = dir.path().join("store");
    std::fs::write(dir.path().join("truckbed.toml"), converts_nothing(&store)).unwrap();
    let make = prepare(dir.path(), &[], &[&library]);
    assert_eq!(make.status.code(), Some(0), "{}", said(&make));
    let made = listing(&store);
    let file = std::fs::read_dir(&store).unwrap().next().unwrap().unwrap();
    let file = file.path();

    // A rendition no request leads to, one a killed run left half made, the qualities of a
    // file that is gone, and a folder that was never a file's.
    let plant = |folder: PathBuf, name: &str| {
        std::fs::create_dir_all(&folder).unwrap();
        std::fs::write(folder.join(name), "{}").unwrap();
        folder
    };
    let stray = plant(
        file.join("h264-360p-1000k-a1.0000000000000000"),
        "prepared.json",
    );
    let half = plant(
        file.join(".h264-360p-1000k-a1.0123456789abcdef.x1.making"),
        "job0-0.m4s",
    );
    let gone = store.join("Gone (2001).mkv.42");
    plant(gone.clone(), "source.json");
    plant(gone.join("copy-a1.0000000000000000"), "prepared.json");
    plant(store.join("notes"), "keep.txt");
    let planted = listing(&store);

    // A library folder that is empty, or not there, removes nothing: alone, or beside one
    // that is.
    let empty = dir.path().join("unmounted");
    std::fs::create_dir(&empty).unwrap();
    let nowhere = dir.path().join("nowhere");
    for folders in [vec![&*empty], vec![&*nowhere], vec![&*library, &*empty]] {
        let refused = prepare(dir.path(), &["--prune"], &folders);
        assert_eq!(refused.status.code(), Some(1), "{folders:?}");
        assert!(printed(&refused).is_empty(), "{:?}", printed(&refused));
        assert_eq!(listing(&store), planted, "{folders:?}");
    }
    let refused = prepare(dir.path(), &["--prune"], &[&empty]);
    assert!(
        said(&refused).contains("nothing is removed: it holds no video file"),
        "{}",
        said(&refused)
    );

    // With the library: exactly what was planted in a file's folder goes, and each path is
    // printed.
    let pruned = prepare(dir.path(), &["--prune"], &[&library]);
    assert_eq!(pruned.status.code(), Some(0), "{}", said(&pruned));
    let mut removed = printed(&pruned);
    removed.sort();
    let path = |folder: &Path| folder.to_str().unwrap().to_owned();
    let mut wanted = [&gone, &half, &stray].map(|folder| vec!["removed".to_owned(), path(folder)]);
    wanted.sort();
    assert_eq!(removed, wanted);
    let mut left = made;
    left.extend(
        listing(&store)
            .into_iter()
            .filter(|(path, _)| path.starts_with(store.join("notes"))),
    );
    assert_eq!(listing(&store), left);
    assert!(store.join("notes/keep.txt").is_file());
    // What is left is what the library needs.
    let check = prepare(dir.path(), &["--check"], &[&library]);
    assert_eq!(check.status.code(), Some(0), "{}", said(&check));
}

/// Fetches a file of a started playback, which has to answer 200 with something in it.
fn fetch_file(server: &Running, path: &str, what: &str) -> Vec<u8> {
    let (status, body) = server.fetch(path);
    let text = || String::from_utf8_lossy(&body).into_owned();
    assert_eq!(status, 200, "{path} of {what}: {}", text());
    assert!(!body.is_empty(), "{path} of {what} is empty");
    body
}

/// The renditions a started playback offers, read from its master playlist: the id of each,
/// and the line that describes it there.
fn offered(server: &Running, info: &Value, what: &str) -> Vec<(String, String)> {
    let master = fetch_file(server, info["url"].as_str().unwrap(), what);
    let master = String::from_utf8_lossy(&master);
    let lines: Vec<&str> = master.lines().map(str::trim).collect();
    let renditions = lines.windows(2).filter_map(|pair| {
        let id = pair[1].strip_suffix("/index.m3u8")?;
        Some((id.to_owned(), pair[0].to_owned()))
    });
    let renditions: Vec<(String, String)> = renditions.collect();
    assert!(!renditions.is_empty(), "{what}: {master}");
    renditions
}

/// Downloads a rendition of a started playback in full: its playlist, its init segment and
/// every segment the playlist names. Returns a hash of all their bytes, and how many requests
/// that took.
fn download(server: &Running, info: &Value, rendition: &str, what: &str) -> (u64, usize) {
    use std::hash::{Hash, Hasher};

    let session = info["sessionId"].as_str().unwrap();
    let folder = format!("/api/v1/playback/{session}/{rendition}");
    let get = |file: &str| fetch_file(server, &format!("{folder}/{file}"), what);
    let playlist = get("index.m3u8");
    let mut bytes = std::hash::DefaultHasher::new();
    playlist.hash(&mut bytes);
    let playlist = String::from_utf8_lossy(&playlist);
    let segments = playlist.lines().map(str::trim);
    let segments: Vec<&str> = segments.filter(|line| line.ends_with(".m4s")).collect();
    assert!(!segments.is_empty(), "{what}: {playlist}");
    get("init.mp4").hash(&mut bytes);
    for segment in &segments {
        get(segment).hash(&mut bytes);
    }
    (bytes.finish(), 2 + segments.len())
}

/// `prepare` and a playback have to describe a rendition alike, down to each ffmpeg argument
/// and segment cut: a folder is found only under the name both give it. So a store is filled
/// by the command, and a server that scanned the same folder, converts nothing and has no
/// ffmpeg is asked for every request shape the command made it for. One value that differs
/// between the two sides leaves a rendition unfound: its playback is refused, or offers one
/// quality less.
///
/// The server looks a playback's renditions up in the store when it starts, and the master
/// playlist lists those it found. So each shape starts a playback and reads that list, which
/// has to be the ladder `prepare` plans for the shape, and a rendition is downloaded in full
/// only where it is met first. At the end every folder `prepare` made has to have been
/// downloaded.
#[test]
#[ignore = "needs TRUCKBED_SAMPLE_MEDIA (dev/truckbed check sets it)"]
fn every_request_shape_plays_from_what_prepare_made() {
    use truckbed_server::config::{self, Dirs};
    use truckbed_server::prepare::ladders;

    let started = Instant::now();
    let dir = tempfile::tempdir().unwrap();
    let library = library(dir.path(), &[PATTERN, SUBTITLED]);
    let store = dir.path().join("store");
    let settings = converts_nothing(&store);
    std::fs::write(dir.path().join("truckbed.toml"), &settings).unwrap();
    let make = prepare(dir.path(), &[], &[&library]);
    assert_eq!(make.status.code(), Some(0), "{}", said(&make));
    let made = printed(&make);
    assert!(made.iter().all(|line| line[0] == "made"), "{made:?}");
    let prepared = started.elapsed();

    // The server: the same settings, and an ffmpeg that isn't there.
    let no_ffmpeg = [("TRUCKBED__TRANSCODING__FFMPEG_PATH", "/nonexistent/ffmpeg")];
    let server = Running::start(dir.path(), &settings, &no_ffmpeg);
    assert_eq!(server.problems("ffmpeg_missing").len(), 1);
    let films = server.add_movies("Films", &library);

    // Every shape of each file with its ladder, as `prepare` plans them: from the file, not
    // from the server.
    let dirs = Dirs {
        config: dir.path().to_owned(),
        data: dir.path().join("data"),
        cache: dir.path().join("cache"),
    };
    let loaded = config::registry().load(Some(&dirs.config_file())).unwrap();
    let runtime = tokio::runtime::Runtime::new().unwrap();
    let planned = ladders(&dirs, &loaded.settings, std::slice::from_ref(&library));
    let planned = runtime.block_on(planned).unwrap();
    assert_eq!(planned.len(), 2);

    server.wait_until_indexed(planned.len());
    let (status, page) = server.request("GET", &format!("/libraries/{films}/items"), None);
    assert_eq!(status, 200, "{page}");
    let titles = page["items"].as_array().unwrap().iter();
    let titles: Vec<(i64, String)> = titles
        .map(|title| {
            let id = title["id"].as_i64().unwrap();
            let (status, title) = server.request("GET", &format!("/items/{id}"), None);
            assert_eq!(status, 200, "{title}");
            (id, title["files"][0]["path"].as_str().unwrap().to_owned())
        })
        .collect();

    let (mut asked, mut requests, mut session) = (0, 0, None::<String>);
    let mut modes = std::collections::BTreeMap::<String, usize>::new();
    let (mut switching, mut drawn, mut tracks) = (0, 0, 0);
    // The renditions met so far, as far as a client can tell them apart, and the ids of those
    // downloaded, by a hash of their bytes.
    let mut met = std::collections::HashSet::new();
    let mut downloaded = std::collections::BTreeMap::<u64, String>::new();
    for (file, ladders) in &planned {
        let path = file.to_str().unwrap();
        let (title, _) = titles
            .iter()
            .find(|(_, scanned)| scanned == path)
            .unwrap_or_else(|| panic!("{path} isn't in the library: {titles:?}"));
        let mut sent = std::collections::BTreeSet::new();
        for ladder in ladders {
            let shape = &ladder.shape;
            let mut body = serde_json::to_value(shape).unwrap();
            // Two browsers that say the same send the same request.
            if !sent.insert(body.to_string()) {
                continue;
            }
            // As the player does when a pick changes: the playback before ends.
            if let Some(session) = &session {
                body["replacesSession"] = json!(session);
            }
            let what = format!("{path} asked {body}");
            let asks = format!("/items/{title}/playback");
            let (status, info) = server.request("POST", &asks, Some(body));
            assert_eq!(status, 200, "{what}: {info}");
            session = info["sessionId"].as_str().map(str::to_owned);
            asked += 1;
            let mode = info["mode"].as_str().unwrap();
            *modes.entry(mode.to_owned()).or_default() += 1;
            // What the shape asks for is what plays.
            assert_eq!(info["burnSubtitle"], json!(shape.burn_subtitle), "{what}");
            drawn += usize::from(shape.burn_subtitle.is_some());
            if let Some(audio) = shape.audio_stream_index {
                assert_eq!(info["audioStreamIndex"], audio, "{what}: {info}");
                tracks += 1;
            }
            let renditions = if mode == "direct" {
                Vec::new()
            } else {
                requests += 1;
                offered(&server, &info, &what)
            };
            // Each quality planned for the shape. The store can lack one for some shapes that
            // it has for others, which no other check here notices.
            let ids: Vec<&String> = renditions.iter().map(|(id, _)| id).collect();
            assert_eq!(ids, Vec::from_iter(&ladder.renditions), "{what}");
            switching += usize::from(renditions.len() > 1);
            for (id, described) in renditions {
                // The mode is part of it: below a copied video, a rendition of the same id is
                // cut where the copy is, and has a folder of its own.
                if !met.insert((*title, mode.to_owned(), id.clone(), described)) {
                    continue;
                }
                let (bytes, fetched) = download(&server, &info, &id, &what);
                requests += fetched;
                downloaded.insert(bytes, id);
            }
        }
    }
    if let Some(session) = &session {
        let (status, _) = server.request("DELETE", &format!("/playback/{session}"), None);
        assert_eq!(status, 204);
    }
    // Every folder was downloaded. One the server never finds may only make ladders shorter,
    // and of two that look alike in `met` only one is read: nothing else notices either.
    let folders: Vec<&String> = made.iter().map(|line| &line[1]).collect();
    assert_eq!(
        downloaded.len(),
        folders.len(),
        "`prepare` made {folders:#?}, and the server gave {:#?}",
        downloaded.values()
    );
    // The proof covered each kind of playback, not only the file as it is.
    assert!(modes.get("transcode").is_some_and(|n| *n > 0), "{modes:?}");
    assert!(modes.get("remux").is_some_and(|n| *n > 0), "{modes:?}");
    assert!(switching > 0 && drawn > 0 && tracks > 0);
    eprintln!(
        "{} folders made in {prepared:.1?}; {asked} playbacks ({modes:?}; {switching} with \
         qualities to switch between, {drawn} with a subtitle drawn in), {} renditions \
         downloaded, {requests} playlists and segments, {:.1?} in all",
        made.len(),
        met.len(),
        started.elapsed()
    );
}
