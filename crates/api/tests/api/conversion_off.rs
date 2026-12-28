//! A server that converts no video (`transcoding.max_cpu_transcodes` and `max_gpu_transcodes`
//! at 0): what needs no conversion plays, and a playback that needs one is refused before the
//! playback it would replace ends.

use std::path::Path;
use std::time::Duration;

use axum::http::{StatusCode, header};
use serde_json::{Value, json};
use truckbed_db::{media, sqlx};
use truckbed_library::Prober;

use crate::common::{Harness, Resp, direct, movie, start};
use crate::direct_play::{CONTENT, film_on_disk};

/// It has no ffmpeg either: a conversion that got as far as starting one would answer 500.
async fn converts_nothing() -> Harness {
    Harness::builder()
        .conversions_at_once(0)
        .ffmpeg("/nonexistent/ffmpeg")
        .build()
        .await
}

/// Asks to play `item` converted, in place of the playback `replaces`.
async fn ask_to_convert(h: &Harness, token: &str, item: i64, replaces: Option<&str>) -> Resp {
    let mut body = direct();
    body["forceTranscode"] = json!(true);
    body["replacesSession"] = json!(replaces);
    let uri = format!("/api/v1/items/{item}/playback");
    h.post(&uri, Some(token), body).await
}

/// The refusal has a code of its own, and doesn't invite another try as a full server does.
#[track_caller]
fn assert_conversion_off(answer: &Resp) {
    assert_eq!(
        answer.json_at(StatusCode::UNPROCESSABLE_ENTITY),
        json!({
            "code": "conversion_off",
            "message": "This server doesn't convert video, and this choice needs it.",
        })
    );
    assert_eq!(answer.headers.get(header::RETRY_AFTER), None);
}

/// Every playback in progress, as the admin sees it.
async fn playing(h: &Harness, admin: &str) -> Value {
    h.get("/api/v1/playback", Some(admin)).await.json_ok()
}

#[tokio::test]
async fn a_file_the_client_can_play_plays() {
    let h = converts_nothing().await;
    let admin = h.admin().await;
    let (film, _) = film_on_disk(&h, "Film").await;
    let uri = format!("/api/v1/items/{film}/playback");
    let info = h.post(&uri, Some(&admin), direct()).await.json_ok();
    assert_eq!(info["mode"], "direct", "{info}");
    let file = h.get(info["url"].as_str().unwrap(), Some(&admin)).await;
    assert_eq!((file.status, &file.body[..]), (StatusCode::OK, CONTENT));
}

/// A player that keeps running out of buffer asks for qualities to switch between. There are
/// none to offer, so it gets the file as it is, as on a server set to one rendition.
#[tokio::test]
async fn a_request_for_qualities_to_switch_between_plays_the_file_as_it_is() {
    let h = converts_nothing().await;
    let admin = h.admin().await;
    let (film, _) = film_on_disk(&h, "Film").await;
    let mut body = direct();
    body["adaptive"] = json!(true);
    let uri = format!("/api/v1/items/{film}/playback");
    let info = h.post(&uri, Some(&admin), body).await.json_ok();
    assert_eq!(info["mode"], "direct", "{info}");
}

#[tokio::test]
async fn a_playback_that_needs_a_conversion_is_refused() {
    let h = converts_nothing().await;
    let admin = h.admin().await;
    let (film, _) = film_on_disk(&h, "Film").await;
    assert_conversion_off(&ask_to_convert(&h, &admin, film, None).await);
    assert_eq!(playing(&h, &admin).await, json!([]));
}

#[tokio::test]
async fn a_refused_playback_leaves_the_one_it_would_replace_as_it_was() {
    let h = converts_nothing().await;
    let admin = h.admin().await;
    let (film, file) = film_on_disk(&h, "Film").await;
    let session = start(&h, &admin, film, None).await;
    let before = playing(&h, &admin).await;
    assert_eq!(before[0]["id"], session.as_str(), "{before}");

    assert_conversion_off(&ask_to_convert(&h, &admin, film, Some(&session)).await);
    assert_eq!(playing(&h, &admin).await, before);
    let stream = format!("/api/v1/items/{film}/stream?fileId={file}&session={session}");
    let stream = h.get(&stream, Some(&admin)).await;
    assert_eq!((stream.status, &stream.body[..]), (StatusCode::OK, CONTENT));
}

/// A movie whose file is `clip`, with what the library index knows of it.
async fn indexed(h: &Harness, clip: &Path) -> i64 {
    let (_, film) = movie(h, "Film").await;
    let file = sqlx::query_scalar("UPDATE media_files SET path = ? WHERE item_id = ? RETURNING id")
        .bind(clip.to_str().unwrap())
        .bind(film)
        .fetch_one(h.state.db.pool())
        .await
        .unwrap();
    let prober = Prober::new("ffprobe");
    let probe = prober.probe(clip).await.unwrap();
    media::set_probe(&h.state.db, file, &probe).await.unwrap();
    let limit = Duration::from_secs(60);
    let keyframes = prober.keyframes(clip, limit).await.unwrap();
    media::set_keyframes(&h.state.db, file, &keyframes)
        .await
        .unwrap();
    film
}

/// What a viewer meets: they pick a lower quality while a repackaged video plays.
#[tokio::test]
#[ignore = "needs TRUCKBED_SAMPLE_MEDIA (dev/truckbed check sets it)"]
async fn a_refused_lower_quality_leaves_a_repackaged_playback_running() {
    let samples = std::env::var("TRUCKBED_SAMPLE_MEDIA")
        .expect("TRUCKBED_SAMPLE_MEDIA points at the sample media (dev/truckbed gen-media)");
    let clip = "movies/Test Pattern One (2024)/Test Pattern One (2024).mkv";
    let h = Harness::builder().conversions_at_once(0).build().await;
    let admin = h.admin().await;
    let film = indexed(&h, &Path::new(&samples).join(clip)).await;
    let uri = format!("/api/v1/items/{film}/playback");
    let info = h.post(&uri, Some(&admin), direct()).await.json_ok();
    assert_eq!(info["mode"], "remux", "{info}");
    let session = info["sessionId"].as_str().unwrap();

    // The copy is all there is to choose from.
    let master = h.get(info["url"].as_str().unwrap(), Some(&admin)).await;
    assert_eq!(master.status, StatusCode::OK, "{}", master.text());
    let master = master.text();
    let offered: Vec<_> = master.lines().filter(|l| !l.starts_with('#')).collect();
    assert_eq!(offered.len(), 1, "{master}");
    let folder = offered[0].trim_end_matches("index.m3u8");
    let segment = async |index: usize| {
        let uri = format!("/api/v1/playback/{session}/{folder}{index}.m4s");
        h.get(&uri, Some(&admin)).await.status
    };
    assert_eq!(segment(0).await, StatusCode::OK);

    let mut lower = direct();
    lower["capabilities"]["maxHeight"] = json!(480);
    lower["replacesSession"] = json!(session);
    assert_conversion_off(&h.post(&uri, Some(&admin), lower).await);
    let still = playing(&h, &admin).await;
    assert_eq!(still.as_array().unwrap().len(), 1, "{still}");
    assert_eq!(still[0]["id"], session, "{still}");
    for index in [0, 1] {
        assert_eq!(segment(index).await, StatusCode::OK, "segment {index}");
    }
    h.state.transcoder.stop_all().await;
}
