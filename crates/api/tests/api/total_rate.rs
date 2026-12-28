//! The total rate for remote streams (`playback.remote_total_bitrate_mbps`): the video remote
//! playbacks are sent is paced and otherwise answered as ever, and a start is refused when the
//! total has no place left for it.

use std::collections::HashSet;
#[cfg(unix)]
use std::sync::atomic::{AtomicUsize, Ordering};
use std::time::Duration;

use axum::body::Body;
use axum::http::{HeaderMap, Method, Request, StatusCode, header};
#[cfg(unix)]
use futures::future::join;
use http_body_util::BodyExt;
use serde_json::{Value, json};
use tower::ServiceExt;
use truckbed_api::playbacks::PlaybackPolicy;

#[cfg(unix)]
use crate::caps::together;
#[cfg(unix)]
use crate::common::wait_for;
use crate::common::{Harness, Resp, direct, movie, role, user, with_files};
#[cfg(unix)]
use crate::ownership::with_idle_ffmpeg;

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

/// The session a start that must have been let in answers.
#[track_caller]
fn session_of(started: &Resp) -> String {
    let info = started.json_ok();
    info["sessionId"].as_str().unwrap().to_owned()
}

/// `answer` must be the refusal of a server without a place left.
#[track_caller]
fn no_place(answer: &Resp) {
    let body = answer.json_at(StatusCode::SERVICE_UNAVAILABLE);
    assert_eq!(body["code"], "remote_rate_limit", "{body}");
    assert_eq!(answer.headers[header::RETRY_AFTER], "30");
}

/// The sessions of every live playback, in no particular order.
async fn live(h: &Harness, admin: &str) -> HashSet<String> {
    let list = h.get("/api/v1/playback", Some(admin)).await.json_ok();
    let ids = list.as_array().unwrap().iter().map(|p| &p["id"]);
    ids.map(|id| id.as_str().unwrap().to_owned()).collect()
}

/// [`direct`], taking over from the session `replaces`.
fn instead_of(replaces: &str) -> Value {
    let mut body = direct();
    body["replacesSession"] = json!(replaces);
    body
}

#[tokio::test]
async fn a_total_has_places_for_so_many_remote_streams() {
    let h = Harness::new().await;
    let admin = h.admin().await;
    let (_, film) = movie(&h, "Film").await;
    let (_, ann) = user(&h, &admin, "ann", json!({})).await;
    let (_, ben) = user(&h, &admin, "ben", json!({})).await;
    let (_, cat) = user(&h, &admin, "cat", json!({})).await;
    let start = async |who: &str, from: &str, body: Value| play(&h, who, film, from, body).await;
    save_total(&h, 5);

    // Local playbacks take no place, before and after.
    let home = session_of(&start(&cat, HOME, direct()).await);
    let anns = session_of(&start(&ann, AWAY, direct()).await);
    let bens = session_of(&start(&ben, AWAY, direct()).await);
    no_place(&start(&cat, AWAY, direct()).await);
    let more = session_of(&start(&cat, HOME, direct()).await);

    // A paused one keeps its place.
    crate::messages::report(&h, &ben, film, &bens, "paused").await;
    no_place(&start(&cat, AWAY, direct()).await);

    // A change of one's own stream needs none; naming someone else's gets none, and theirs
    // goes on.
    let anns = session_of(&start(&ann, AWAY, instead_of(&anns)).await);
    no_place(&start(&cat, AWAY, instead_of(&bens)).await);
    let mut expected = HashSet::from([home, more, anns.clone(), bens.clone()]);
    assert_eq!(live(&h, &admin).await, expected);

    // A larger total lets the next one in. A smaller one ends nobody.
    save_total(&h, 8);
    let cats = session_of(&start(&cat, AWAY, direct()).await);
    expected.insert(cats.clone());
    no_place(&start(&ann, AWAY, direct()).await);
    save_total(&h, 5);
    assert_eq!(live(&h, &admin).await, expected);
    // Nor does it refuse a change of a stream it didn't end.
    let changed = session_of(&start(&ann, AWAY, instead_of(&anns)).await);
    expected.remove(&anns);
    expected.insert(changed);
    assert_eq!(live(&h, &admin).await, expected);
    for (who, session) in [(&ben, &bens), (&cat, &cats)] {
        no_place(&start(&ann, AWAY, direct()).await);
        let uri = format!("/api/v1/playback/{session}");
        let ended = h.delete(&uri, Some(who)).await;
        assert_eq!(ended.status, StatusCode::NO_CONTENT, "{}", ended.text());
    }
    session_of(&start(&ann, AWAY, direct()).await);

    // Without a total nobody is counted.
    save_total(&h, 0);
    for _ in 0..5 {
        session_of(&start(&cat, AWAY, direct()).await);
    }
}

#[tokio::test]
async fn the_accounts_limit_answers_before_the_totals() {
    let h = Harness::new().await;
    let admin = h.admin().await;
    let (_, film) = movie(&h, "Film").await;
    let one = role(&h, &admin, json!({"name": "One", "remoteStreams": 1})).await;
    let (_, ann) = user(&h, &admin, "ann", json!({"roleId": one})).await;
    let (_, ben) = user(&h, &admin, "ben", json!({"roleId": one})).await;
    save_total(&h, 1);
    let anns = session_of(&play(&h, &ann, film, AWAY, direct()).await);
    let refused = play(&h, &ann, film, AWAY, direct()).await;
    let body = refused.json_at(StatusCode::TOO_MANY_REQUESTS);
    assert_eq!(body["code"], "remote_stream_limit", "{body}");
    no_place(&play(&h, &ben, film, AWAY, direct()).await);
    // Both limits are full, and her own stream still makes room for the next.
    session_of(&play(&h, &ann, film, AWAY, instead_of(&anns)).await);
}

/// The place is taken before anything of the replaced stream ends.
#[cfg(unix)]
#[tokio::test]
async fn a_refused_change_leaves_the_stream_running() {
    let h = with_idle_ffmpeg().await;
    let admin = h.admin().await;
    let (_, film) = movie(&h, "Film").await;
    let (_, next) = movie(&h, "Next").await;
    let (_, ann) = user(&h, &admin, "ann", json!({})).await;
    let mut conversion = direct();
    conversion["forceTranscode"] = json!(true);
    // One place, and a stream in it. At home she needs none.
    save_total(&h, 2);
    let anns = session_of(&play(&h, &ann, film, HOME, conversion.clone()).await);
    let other = session_of(&play(&h, &admin, film, AWAY, direct()).await);

    // From outside she goes on to the next film: one more remote stream.
    conversion["replacesSession"] = json!(anns);
    for body in [instead_of(&anns), conversion] {
        no_place(&play(&h, &ann, next, AWAY, body).await);
        assert!(h.state.transcoder.get(&anns).is_some(), "it still converts");
        let expected = HashSet::from([anns.clone(), other.clone()]);
        assert_eq!(live(&h, &admin).await, expected);
    }
    h.state.transcoder.stop_all().await;
}

/// Twenty starts at once for the two places of a total: exactly two get through. Each burns in
/// a subtitle, whose conversion is awaited between the count and the playback being registered,
/// and that conversion ends only once the others have been refused: a check that counted
/// without taking the place would refuse nobody.
#[cfg(unix)]
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn simultaneous_remote_starts_get_exactly_the_places() {
    use std::os::unix::fs::PermissionsExt;
    const ASKED: usize = 20;
    const PLACES: usize = 2;
    let bin = tempfile::tempdir().unwrap();
    let ffmpeg = bin.path().join("ffmpeg");
    std::fs::write(
        &ffmpeg,
        "#!/bin/sh\n\
         for last; do :; done\n\
         case \" $* \" in *\" -f ass \"*) ;; *) exec sleep 600;; esac\n\
         until [ -e \"${0%/*}/go\" ]; do sleep 0.05; done\n\
         : > \"$last\"\n",
    )
    .unwrap();
    std::fs::set_permissions(&ffmpeg, std::fs::Permissions::from_mode(0o755)).unwrap();
    let h = Harness::builder()
        .ffmpeg(ffmpeg.to_str().unwrap())
        // Room to convert all of them: only the places may refuse one.
        .conversions_at_once(ASKED)
        .build()
        .await;
    let admin = h.admin().await;
    let (_, film) = movie(&h, "Film").await;
    let (_, subtitle) = with_files(&h, film, b"film").await;
    let mut viewers = Vec::new();
    for name in ["ann", "ben", "cat", "dan"] {
        viewers.push(user(&h, &admin, name, json!({})).await.1);
    }
    save_total(&h, 5);

    let mut body = direct();
    body["burnSubtitle"] = json!(format!("x{subtitle}"));
    let refused = AtomicUsize::new(0);
    let starts = viewers.iter().cycle().take(ASKED).map(async |viewer| {
        let answer = play(&h, viewer, film, AWAY, body.clone()).await;
        if answer.status != StatusCode::OK {
            refused.fetch_add(1, Ordering::Relaxed);
        }
        answer
    });
    let let_go = async {
        let limit = Duration::from_secs(20);
        wait_for("all but two to be refused", limit, async || {
            match refused.load(Ordering::Relaxed) {
                n if n == ASKED - PLACES => Ok(()),
                n => Err(format!("{n} of {ASKED} are")),
            }
        })
        .await;
        std::fs::write(bin.path().join("go"), "").unwrap();
    };
    let (answers, ()) = join(together(&h, starts), let_go).await;

    let (through, refused): (Vec<_>, Vec<_>) =
        answers.iter().partition(|r| r.status == StatusCode::OK);
    assert_eq!((through.len(), refused.len()), (PLACES, ASKED - PLACES));
    refused.into_iter().for_each(no_place);
    let sessions: HashSet<String> = through.into_iter().map(session_of).collect();
    assert_eq!(live(&h, &admin).await, sessions);
    h.state.transcoder.stop_all().await;
}
