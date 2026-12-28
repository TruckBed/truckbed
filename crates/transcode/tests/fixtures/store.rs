// A finished rendition's folder, written by hand: what the store of prepared renditions holds
// once a making is done, for tests that need one without running ffmpeg. The unit tests and
// `tests/prepared.rs` both read this file, so it names nothing of the crate.

use std::path::Path;

/// The least an init segment is: one video track with an id and a time scale of 24000.
pub fn init_segment() -> Vec<u8> {
    fn boxed(kind: &[u8; 4], payload: &[u8]) -> Vec<u8> {
        let mut bytes = ((payload.len() + 8) as u32).to_be_bytes().to_vec();
        bytes.extend_from_slice(kind);
        bytes.extend_from_slice(payload);
        bytes
    }
    let mut tkhd = vec![0u8; 12];
    tkhd.extend_from_slice(&1u32.to_be_bytes());
    let mut mdhd = vec![0u8; 12];
    mdhd.extend_from_slice(&24_000u32.to_be_bytes());
    let mut hdlr = vec![0u8; 8];
    hdlr.extend_from_slice(b"vide");
    let mdia = [boxed(b"mdhd", &mdhd), boxed(b"hdlr", &hdlr)].concat();
    let trak = [boxed(b"tkhd", &tkhd), boxed(b"mdia", &mdia)].concat();
    boxed(b"moov", &boxed(b"trak", &trak))
}

/// Writes an init segment and `segments` segments into `dir`, each segment with bytes of its
/// own.
pub fn write_segments(dir: &Path, segments: usize) {
    std::fs::create_dir_all(dir).unwrap();
    std::fs::write(dir.join("init.mp4"), init_segment()).unwrap();
    for index in 0..segments {
        let bytes = format!("segment {index}");
        std::fs::write(dir.join(format!("{index}.m4s")), bytes).unwrap();
    }
}

/// `prepared.json` of a rendition with this id and recipe that holds `segments` segments.
pub fn manifest(rendition: &str, recipe: &str, segments: usize) -> String {
    format!("{{\"rendition\":\"{rendition}\",\"recipe\":\"{recipe}\",\"segments\":{segments}}}\n")
}

/// Makes `dir` the finished folder of a rendition: `segments` segments, and a manifest that
/// says `listed`.
pub fn put(dir: &Path, rendition: &str, recipe: &str, segments: usize, listed: usize) {
    write_segments(dir, segments);
    std::fs::write(
        dir.join("prepared.json"),
        manifest(rendition, recipe, listed),
    )
    .unwrap();
}
