//! Qualities made ahead of time: a store of finished renditions, which a playback serves in
//! place of running an encoder.
//!
//! ```text
//! <store>/<key>/source.json                 the file's duration and last frame time
//! <store>/<key>/<rendition id>.<recipe>/    one finished rendition
//!     prepared.json                         its id, recipe and segment count
//!     init.mp4, 0.m4s, 1.m4s, ...           what a session serves
//! ```
//!
//! * The [`Key`] names the source file: `<file name>.<size>`.
//! * The [`recipe`] is a fingerprint of how the rendition is made. A server that would make
//!   it differently looks for another folder, so one that is out of date is never served.
//! * A folder is made under a temporary name and gets its own only when it is complete, and
//!   nothing in it changes afterwards.
//!
//! A session looks its renditions up here when it starts
//! ([`crate::TranscodeManager::create_keyed`]), and [`crate::TranscodeManager::make`] puts
//! them here.

use std::fmt::Write as _;
use std::path::{Component, Path, PathBuf};

use crate::hls::SegmentPlan;
use crate::mp4::{self, Track};

/// In a rendition's folder: what it holds, written last.
pub const MANIFEST_FILE: &str = "prepared.json";
/// In a file's folder: the facts a playback of it starts from.
pub const SOURCE_FILE: &str = "source.json";
/// A rendition's init segment, as in a session's folder.
const INIT_FILE: &str = "init.mp4";

/// The name of a source file's folder in the store: one path component.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub struct Key(String);

/// A name that can't be a [`Key`].
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
#[error("`{0}` can't name a file's prepared qualities: it isn't one folder name")]
pub struct BadKey(pub String);

impl Key {
    /// `name` as a key. Refuses whatever isn't a single folder name (empty, `.`, `..`, a path
    /// with a separator of any platform), so a key never leads out of the store.
    pub fn new(name: &str) -> Result<Self, BadKey> {
        let mut components = Path::new(name).components();
        let single = matches!(
            (components.next(), components.next()),
            (Some(Component::Normal(only)), None) if only == name
        );
        if !single || name.contains(['/', '\\', '\0']) {
            return Err(BadKey(name.to_owned()));
        }
        Ok(Self(name.to_owned()))
    }

    /// The key of the file at `path` that is `size` bytes long: `<file name>.<size>`.
    pub fn for_file(path: &Path, size: u64) -> Result<Self, BadKey> {
        let name = path
            .file_name()
            .ok_or_else(|| BadKey(path.to_string_lossy().into_owned()))?;
        Self::new(&format!("{}.{size}", name.to_string_lossy()))
    }

    pub fn as_str(&self) -> &str {
        &self.0
    }
}

impl std::fmt::Display for Key {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(&self.0)
    }
}

/// The folder of `key`'s file in `store`.
pub fn key_dir(store: &Path, key: &Key) -> PathBuf {
    store.join(key.as_str())
}

/// The name of a finished rendition's folder.
pub fn folder_name(rendition: &str, recipe: &str) -> String {
    format!("{rendition}.{recipe}")
}

/// What [`crate::TranscodeManager::make`] made.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Made {
    /// The rendition's folder in the store.
    pub folder: PathBuf,
    /// The store held it already, and nothing was made.
    pub was_there: bool,
}

/// Why a rendition wasn't made.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum MakeError {
    #[error("no folder for prepared qualities is set")]
    NoStore,
    #[error("the playback has no quality `{0}`")]
    NoSuchRendition(String),
    #[error("`{0}` can't be made ahead of time: a text subtitle is drawn into it")]
    NotPreparable(String),
    #[error("{0}")]
    Failed(String),
}

/// SHA-256 (FIPS 180-4) of `data`.
fn sha256(data: &[u8]) -> [u8; 32] {
    const K: [u32; 64] = [
        0x428a2f98, 0x71374491, 0xb5c0fbcf, 0xe9b5dba5, 0x3956c25b, 0x59f111f1, 0x923f82a4,
        0xab1c5ed5, 0xd807aa98, 0x12835b01, 0x243185be, 0x550c7dc3, 0x72be5d74, 0x80deb1fe,
        0x9bdc06a7, 0xc19bf174, 0xe49b69c1, 0xefbe4786, 0x0fc19dc6, 0x240ca1cc, 0x2de92c6f,
        0x4a7484aa, 0x5cb0a9dc, 0x76f988da, 0x983e5152, 0xa831c66d, 0xb00327c8, 0xbf597fc7,
        0xc6e00bf3, 0xd5a79147, 0x06ca6351, 0x14292967, 0x27b70a85, 0x2e1b2138, 0x4d2c6dfc,
        0x53380d13, 0x650a7354, 0x766a0abb, 0x81c2c92e, 0x92722c85, 0xa2bfe8a1, 0xa81a664b,
        0xc24b8b70, 0xc76c51a3, 0xd192e819, 0xd6990624, 0xf40e3585, 0x106aa070, 0x19a4c116,
        0x1e376c08, 0x2748774c, 0x34b0bcb5, 0x391c0cb3, 0x4ed8aa4a, 0x5b9cca4f, 0x682e6ff3,
        0x748f82ee, 0x78a5636f, 0x84c87814, 0x8cc70208, 0x90befffa, 0xa4506ceb, 0xbef9a3f7,
        0xc67178f2,
    ];
    let mut state: [u32; 8] = [
        0x6a09e667, 0xbb67ae85, 0x3c6ef372, 0xa54ff53a, 0x510e527f, 0x9b05688c, 0x1f83d9ab,
        0x5be0cd19,
    ];
    // The message, a 1 bit, zeros up to 8 bytes short of a block, and its length in bits.
    let mut message = data.to_vec();
    message.push(0x80);
    while message.len() % 64 != 56 {
        message.push(0);
    }
    message.extend_from_slice(&(data.len() as u64 * 8).to_be_bytes());
    for block in message.as_chunks::<64>().0 {
        let mut w = [0u32; 64];
        for (word, bytes) in w.iter_mut().zip(block.as_chunks::<4>().0) {
            *word = u32::from_be_bytes(*bytes);
        }
        for i in 16..64 {
            let s0 = w[i - 15].rotate_right(7) ^ w[i - 15].rotate_right(18) ^ (w[i - 15] >> 3);
            let s1 = w[i - 2].rotate_right(17) ^ w[i - 2].rotate_right(19) ^ (w[i - 2] >> 10);
            w[i] = w[i - 16]
                .wrapping_add(s0)
                .wrapping_add(w[i - 7])
                .wrapping_add(s1);
        }
        let [mut a, mut b, mut c, mut d, mut e, mut f, mut g, mut h] = state;
        for (k, w) in K.iter().zip(w) {
            let s1 = e.rotate_right(6) ^ e.rotate_right(11) ^ e.rotate_right(25);
            let choose = (e & f) ^ (!e & g);
            let t1 = h
                .wrapping_add(s1)
                .wrapping_add(choose)
                .wrapping_add(*k)
                .wrapping_add(w);
            let s0 = a.rotate_right(2) ^ a.rotate_right(13) ^ a.rotate_right(22);
            let majority = (a & b) ^ (a & c) ^ (b & c);
            let t2 = s0.wrapping_add(majority);
            (h, g, f, e, d, c, b, a) = (g, f, e, d.wrapping_add(t1), c, b, a, t1.wrapping_add(t2));
        }
        for (sum, add) in state.iter_mut().zip([a, b, c, d, e, f, g, h]) {
            *sum = sum.wrapping_add(add);
        }
    }
    let mut digest = [0u8; 32];
    for (bytes, word) in digest.as_chunks_mut::<4>().0.iter_mut().zip(state) {
        *bytes = word.to_be_bytes();
    }
    digest
}

/// The fingerprint of how a rendition is made: 16 hex digits of the SHA-256 over
///
/// * `args`, ffmpeg's arguments for the rendition's job that starts at the first segment,
///   with the `input` path and whatever lies in the rendition's folder `dir` under fixed
///   names, so the same file under another path or in another work folder gives the same;
/// * where `plan` cuts the segments, and how long the file is.
///
/// What the arguments don't say isn't in it: the ffmpeg that runs them, and what is in the
/// file.
pub fn recipe(args: &[String], input: &Path, dir: &Path, plan: &SegmentPlan) -> String {
    let input = input.to_string_lossy();
    let mut text = String::new();
    let mut is_input = false;
    for arg in args {
        match Path::new(arg).strip_prefix(dir) {
            _ if is_input && *arg == input => text.push_str("input"),
            Ok(inside) if !dir.as_os_str().is_empty() => {
                text.push_str("dir");
                for part in inside.components() {
                    text.push('/');
                    text.push_str(&part.as_os_str().to_string_lossy());
                }
            }
            _ => text.push_str(arg),
        }
        text.push('\0');
        is_input = arg == "-i";
    }
    text.push('\n');
    for index in 0..plan.len() {
        let _ = write!(text, "{},", plan.start_ms(index));
    }
    let _ = write!(text, "\n{}\n{:?}", plan.duration_ms(), plan.grouped_ms());
    sha256(text.as_bytes())[..8]
        .iter()
        .map(|byte| format!("{byte:02x}"))
        .collect()
}

/// Whether `text` goes into a folder name and into JSON as it is.
fn is_plain(text: &str) -> bool {
    !text.is_empty()
        && text
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || matches!(c, '-' | '_' | '.'))
}

/// The value of `name` in a JSON object as this module writes them: one level, with plain
/// strings, whole numbers and `null`.
fn json_value<'a>(json: &'a str, name: &str) -> Option<&'a str> {
    let inner = json.trim().strip_prefix('{')?.strip_suffix('}')?;
    inner.split(',').find_map(|pair| {
        let (key, value) = pair.split_once(':')?;
        let key = key.trim().strip_prefix('"')?.strip_suffix('"')?;
        (key == name).then_some(value.trim())
    })
}

fn json_text<'a>(json: &'a str, name: &str) -> Option<&'a str> {
    let text = json_value(json, name)?
        .strip_prefix('"')?
        .strip_suffix('"')?;
    is_plain(text).then_some(text)
}

/// `prepared.json`: what a finished rendition's folder holds.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Manifest {
    /// The rendition's id ([`crate::session::rendition_id`]).
    pub rendition: String,
    /// How it was made ([`recipe`]).
    pub recipe: String,
    /// How many segments it holds: `0.m4s` to the one before this.
    pub segments: usize,
}

impl Manifest {
    fn to_json(&self) -> String {
        format!(
            "{{\"rendition\":\"{}\",\"recipe\":\"{}\",\"segments\":{}}}\n",
            self.rendition, self.recipe, self.segments
        )
    }

    fn from_json(json: &str) -> Option<Self> {
        Some(Self {
            rendition: json_text(json, "rendition")?.to_owned(),
            recipe: json_text(json, "recipe")?.to_owned(),
            segments: json_value(json, "segments")?.parse().ok()?,
        })
    }
}

/// `source.json`: what a playback needs to know of the file before it starts, so that one
/// served from the store runs neither ffmpeg nor ffprobe, and cuts its segments where the
/// renditions in the store were cut.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Source {
    pub duration_ms: i64,
    /// When the video's last frame is shown ([`crate::tail`]), if that could be read.
    pub last_frame_ms: Option<i64>,
}

impl Source {
    fn to_json(self) -> String {
        let last_frame = self
            .last_frame_ms
            .map_or_else(|| "null".to_owned(), |ms| ms.to_string());
        format!(
            "{{\"durationMs\":{},\"lastFrameMs\":{last_frame}}}\n",
            self.duration_ms
        )
    }

    fn from_json(json: &str) -> Option<Self> {
        Some(Self {
            duration_ms: json_value(json, "durationMs")?.parse().ok()?,
            last_frame_ms: match json_value(json, "lastFrameMs")? {
                "null" => None,
                ms => Some(ms.parse().ok()?),
            },
        })
    }
}

/// The facts stored for `key`'s file; `None` where the store has none that can be read.
pub async fn read_source(store: &Path, key: &Key) -> Option<Source> {
    let path = key_dir(store, key).join(SOURCE_FILE);
    let json = tokio::fs::read_to_string(&path).await.ok()?;
    let source = Source::from_json(&json);
    if source.is_none() {
        tracing::warn!(path = %path.display(), "cannot read a prepared file's facts");
    }
    source
}

/// Stores the facts of `key`'s file, unless they are there already.
pub(crate) async fn write_source(store: &Path, key: &Key, source: Source) -> std::io::Result<()> {
    if read_source(store, key).await == Some(source) {
        return Ok(());
    }
    let dir = key_dir(store, key);
    tokio::fs::create_dir_all(&dir).await?;
    let temporary = dir.join(format!(".{SOURCE_FILE}.{}.tmp", crate::session::new_id()));
    tokio::fs::write(&temporary, source.to_json()).await?;
    let renamed = tokio::fs::rename(&temporary, dir.join(SOURCE_FILE)).await;
    if renamed.is_err() {
        let _ = tokio::fs::remove_file(&temporary).await;
    }
    renamed
}

/// What the store holds under a rendition's name.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum Stored {
    /// The whole rendition, with the tracks of its init segment.
    Complete(Vec<Track>),
    /// Nothing.
    Absent,
    /// A folder that can't be served, and why.
    Unusable(String),
}

/// Looks at `dir`, the folder a rendition with this id and recipe has in the store. It is
/// served only as a whole: with a manifest that says so, of as many segments as the playback
/// has, and an init segment.
pub(crate) async fn stored(dir: &Path, rendition: &str, recipe: &str, segments: usize) -> Stored {
    let json = match tokio::fs::read_to_string(dir.join(MANIFEST_FILE)).await {
        Ok(json) => json,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Stored::Absent,
        Err(e) => return Stored::Unusable(format!("cannot read {MANIFEST_FILE}: {e}")),
    };
    let Some(manifest) = Manifest::from_json(&json) else {
        return Stored::Unusable(format!("cannot read {MANIFEST_FILE}"));
    };
    if manifest.segments != segments {
        return Stored::Unusable(format!(
            "it holds {} segments, and the playback has {segments}",
            manifest.segments
        ));
    }
    if manifest.rendition != rendition || manifest.recipe != recipe {
        return Stored::Unusable(format!(
            "it was made as {}",
            folder_name(&manifest.rendition, &manifest.recipe)
        ));
    }
    match tokio::fs::read(dir.join(INIT_FILE)).await {
        Ok(init) => match mp4::parse_init(&init) {
            tracks if tracks.is_empty() => Stored::Unusable(format!("{INIT_FILE} has no tracks")),
            tracks => Stored::Complete(tracks),
        },
        Err(e) => Stored::Unusable(format!("cannot read {INIT_FILE}: {e}")),
    }
}

/// A new folder beside the one `name` will have in `key`'s folder, for making it in. Its name
/// is unique, and no rendition's: nothing looks for it.
pub(crate) async fn temporary_dir(store: &Path, key: &Key, name: &str) -> std::io::Result<PathBuf> {
    let parent = key_dir(store, key);
    tokio::fs::create_dir_all(&parent).await?;
    let dir = parent.join(format!(".{name}.{}.making", crate::session::new_id()));
    tokio::fs::create_dir(&dir).await?;
    Ok(dir)
}

/// Turns `temporary`, the folder a session made every segment of a rendition in, into that
/// rendition's folder `dir`: deletes what isn't the init segment or one of the segments,
/// checks that each of those is there, writes the manifest and renames the folder. If `dir`
/// has appeared since, that one stays and `temporary` is deleted.
pub(crate) async fn finish(
    temporary: &Path,
    dir: &Path,
    manifest: &Manifest,
) -> std::io::Result<()> {
    let invalid = |why: String| std::io::Error::new(std::io::ErrorKind::InvalidData, why);
    if !is_plain(&manifest.rendition) || !is_plain(&manifest.recipe) {
        return Err(invalid(format!(
            "`{}` can't name a folder",
            folder_name(&manifest.rendition, &manifest.recipe)
        )));
    }
    let wanted: std::collections::HashSet<String> = (0..manifest.segments)
        .map(|index| format!("{index}.m4s"))
        .chain([INIT_FILE.to_owned()])
        .collect();
    let mut entries = tokio::fs::read_dir(temporary).await?;
    while let Some(entry) = entries.next_entry().await? {
        if wanted.contains(entry.file_name().to_string_lossy().as_ref()) {
            continue;
        }
        if entry.file_type().await?.is_dir() {
            tokio::fs::remove_dir_all(entry.path()).await?;
        } else {
            tokio::fs::remove_file(entry.path()).await?;
        }
    }
    for name in &wanted {
        let file = tokio::fs::metadata(temporary.join(name)).await;
        if !file.is_ok_and(|file| file.is_file() && file.len() > 0) {
            return Err(invalid(format!("{name} wasn't made")));
        }
    }
    if mp4::parse_init(&tokio::fs::read(temporary.join(INIT_FILE)).await?).is_empty() {
        return Err(invalid(format!("{INIT_FILE} has no tracks")));
    }
    tokio::fs::write(temporary.join(MANIFEST_FILE), manifest.to_json()).await?;
    let Err(e) = tokio::fs::rename(temporary, dir).await else {
        return Ok(());
    };
    // Made by someone else in the meantime: a folder that has the name is never replaced.
    if tokio::fs::try_exists(dir.join(MANIFEST_FILE)).await? {
        return tokio::fs::remove_dir_all(temporary).await;
    }
    Err(e)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::store_fixture::{put, write_segments};

    fn hex(bytes: &[u8]) -> String {
        bytes.iter().map(|b| format!("{b:02x}")).collect()
    }

    /// The examples of FIPS 180-4, and a message whose padding takes a block of its own.
    #[test]
    fn sha256_of_known_messages() {
        assert_eq!(
            hex(&sha256(b"")),
            "e3b0c44298fc1c149afbf4c8996fb92427ae41e4649b934ca495991b7852b855"
        );
        assert_eq!(
            hex(&sha256(b"abc")),
            "ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad"
        );
        assert_eq!(
            hex(&sha256(
                b"abcdbcdecdefdefgefghfghighijhijkijkljklmklmnlmnomnopnopq"
            )),
            "248d6a61d20638b8e5c026930c3e6039a33ce45964ff2167f6ecedd419db06c1"
        );
        assert_eq!(
            hex(&sha256(&vec![b'a'; 1_000_000])),
            "cdc76e5c9914fb9281a1c7e284d73e67f1809a48a497200e046d39ccc7112cd0"
        );
    }

    /// ffmpeg's arguments for a rendition's first job, as [`crate::command::JobSpec`] writes
    /// them: reading `input`, writing into `dir`.
    fn args(input: &str, dir: &str, bitrate: &str) -> Vec<String> {
        let dir = Path::new(dir);
        [
            "-hide_banner",
            "-i",
            input,
            "-c:v",
            "libx264",
            "-maxrate",
            bitrate,
            "-hls_fmp4_init_filename",
            "job0-init.mp4",
            "-hls_segment_filename",
            &dir.join("job0-%d.m4s").to_string_lossy(),
            &dir.join("job0.m3u8").to_string_lossy(),
        ]
        .map(str::to_owned)
        .to_vec()
    }

    fn recipe_of(input: &str, dir: &str, bitrate: &str, plan: &SegmentPlan) -> String {
        recipe(
            &args(input, dir, bitrate),
            Path::new(input),
            Path::new(dir),
            plan,
        )
    }

    #[test]
    fn a_recipe_names_how_a_rendition_is_made_and_not_where() {
        let plan = SegmentPlan::fixed(20_000, 6_000, Some(19_960));
        let here = recipe_of("/media/a.mkv", "/cache/session-1/480p", "2000000", &plan);
        assert_eq!(here.len(), 16, "{here}");
        assert!(here.chars().all(|c| c.is_ascii_hexdigit()), "{here}");

        // Another path to the file, another work folder: the same.
        let there = recipe_of(
            "/mnt/films/a.mkv",
            "/tmp/w/session-9/480p",
            "2000000",
            &plan,
        );
        assert_eq!(there, here);
        // A file named like one of the arguments is still only the input.
        let odd = recipe_of("libx264", "/cache/session-1/480p", "2000000", &plan);
        assert_eq!(odd, here);

        // Another argument: another recipe.
        let other_bitrate = recipe_of("/media/a.mkv", "/cache/session-1/480p", "1000000", &plan);
        assert_ne!(other_bitrate, here);

        // Another boundary: a segment more, a segment elsewhere, a longer file.
        let longer = SegmentPlan::fixed(26_000, 6_000, Some(25_960));
        let cut_elsewhere = SegmentPlan::fixed(20_000, 5_000, Some(19_960));
        let longer_sound = SegmentPlan::fixed(21_000, 6_000, Some(19_960));
        for plan in [&longer, &cut_elsewhere, &longer_sound] {
            let other = recipe_of("/media/a.mkv", "/cache/session-1/480p", "2000000", plan);
            assert_ne!(other, here, "{plan:?}");
        }
        // The same keyframes, cut at each or in groups.
        let keyframes: Vec<i64> = (0..150).map(|i| i * 40).collect();
        let grouped = SegmentPlan::from_keyframes(&keyframes, 6_000).unwrap();
        let each = SegmentPlan::from_keyframes(&[0, 2_000, 4_000], 6_000).unwrap();
        assert_eq!(grouped.len(), each.len());
        assert_ne!(
            recipe_of("/media/a.mkv", "/cache/session-1/copy", "0", &grouped),
            recipe_of("/media/a.mkv", "/cache/session-1/copy", "0", &each)
        );
    }

    #[test]
    fn a_key_is_one_folder_name() {
        for name in ["Film (2001).mkv.1234", "a", "...", "x..y", ".hidden.5"] {
            assert_eq!(Key::new(name).map(|k| k.to_string()).as_deref(), Ok(name));
        }
        for name in [
            "", ".", "..", "a/b", "a\\b", "../a", "..\\a", "/a", "a/", "a/..", "a\0b",
        ] {
            assert_eq!(Key::new(name), Err(BadKey(name.to_owned())), "{name:?}");
        }
        let key = Key::for_file(Path::new("/media/films/Film (2001).mkv"), 1234).unwrap();
        assert_eq!(key.as_str(), "Film (2001).mkv.1234");
        assert!(Key::for_file(Path::new("/"), 1).is_err());
        assert_eq!(
            key_dir(Path::new("/store"), &key),
            Path::new("/store/Film (2001).mkv.1234")
        );
    }

    const MANIFEST: &str = "{\"rendition\":\"h264-480p-2000k-a1-aac2\",\"recipe\":\"0123456789abcdef\",\"segments\":1200}\n";

    fn manifest() -> Manifest {
        Manifest {
            rendition: "h264-480p-2000k-a1-aac2".into(),
            recipe: "0123456789abcdef".into(),
            segments: 1200,
        }
    }

    #[test]
    fn a_manifest_is_read_only_as_it_is_written() {
        assert_eq!(Manifest::from_json(MANIFEST), Some(manifest()));
        // As another tool would write it.
        let spaced = "{ \"segments\": 3,\n  \"recipe\": \"ab\", \"rendition\": \"copy-a1\" }";
        assert_eq!(Manifest::from_json(spaced).map(|m| m.segments), Some(3));
        for junk in [
            "",
            "{}",
            "[]",
            "{\"rendition\":\"a\",\"recipe\":\"b\"}",
            "{\"rendition\":\"a\",\"recipe\":\"b\",\"segments\":-1}",
            "{\"rendition\":\"../a\",\"recipe\":\"b\",\"segments\":1}",
            "{\"rendition\":a,\"recipe\":\"b\",\"segments\":1}",
        ] {
            assert_eq!(Manifest::from_json(junk), None, "{junk}");
        }
    }

    #[test]
    fn manifests_and_facts_are_written_as_they_are_read() {
        assert_eq!(manifest().to_json(), MANIFEST);
        for source in [
            Source {
                duration_ms: 7_200_123,
                last_frame_ms: Some(7_200_081),
            },
            Source {
                duration_ms: 20_021,
                last_frame_ms: None,
            },
        ] {
            assert_eq!(Source::from_json(&source.to_json()), Some(source));
        }
        let unknown_end = Source {
            duration_ms: 1,
            last_frame_ms: None,
        };
        assert_eq!(
            unknown_end.to_json(),
            "{\"durationMs\":1,\"lastFrameMs\":null}\n"
        );
        assert_eq!(Source::from_json("{\"durationMs\":1}"), None);
    }

    /// A folder as a making leaves it for [`finish`]: the segments, the init segment, and what
    /// its ffmpeg job wrote beside them.
    fn made(dir: &Path, segments: usize) {
        write_segments(dir, segments);
        std::fs::create_dir_all(dir.join("fonts")).unwrap();
        for extra in ["job0-init.mp4", "job0.m3u8", "job0-7.m4s", "fonts/a.ttf"] {
            std::fs::write(dir.join(extra), b"x").unwrap();
        }
    }

    fn names(dir: &Path) -> Vec<String> {
        let mut names: Vec<String> = std::fs::read_dir(dir)
            .unwrap()
            .map(|e| e.unwrap().file_name().to_string_lossy().into_owned())
            .collect();
        names.sort();
        names
    }

    #[tokio::test]
    async fn a_folder_gets_its_name_when_it_is_complete() {
        let store = tempfile::tempdir().unwrap();
        let key = Key::new("a.mkv.5").unwrap();
        let manifest = Manifest {
            rendition: "h264-480p-2000k-a1".into(),
            recipe: "00112233aabbccdd".into(),
            segments: 3,
        };
        let name = folder_name(&manifest.rendition, &manifest.recipe);
        let dir = key_dir(store.path(), &key).join(&name);
        let look = async || stored(&dir, &manifest.rendition, &manifest.recipe, 3).await;
        assert_eq!(look().await, Stored::Absent);

        // A segment short: it keeps its temporary name, which no playback looks for.
        let temporary = temporary_dir(store.path(), &key, &name).await.unwrap();
        assert_ne!(temporary, dir);
        made(&temporary, 2);
        let short = finish(&temporary, &dir, &manifest).await.unwrap_err();
        assert!(short.to_string().contains("2.m4s wasn't made"), "{short}");
        assert_eq!(look().await, Stored::Absent);
        assert!(!dir.exists());

        // Whole: what the job left beside the segments goes, and the manifest is added.
        made(&temporary, 3);
        finish(&temporary, &dir, &manifest).await.unwrap();
        assert!(!temporary.exists());
        assert_eq!(
            names(&dir),
            ["0.m4s", "1.m4s", "2.m4s", INIT_FILE, MANIFEST_FILE]
        );
        let Stored::Complete(tracks) = look().await else {
            panic!("{:?}", look().await);
        };
        assert_eq!((tracks.len(), tracks[0].timescale), (1, 24_000));

        // A playback with another number of segments, or made another way, doesn't get it.
        for (rendition, recipe, segments) in [
            (manifest.rendition.as_str(), manifest.recipe.as_str(), 4),
            ("h264-360p-1000k-a1", manifest.recipe.as_str(), 3),
            (manifest.rendition.as_str(), "ffffffffffffffff", 3),
        ] {
            let other = stored(&dir, rendition, recipe, segments).await;
            assert!(matches!(other, Stored::Unusable(_)), "{other:?}");
        }

        // A second making of the same: the folder that has the name stays as it is.
        let first = std::fs::metadata(dir.join("0.m4s"))
            .unwrap()
            .modified()
            .unwrap();
        let again = temporary_dir(store.path(), &key, &name).await.unwrap();
        made(&again, 3);
        finish(&again, &dir, &manifest).await.unwrap();
        assert!(!again.exists());
        assert_eq!(
            std::fs::metadata(dir.join("0.m4s"))
                .unwrap()
                .modified()
                .unwrap(),
            first
        );
        assert_eq!(names(&key_dir(store.path(), &key)), [name]);
    }

    #[tokio::test]
    async fn a_folder_that_is_not_whole_is_not_served() {
        let store = tempfile::tempdir().unwrap();
        let dir = store.path().join("copy-a1.0000000000000000");
        let look = async |segments| stored(&dir, "copy-a1", "0000000000000000", segments).await;
        assert_eq!(look(2).await, Stored::Absent);
        // Segments without a manifest: a making that was interrupted, under whatever name.
        write_segments(&dir, 2);
        assert_eq!(look(2).await, Stored::Absent);
        std::fs::write(dir.join(MANIFEST_FILE), "{").unwrap();
        assert!(matches!(look(2).await, Stored::Unusable(_)));

        put(&dir, "copy-a1", "0000000000000000", 2, 2);
        let Stored::Complete(tracks) = look(2).await else {
            panic!("{:?}", look(2).await);
        };
        assert_eq!((tracks.len(), tracks[0].timescale), (1, 24_000));

        // A playback with another number of segments, or one made another way, doesn't get it.
        for segments in [1, 3] {
            let other = look(segments).await;
            assert!(
                matches!(&other, Stored::Unusable(why) if why.contains("2 segments")),
                "{other:?}"
            );
        }
        for (rendition, recipe) in [
            ("h264-360p-1000k-a1", "0000000000000000"),
            ("copy-a1", "ffffffffffffffff"),
        ] {
            let other = stored(&dir, rendition, recipe, 2).await;
            assert!(matches!(other, Stored::Unusable(_)), "{other:?}");
        }

        std::fs::write(dir.join(INIT_FILE), b"not an init segment").unwrap();
        assert!(matches!(look(2).await, Stored::Unusable(_)));
        std::fs::remove_file(dir.join(INIT_FILE)).unwrap();
        assert!(matches!(look(2).await, Stored::Unusable(_)));
    }

    #[tokio::test]
    async fn a_files_facts_are_stored_once() {
        let store = tempfile::tempdir().unwrap();
        let key = Key::new("a.mkv.5").unwrap();
        assert_eq!(read_source(store.path(), &key).await, None);
        let source = Source {
            duration_ms: 20_021,
            last_frame_ms: Some(19_978),
        };
        write_source(store.path(), &key, source).await.unwrap();
        assert_eq!(read_source(store.path(), &key).await, Some(source));
        let dir = key_dir(store.path(), &key);
        assert_eq!(names(&dir), [SOURCE_FILE], "no temporary file is left");
        let written = std::fs::metadata(dir.join(SOURCE_FILE))
            .unwrap()
            .modified()
            .unwrap();
        write_source(store.path(), &key, source).await.unwrap();
        assert_eq!(
            std::fs::metadata(dir.join(SOURCE_FILE))
                .unwrap()
                .modified()
                .unwrap(),
            written,
            "the same facts aren't written again"
        );
        let longer = Source {
            duration_ms: 20_500,
            ..source
        };
        write_source(store.path(), &key, longer).await.unwrap();
        assert_eq!(read_source(store.path(), &key).await, Some(longer));
    }
}
