//! The total rate for remote streams (`playback.remote_total_bitrate_mbps`): the video remote
//! playbacks are sent is paced and otherwise answered as ever.

use std::time::Duration;

use axum::body::Body;
use axum::http::{HeaderMap, Method, Request, StatusCode, header};
use http_body_util::BodyExt;
use serde_json::{Value, json};
use tower::ServiceExt;
use truckbed_api::playbacks::PlaybackPolicy;

use crate::common::{Harness, Resp, direct, movie, with_files};

/// An address outside the default local networks.
const AWAY: &str = "203.0.113.7";
/// One inside them.
const HOME: &str = "192.168.1.20";

/// The most bytes sent in one turn.
const PIECE: usize = 64 * 1024;

/// Puts a saved `playback.remote_total_bitrate_mbps` into effect.
fn save_total(h: &Harness, mbps: u32) {
    h.state.playbacks.set_policy(PlaybackPolicy {
        remote_total_bitrate_mbps: mbps,
        ..PlaybackPolicy::default()
    });
}

/// Starts playing `item` from `address`, as `body` asks.
async fn play(h: &Harness, token: &str, item: i64, address: &str, body: Value) -> Resp {
    let uri = format!("/api/v1/items/{item}/playback");
    let from = [("x-forwarded-for", address)];
    h.send(Method::POST, &uri, Some(token), Some(body), &from)
        .await
}

/// A file as it came: its status, headers and bytes, and how long the bytes took on a clock
/// that moves only while everything waits for it.
struct Sent {
    status: StatusCode,
    headers: HeaderMap,
    bytes: Vec<u8>,
    took: Duration,
}

/// Asks for `uri`, for `range` of it when there is one.
async fn fetch(h: &Harness, token: &str, uri: &str, range: Option<&str>) -> Sent {
    let mut request = Request::builder()
        .uri(uri)
        .header(header::AUTHORIZATION, format!("Bearer {token}"));
    if let Some(range) = range {
        request = request.header(header::RANGE, range);
    }
    let request = request.body(Body::empty()).unwrap();
    let response = h.app.clone().oneshot(request).await.unwrap();
    let (parts, body) = response.into_parts();
    tokio::time::pause();
    let start = tokio::time::Instant::now();
    let bytes = body.collect().await.unwrap().to_bytes().to_vec();
    let took = start.elapsed();
    tokio::time::resume();
    Sent {
        status: parts.status,
        headers: parts.headers,
        bytes,
        took,
    }
}

/// `sent` took what its size takes at `mbps`, to within one piece and the timer's millisecond.
/// The clock stands still while a file is read, so this is exact.
#[track_caller]
fn paced_at(sent: &Sent, mbps: usize) {
    let takes = |bytes: usize| Duration::from_secs_f64((bytes * 8) as f64 / (mbps as f64 * 1e6));
    let expected = takes(sent.bytes.len());
    let off = sent.took.abs_diff(expected);
    assert!(
        off <= takes(PIECE) + Duration::from_millis(1),
        "{} bytes took {:?}, not {expected:?}",
        sent.bytes.len(),
        sent.took
    );
}

/// `size` bytes, no two pieces of them alike.
fn content(size: usize) -> Vec<u8> {
    (0..size).map(|n| (n % 251) as u8).collect()
}

#[tokio::test]
async fn a_remote_file_is_paced_and_answered_like_a_local_one() {
    let h = Harness::new().await;
    let admin = h.admin().await;
    let (_, film) = movie(&h, "Film").await;
    let film_bytes = content(3 << 20);
    with_files(&h, film, &film_bytes).await;
    let url_from = async |address: &str| {
        let info = play(&h, &admin, film, address, direct()).await.json_ok();
        assert_eq!(info["mode"], "direct", "{info}");
        info["url"].as_str().unwrap().to_owned()
    };
    let (away, home) = (url_from(AWAY).await, url_from(HOME).await);
    let (from, to) = (1_000, 1_000 + (1 << 20));
    let range = format!("bytes={from}-{}", to - 1);

    // The faster one first: a body may have to wait for the end of the last piece before it.
    for mbps in [40, 5, 0] {
        save_total(&h, mbps);
        let local = fetch(&h, &admin, &home, Some(&range)).await;
        assert_eq!(local.status, StatusCode::PARTIAL_CONTENT);
        assert_eq!(local.took, Duration::ZERO, "a local one never waits");
        let remote = fetch(&h, &admin, &away, Some(&range)).await;
        assert_eq!(remote.status, StatusCode::PARTIAL_CONTENT);
        match mbps {
            0 => assert_eq!(
                remote.took,
                Duration::ZERO,
                "nothing is held without a total"
            ),
            _ => paced_at(&remote, mbps as usize),
        }

        assert!(remote.bytes == film_bytes[from..to], "the range's bytes");
        assert_eq!(remote.headers, local.headers);
        for (name, value) in [
            (header::CONTENT_LENGTH, (to - from).to_string()),
            (
                header::CONTENT_RANGE,
                format!("bytes {from}-{}/{}", to - 1, film_bytes.len()),
            ),
            (header::ACCEPT_RANGES, "bytes".to_owned()),
            (header::CACHE_CONTROL, "private, no-transform".to_owned()),
        ] {
            assert_eq!(remote.headers[&name], value, "{name}");
        }
        for name in [header::ETAG, header::LAST_MODIFIED] {
            assert!(remote.headers.contains_key(&name), "{name}");
        }
    }

    // The whole file too, and answers without one stay as they are.
    save_total(&h, 5);
    let whole = fetch(&h, &admin, &away, None).await;
    assert_eq!(whole.status, StatusCode::OK);
    assert!(whole.bytes == film_bytes);
    paced_at(&whole, 5);
    save_total(&h, 1_000);
    crate::contract::file_answers(&h, &admin, &away).await;
}

/// A harness whose ffmpeg needs no media: it writes an init segment and one media segment of
/// the given sizes, and runs until its session kills it. Keep the folder for as long as the
/// harness.
#[cfg(unix)]
async fn with_one_segment(init: usize, segment: usize) -> (Harness, tempfile::TempDir) {
    use std::os::unix::fs::PermissionsExt;
    fn boxed(kind: &[u8; 4], payload: &[u8]) -> Vec<u8> {
        let size = (payload.len() + 8) as u32;
        [&size.to_be_bytes(), &kind[..], payload].concat()
    }
    /// `bytes`, filled up to `size` with a box players skip.
    fn filled(bytes: Vec<u8>, size: usize) -> Vec<u8> {
        let rest = content(size - bytes.len() - 8);
        [bytes, boxed(b"free", &rest)].concat()
    }
    // One video track with the id 1 and a time scale of 1000, and a fragment of it at 10 s:
    // every conversion runs that far ahead of its playlist.
    let after_12 = |value: u32| [&[0; 12][..], &value.to_be_bytes()].concat();
    let mdia = [
        boxed(b"mdhd", &after_12(1000)),
        boxed(b"hdlr", b"\0\0\0\0\0\0\0\0vide"),
    ]
    .concat();
    let trak = [boxed(b"tkhd", &after_12(1)), boxed(b"mdia", &mdia)].concat();
    let moov = boxed(b"moov", &boxed(b"trak", &trak));
    let after_4 = |value: u32| [&[0; 4][..], &value.to_be_bytes()].concat();
    let traf = [
        boxed(b"tfhd", &after_4(1)),
        boxed(b"tfdt", &after_4(10_000)),
    ]
    .concat();
    let moof = boxed(b"moof", &boxed(b"traf", &traf));

    let bin = tempfile::tempdir().unwrap();
    std::fs::write(bin.path().join("init"), filled(moov, init)).unwrap();
    std::fs::write(bin.path().join("segment"), filled(moof, segment)).unwrap();
    let ffmpeg = bin.path().join("ffmpeg");
    std::fs::write(
        &ffmpeg,
        "#!/bin/sh\n\
         for last; do :; done\n\
         job=\"${last%.m3u8}\"\n\
         here=\"${0%/*}\"\n\
         cp \"$here/segment\" \"$job-0.m4s\"\n\
         cp \"$here/init\" \"$job-init.mp4\"\n\
         printf '#EXTM3U\\n#EXTINF:6.0,\\n%s\\n' \"${job##*/}-0.m4s\" > \"$last\"\n\
         exec sleep 600\n",
    )
    .unwrap();
    std::fs::set_permissions(&ffmpeg, std::fs::Permissions::from_mode(0o755)).unwrap();
    let h = Harness::builder()
        .ffmpeg(ffmpeg.to_str().unwrap())
        .build()
        .await;
    (h, bin)
}

#[cfg(unix)]
#[tokio::test]
async fn the_segments_of_a_remote_conversion_are_paced() {
    let sizes = [600_000, 1_000_000];
    let (h, _bin) = with_one_segment(sizes[0], sizes[1]).await;
    let admin = h.admin().await;
    let (_, film) = movie(&h, "Film").await;
    // A conversion for a viewer at `address`: its session, init segment and first segment.
    let convert_from = async |address: &str| {
        let mut body = direct();
        body["forceTranscode"] = json!(true);
        let info = play(&h, &admin, film, address, body).await.json_ok();
        assert_eq!(info["mode"], "transcode", "{info}");
        let session = info["sessionId"].as_str().unwrap().to_owned();
        let base = format!("/api/v1/playback/{session}");
        let state = h.get(&base, Some(&admin)).await.json_ok();
        let rendition = state["renditions"][0]["id"].as_str().unwrap();
        let files = ["init.mp4", "0.m4s"].map(|name| format!("{base}/{rendition}/{name}"));
        (session, files)
    };
    let (away, away_files) = convert_from(AWAY).await;
    let (_, home_files) = convert_from(HOME).await;

    for mbps in [5, 0] {
        save_total(&h, mbps);
        for (n, size) in sizes.into_iter().enumerate() {
            let local = fetch(&h, &admin, &home_files[n], None).await;
            assert_eq!(local.status, StatusCode::OK, "{}", home_files[n]);
            assert_eq!(local.took, Duration::ZERO, "a local one never waits");
            let remote = fetch(&h, &admin, &away_files[n], None).await;
            assert_eq!(remote.status, StatusCode::OK, "{}", away_files[n]);
            match mbps {
                0 => assert_eq!(
                    remote.took,
                    Duration::ZERO,
                    "nothing is held without a total"
                ),
                _ => paced_at(&remote, mbps as usize),
            }
            assert_eq!(remote.bytes.len(), size);
            assert!(remote.bytes == local.bytes, "the same bytes");
            for name in [
                header::CONTENT_LENGTH,
                header::CONTENT_TYPE,
                header::CACHE_CONTROL,
                header::ACCEPT_RANGES,
            ] {
                assert_eq!(remote.headers[&name], local.headers[&name], "{name}");
            }
            assert_eq!(remote.headers[header::CONTENT_LENGTH], size.to_string());
        }
    }

    // Its playback has just ended and its stream not yet: nobody knows any more that it was a
    // remote one, and what is still sent of it counts.
    save_total(&h, 5);
    assert!(h.state.playbacks.end(&away).is_some());
    let late = fetch(&h, &admin, &away_files[0], None).await;
    assert_eq!(late.status, StatusCode::OK);
    paced_at(&late, 5);
    h.state.transcoder.stop_all().await;
}
