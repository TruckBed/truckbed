//! Making a library's qualities ahead of time (`truckbed-server prepare`), for the store
//! `transcoding.prepared_dir` names ([`truckbed_transcode::prepared`]).

use anyhow::Context;
use truckbed_core::model::{ItemKind, LibraryKind, StreamKind};
use truckbed_db::media::{self, MediaFile, MediaStream};
use truckbed_db::{Db, items, libraries};
use truckbed_library::probe::ProbeError;
use truckbed_library::scan::FoundFile;
use truckbed_library::{Prober, ScanOptions};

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
