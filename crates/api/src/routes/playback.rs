//! Starting playback and serving HLS.

use std::path::Path as FsPath;

use axum::Extension;
use axum::body::Body;
use axum::extract::{ConnectInfo, State};
use axum::http::{HeaderMap, HeaderValue, Request, StatusCode, header};
use axum::response::{IntoResponse, Response};
use serde::{Deserialize, Serialize};
use truckbed_core::events::Event;
use truckbed_core::model::{Permission, StreamKind};
use truckbed_db::{items, media};
use truckbed_transcode::decision::{
    self, AudioPlan, BurnSource, ClientCapabilities, Decision, PlayMode, Reason, VideoPlan,
};
use truckbed_transcode::prepared;
use truckbed_transcode::session::{PREPARED_ENCODER, rendition_id};
use truckbed_transcode::subtitles::{self, SubtitleKey, SubtitleTrack};
use truckbed_transcode::{PlannedRendition, SessionInfo};
use utoipa::ToSchema;

use super::items::{serve_file, visible_item};
use crate::dto::{
    ChapterDto, MESSAGE_MAX_CHARS, MessageRequest, MessageSent, StopReason, StopRequest,
};
use crate::error::{ApiError, ApiResult};
use crate::extract::{Json, Path};
use crate::pacing::paced;
use crate::playbacks::{NewPlayback, NoPlace, Playback, Playbacks, RemotePlace, finish};
use crate::state::{AnyArea, AppState, CurrentUser, ManageUsers, SeesUsers};
use crate::stream_plan;

/// Seconds after which a start the total rate for remote streams had no place for is worth
/// another try, as `Retry-After`: as long as for one that found every conversion slot taken.
const REMOTE_RATE_RETRY: HeaderValue = HeaderValue::from_static("30");

#[derive(Debug, Deserialize, ToSchema)]
#[serde(rename_all = "camelCase")]
pub struct PlaybackRequest {
    /// Which version of the item (default: the first).
    pub file_id: Option<i64>,
    /// Source stream index of the audio track (default: the file's default track).
    pub audio_stream_index: Option<i32>,
    /// Key (`s3`, `x7`) of a subtitle track to draw into the picture, from `subtitles`.
    /// Needed for image subtitles; optional for text ones (keeps ASS styling). Forces a
    /// transcode.
    pub burn_subtitle: Option<String>,
    /// Burn-in timing adjustment in milliseconds, from -600000 to 600000. Positive delays subtitles.
    #[serde(default)]
    pub subtitle_offset_ms: i64,
    /// Where to start, in ms.
    #[serde(default)]
    pub start_ms: i64,
    /// If the video has to be re-encoded anyway, make it no taller than this (e.g. the
    /// screen's height). Unlike `capabilities.maxHeight`, this never causes a transcode.
    pub preferred_max_height: Option<u32>,
    /// Re-encode even if the file could be played or remuxed.
    #[serde(default)]
    pub force_transcode: bool,
    /// Stream with qualities to switch between (ABR) rather than the file as it is: never
    /// direct play, and re-encoded when the copied video's lower renditions would change the
    /// codec for a client without `codecSwitch`. For a player that keeps running out of
    /// buffer. Ignored when the server offers one rendition per playback; a file with
    /// qualities made ahead of time gets it when at least two renditions would be offered.
    #[serde(default)]
    pub adaptive: bool,
    /// What the client can play.
    #[serde(default)]
    pub capabilities: ClientCapabilities,
    /// Issue a stream token (`streamToken` in the answer) for a player that can't send the
    /// session cookie or an `Authorization` header.
    #[serde(default)]
    pub stream_token: bool,
    /// The caller's playback session this one takes over from (a change of quality, audio
    /// or burned-in subtitles). It ends as the new one starts, so the change needs no
    /// second transcode slot, and the playback carries on under the new session without
    /// counting as stopped and started. Ignored if it isn't the caller's.
    #[serde(default)]
    pub replaces_session: Option<String>,
}

#[derive(Debug, Serialize, ToSchema)]
#[serde(rename_all = "camelCase")]
pub struct PlaybackInfo {
    pub mode: PlayMode,
    /// Why the file isn't played as-is (empty for direct play).
    pub reasons: Vec<Reason>,
    /// What to load: the file itself (direct) or an HLS master playlist.
    pub url: String,
    /// This playback's session, direct play included. Send it with progress reports, and
    /// end it with `DELETE /playback/{session}` when playback stops.
    pub session_id: Option<String>,
    pub file_id: i64,
    pub duration_ms: Option<i64>,
    pub video: VideoPlan,
    pub audio: Option<AudioPlan>,
    pub audio_stream_index: Option<i32>,
    /// Key of the subtitle drawn into the picture.
    pub burn_subtitle: Option<String>,
    /// The file's subtitle tracks. Show text ones from their WebVTT `url` (they're on the
    /// source timeline, so they line up with any play mode); image ones need `burnSubtitle`.
    pub subtitles: Vec<SubtitleTrack>,
    /// The file's chapters, in playback order.
    pub chapters: Vec<ChapterDto>,
    /// Encoder used for re-encoded video (`software`, `vaapi`, `nvenc`), or `prepared` for
    /// one that was made ahead of time.
    pub encoder: Option<String>,
    /// When asked for (`streamToken: true`): add `?st=<token>` (or `&st=`) to `url` and the
    /// subtitle URLs. Valid for this playback's URLs only (its HLS session, or the file for
    /// direct play, and the file's subtitles), until the session ends and for 24 hours at
    /// most. Playlists fetched with it carry it on to every URI they list.
    pub stream_token: Option<String>,
}

/// The signed-in device behind a request: its name and client app, as on the devices list.
async fn device_of(state: &AppState, current: &CurrentUser) -> (String, String) {
    truckbed_db::sessions::list_for_user(&state.db, current.user.id)
        .await
        .ok()
        .and_then(|all| all.into_iter().find(|s| Some(s.id) == current.session_id))
        .map(|s| (s.device_name, s.client))
        .unwrap_or_default()
}

/// Decides how to play an item on this client and starts a playback session at `startMs`:
/// an HLS session, or for a file played as-is a session that only says it's being watched.
#[utoipa::path(post, path = "/items/{id}/playback", tag = "playback", request_body = PlaybackRequest,
    params(("id" = i64, Path, description = "Item id")),
    responses(
        (status = 200, body = PlaybackInfo),
        (status = 400, description = "An unreadable body, an item that isn't a movie or an episode, or a subtitle that can't be drawn", body = truckbed_core::ApiErrorBody),
        (status = 401, body = truckbed_core::ApiErrorBody),
        (status = 403, body = truckbed_core::ApiErrorBody),
        (status = 404, body = truckbed_core::ApiErrorBody),
        (status = 422, description = "This client can't play the file; `not_analysed`: the server can't read it; `conversion_off`: the video would have to be converted, which this server doesn't do; the playback named in `replacesSession` goes on", body = truckbed_core::ApiErrorBody),
        (status = 429, description = "`remote_stream_limit`: from outside the local networks, the account already runs as many playbacks as its role allows", body = truckbed_core::ApiErrorBody),
        (status = 503, description = "Too many videos are being converted, of this encoder kind on the server or by this user; `remote_rate_limit`: from outside the local networks, the server already sends as many streams as its total rate for them carries, and `Retry-After` says when to ask again; the playback named in `replacesSession` goes on; `analysis_unavailable`: the file hasn't been analyzed yet and can't be for now (its disk is away, or ffprobe doesn't run)", body = truckbed_core::ApiErrorBody),
    ))]
pub async fn start_playback(
    State(state): State<AppState>,
    current: CurrentUser,
    Path(id): Path<i64>,
    headers: HeaderMap,
    peer: Option<Extension<ConnectInfo<std::net::SocketAddr>>>,
    Json(req): Json<PlaybackRequest>,
) -> ApiResult<Json<PlaybackInfo>> {
    if !(-600_000..=600_000).contains(&req.subtitle_offset_ms) {
        return Err(ApiError::bad_request(
            "subtitle offset must be between -600000 and 600000 ms",
        ));
    }
    let item = visible_item(&state, &current, id).await?;
    if !item.kind.is_playable() {
        return Err(ApiError::bad_request(
            "only movies and episodes can be played",
        ));
    }
    let files = media::files_for_item(&state.db, id).await?;
    let file = match req.file_id {
        Some(file_id) => files.into_iter().find(|f| f.id == file_id),
        None => files.into_iter().next(),
    }
    .ok_or_else(|| ApiError::not_found("file"))?;
    // The library index may not have reached this file (or is paused): analyze it now.
    let file = if file.probed_at.is_none() {
        state.library.analyse_now(&file).await?;
        media::files_for_item(&state.db, id)
            .await?
            .into_iter()
            .find(|f| f.id == file.id)
            .ok_or_else(|| ApiError::not_found("file"))?
    } else {
        file
    };
    // Still waiting: ffprobe didn't run or finish, or the file can't be opened for now.
    if file.probed_at.is_none() {
        return Err(ApiError::new(
            StatusCode::SERVICE_UNAVAILABLE,
            "analysis_unavailable",
            "this file can't be analyzed right now, so it can't be played yet; try again later",
        ));
    }
    if file.probe_error.is_some() {
        return Err(ApiError::new(
            StatusCode::UNPROCESSABLE_ENTITY,
            "not_analysed",
            "this file couldn't be analyzed, so it can't be played",
        ));
    }
    let streams = media::streams(&state.db, file.id).await?;
    let externals = media::external_subtitles(&state.db, file.id).await?;
    let chapters = media::chapters(&state.db, file.id).await?;
    let burn = match req.burn_subtitle.as_deref() {
        None | Some("") => None,
        Some(key) => Some(match SubtitleKey::parse(key) {
            Some(SubtitleKey::Stream(i)) => BurnSource::Stream(i),
            Some(SubtitleKey::External(id)) => {
                let ext = externals
                    .iter()
                    .find(|x| x.id == id)
                    .ok_or_else(|| ApiError::not_found("subtitle"))?;
                if !subtitles::is_text_subtitle(&ext.codec) {
                    return Err(ApiError::bad_request("this subtitle file can't be shown"));
                }
                BurnSource::File {
                    id,
                    path: ext.path.clone().into(),
                }
            }
            None => return Err(ApiError::bad_request("invalid subtitle key")),
        }),
    };
    let keyframes = media::keyframes(&state.db, file.id).await?;
    let replaces = req.replaces_session.as_deref();
    // Local or remote for the playback's whole life: by the address it started from, so a
    // playback that carries on from the one it replaces keeps that one's.
    let address = super::auth::client_ip(&state, &headers, peer);
    let remote = state.playbacks.remote_for(
        current.user.id,
        id,
        replaces,
        state.accounts.policy().is_remote(address),
    );
    let remote_limit = if remote {
        truckbed_db::roles::remote_streams(&state.db, current.user.role_id)
            .await?
            .unwrap_or(0)
    } else {
        0
    };
    let source = stream_plan::Source {
        file: &file,
        streams: &streams,
        keyframes: keyframes.as_deref(),
    };
    let asked = stream_plan::Asked {
        capabilities: &req.capabilities,
        audio_stream_index: req.audio_stream_index,
        burn_subtitle: burn,
        subtitle_offset_ms: req.subtitle_offset_ms,
        preferred_max_height: req.preferred_max_height,
        force_transcode: req.force_transcode,
    };
    let server = stream_plan::Server {
        max_transcode_height: state.max_transcode_height,
        gpu_tonemap: state.hardware.gpu.as_ref().is_some_and(|c| c.tonemap),
        remote_max_bitrate: remote
            .then(|| state.playbacks.policy().remote_max_bitrate())
            .flatten(),
    };
    let start = stream_plan::Start {
        user_id: current.user.id,
        item_id: id,
        start_ms: req.start_ms,
    };
    // Where the store of prepared qualities has a folder for the file, the playback is planned
    // with what that folder holds. Without a store nothing is looked up.
    let folder = stream_plan::Folder::of(&state.transcoder, &file).await;
    let (plan, stored) = match &folder {
        Some(folder) => {
            let offered = stream_plan::Counted::Offered;
            let stored = folder
                .plan(source, &asked, req.adaptive, &server, &start, offered)
                .await
                .map_err(|e| match e {
                    stream_plan::PlanError::Decision(e) => ApiError::from(e),
                    stream_plan::PlanError::Session(e) => ApiError::from(e),
                })?;
            (stored.plan, stored.session)
        }
        None => {
            let adaptive = req.adaptive && state.transcoder.renditions_per_playback() > 1;
            let plan = stream_plan::plan(source, &asked, adaptive, &server)?;
            (plan, None)
        }
    };
    let d = &plan.decision;
    let top = stored
        .as_ref()
        .and_then(|session| session.renditions.first());
    if d.mode != PlayMode::Direct {
        // Before anything is reserved, probed or ended: a viewer whose pick is refused goes on
        // with the stream they have.
        let top_prepared = top.is_some_and(|rendition| rendition.prepared);
        if let Err(refused) = state.transcoder.check_conversion(d, top_prepared) {
            note_unprepared(&state, id, &file, d, top);
            return Err(refused.into());
        }
    }
    let mut info = PlaybackInfo {
        mode: d.mode,
        reasons: d.reasons.clone(),
        url: format!(
            "{}/items/{id}/stream?fileId={}",
            truckbed_core::API_PREFIX,
            file.id
        ),
        session_id: None,
        file_id: file.id,
        duration_ms: file.duration_ms,
        video: d.video.clone(),
        audio: d.audio.clone(),
        audio_stream_index: d.audio_index,
        burn_subtitle: d.burn.as_ref().map(|b| b.key().to_string()),
        subtitles: subtitles::tracks(
            id,
            file.id,
            &streams,
            &externals,
            &req.capabilities.subtitle_formats,
        ),
        chapters: chapters.into_iter().map(Into::into).collect(),
        encoder: None,
        stream_token: None,
    };
    let (device, client) = device_of(&state, &current).await;
    let bitrate = sent_bitrate(d, file.bitrate);
    let new_playback = |session: String, mode: PlayMode| NewPlayback {
        id: session,
        user_id: current.user.id,
        item_id: id,
        file_id: file.id,
        mode,
        device: device.clone(),
        client: client.clone(),
        address,
        remote,
        position_ms: Some(req.start_ms.max(0)),
        bitrate,
    };
    // Counted and taken in one step, after the last await before the playback is
    // registered or its stream set up; given back if the start fails.
    let total = state.playbacks.policy().remote_total_bitrate_mbps;
    let place = if remote && (remote_limit > 0 || total > 0) {
        let place = state
            .playbacks
            .reserve_remote(current.user.id, remote_limit, replaces)
            .map_err(|full| match full {
                NoPlace::Account(running) => ApiError::new(
                    StatusCode::TOO_MANY_REQUESTS,
                    "remote_stream_limit",
                    format!(
                        "your account already runs {running} of the {remote_limit} streams \
                         its role allows from outside the local network; stop one and try again"
                    ),
                ),
                NoPlace::Server => ApiError::new(
                    StatusCode::SERVICE_UNAVAILABLE,
                    "remote_rate_limit",
                    "The server is sending as many streams outside its network as its \
                     connection carries. Try again in a moment.",
                )
                .with_header(header::RETRY_AFTER, REMOTE_RATE_RETRY),
            })?;
        Some(place)
    } else {
        None
    };
    if d.mode == PlayMode::Direct {
        let session = Playbacks::new_id();
        // A replaced HLS session gives its encoders and slot back.
        if let Some(old) = replaces {
            state.transcoder.end(old, current.user.id);
        }
        register(
            &state,
            new_playback(session.clone(), d.mode),
            replaces,
            place,
        );
        info.url = format!("{}&session={session}", info.url);
        if req.stream_token {
            info.stream_token = Some(state.stream_tokens.issue(
                current.user.id,
                id,
                file.id,
                session.clone(),
                true,
            ));
        }
        info.session_id = Some(session);
        return Ok(Json(info));
    }

    let mode = d.mode;
    let converted = plan.converts_video();
    // The store's own facts of the file start a session without ffmpeg or ffprobe; without
    // them, the file's analysis says how long it is and its end is read now.
    let (spec, key) = match (stored, &folder) {
        (Some(session), Some(folder)) => (session.spec, Some(&folder.key)),
        _ => {
            let duration_ms =
                stream_plan::duration_ms(&file, item.runtime_ms).ok_or_else(|| {
                    ApiError::new(
                        StatusCode::UNPROCESSABLE_ENTITY,
                        "cannot_play",
                        "the file's duration is unknown",
                    )
                })?;
            let mut last_frame_ms = None;
            if converted {
                last_frame_ms = truckbed_transcode::tail::last_frame_ms(
                    state.library.prober(),
                    std::path::Path::new(&file.path),
                    duration_ms,
                )
                .await;
            }
            let ends = truckbed_transcode::prepared::Source {
                duration_ms,
                last_frame_ms,
            };
            (plan.spec(&start, ends), None)
        }
    };
    if let Some(old) = replaces {
        // The old stream ends before the new one exists: its playback isn't over.
        state.playbacks.begin_handover(old, current.user.id);
        state.transcoder.end(old, current.user.id);
    }
    let created = state.transcoder.create_keyed(spec, key).await;
    let session = match created {
        Ok(session) => session,
        Err(e) => {
            // Nothing took over from the replaced stream, which is gone: so is its playback.
            if let Some(old) = replaces
                && let Some(ended) = state
                    .playbacks
                    .get(old)
                    .filter(|p| p.user_id == current.user.id)
                    .and_then(|p| state.playbacks.end(&p.id))
            {
                finish(&state, ended);
            }
            return Err(e.into());
        }
    };
    if converted {
        // No encoder runs for a video that comes from the store of prepared qualities.
        let encoder = match session.top().is_prepared() {
            true => PREPARED_ENCODER,
            false => state.transcoder.encoder_name(),
        };
        info.encoder = Some(encoder.to_owned());
    }
    register(
        &state,
        new_playback(session.id.clone(), mode),
        replaces,
        place,
    );
    info.url = format!(
        "{}/playback/{}/master.m3u8",
        truckbed_core::API_PREFIX,
        session.id
    );
    info.session_id = Some(session.id.clone());
    if req.stream_token {
        info.stream_token = Some(state.stream_tokens.issue(
            current.user.id,
            id,
            file.id,
            session.id.clone(),
            false,
        ));
    }
    Ok(Json(info))
}

/// Says what a server with a store of prepared qualities looked for when it refuses a
/// playback because conversion is off: the title, the file's key in the store, and the folder
/// its own rendition would have been served from. An owner reads from it what the store is
/// missing. Where the store has no folder for the file at all, the rendition has no name
/// there yet (how its segments are cut isn't known), so its id stands in. Without a store
/// nothing is said.
fn note_unprepared(
    state: &AppState,
    item: i64,
    file: &media::MediaFile,
    decision: &Decision,
    top: Option<&PlannedRendition>,
) {
    if state.transcoder.config().prepared_dir.is_none() {
        return;
    }
    let key = stream_plan::key(file).map(|key| key.to_string());
    let key = key
        .as_deref()
        .unwrap_or("(none: the file's name can't be one)");
    match top {
        Some(top) => tracing::info!(
            item,
            key,
            folder = %prepared::folder_name(&top.id, &top.recipe),
            "playback refused: conversion is off, and the prepared qualities don't hold this one"
        ),
        None => tracing::info!(
            item,
            key,
            rendition = %rendition_id(decision),
            "playback refused: conversion is off, and no qualities are prepared for this file"
        ),
    }
}

/// Registers a playback: a replaced playback of another item ends, a new one is announced.
/// The remote place reserved for it, if any, becomes the playback.
fn register(
    state: &AppState,
    new: NewPlayback,
    replaces: Option<&str>,
    place: Option<RemotePlace>,
) {
    let started = state.playbacks.start_with(new, replaces, place);
    if let Some(ended) = started.ended {
        finish(state, ended);
    }
    if let Some(event) = started.started {
        state.bus.publish(event);
    }
}

/// Bits per second of what a playback sends, as far as cheaply known: the file's bitrate
/// when the video is copied (direct play and remux), the encoder's targets when it is
/// converted (the best rendition's; audio counts only when it is converted too).
fn sent_bitrate(d: &decision::Decision, file_bitrate: Option<i64>) -> Option<u64> {
    match &d.video {
        VideoPlan::Copy => file_bitrate.filter(|b| *b > 0).map(|b| b as u64),
        VideoPlan::Encode { bitrate, .. } => Some(
            bitrate
                + match &d.audio {
                    Some(AudioPlan::Encode { bitrate, .. }) => *bitrate,
                    _ => 0,
                },
        ),
    }
}

/// The HLS session of the caller's own playback. Someone else's is answered as if there were
/// none, whatever the caller's role: managing playbacks takes their state and a way to stop
/// them, not what they play. An account that doesn't see the title any more (its libraries
/// changed, or the title is gone) is answered as for the title itself, and the playback ends.
async fn own_session(
    state: &AppState,
    current: &CurrentUser,
    id: &str,
) -> ApiResult<std::sync::Arc<truckbed_transcode::session::Session>> {
    let session = state
        .transcoder
        .get(id)
        .filter(|s| s.user_id == current.user.id)
        .ok_or_else(|| ApiError::not_found("playback session"))?;
    match visible_item(state, current, session.item_id).await {
        Ok(_) => Ok(session),
        Err(e) => {
            // Any other error says nothing about the title.
            if e.code() == "not_found"
                && let Some(ended) = state.playbacks.end(id)
            {
                tracing::info!(session = %id, "the account doesn't see the title any more, playback ended");
                close(state, ended).await;
            }
            Err(e)
        }
    }
}

/// Ends a playback taken out of the live list, and its HLS session with it: the encoders stop,
/// the slot is free and the files go. A direct-play one has none.
async fn close(state: &AppState, ended: Playback) {
    let id = ended.id.clone();
    finish(state, ended);
    state.transcoder.stop(&id).await;
}

/// The caller's own playback. Someone else's is answered as if there were none.
fn own_playback(state: &AppState, current: &CurrentUser, id: &str) -> ApiResult<Playback> {
    state
        .playbacks
        .get(id)
        .filter(|p| p.user_id == current.user.id)
        .ok_or_else(|| ApiError::not_found("playback session"))
}

/// The caller's own playback, or anyone's for someone who manages users.
fn visible_playback(state: &AppState, current: &CurrentUser, id: &str) -> ApiResult<Playback> {
    state
        .playbacks
        .get(id)
        .filter(|p| p.user_id == current.user.id || current.user.can(Permission::ManageUsers))
        .ok_or_else(|| ApiError::not_found("playback session"))
}

/// A playback's stream as the sessions list shows it: the HLS session's state, or for a file
/// played as-is a session with no renditions and no encoder.
async fn stream_info(state: &AppState, playback: &Playback) -> SessionInfo {
    match state.transcoder.get(&playback.id) {
        Some(session) => session.info().await,
        None => SessionInfo {
            id: playback.id.clone(),
            user_id: playback.user_id,
            item_id: playback.item_id,
            file_id: playback.file_id,
            mode: playback.mode,
            rendition: String::new(),
            encoder: String::new(),
            speed: None,
            throttled: false,
            segments_ready: 0,
            segment_count: 0,
            renditions: Vec::new(),
        },
    }
}

/// A playlist response. Requested with a stream token, every URI in it carries the token.
fn playlist(body: String, uri: &axum::http::Uri) -> Response {
    let body = match crate::stream_tokens::from_query(uri.query()) {
        Some(token) => crate::stream_tokens::tag_playlist(&body, token),
        None => body,
    };
    (
        [
            (header::CONTENT_TYPE, "application/vnd.apple.mpegurl"),
            (header::CACHE_CONTROL, "no-cache"),
        ],
        body,
    )
        .into_response()
}

async fn media_file(path: &FsPath, request: Request<Body>) -> ApiResult<Response> {
    let mut response = serve_file(path, request).await?;
    let headers = response.headers_mut();
    headers.insert(header::CONTENT_TYPE, HeaderValue::from_static("video/mp4"));
    headers.insert(
        header::CACHE_CONTROL,
        HeaderValue::from_static("private, max-age=3600"),
    );
    Ok(response)
}

/// The HLS master playlist of one of your own playback sessions. Someone else's is a 404, as
/// if there were none. So is one of a title you can't see any more, and that ends the session.
#[utoipa::path(get, path = "/playback/{session}/master.m3u8", tag = "playback",
    params(("session" = String, Path, description = "Playback session id")),
    responses(
        (status = 200, description = "HLS master playlist", content_type = "application/vnd.apple.mpegurl"),
        (status = 401, body = truckbed_core::ApiErrorBody),
        (status = 403, body = truckbed_core::ApiErrorBody),
        (status = 404, body = truckbed_core::ApiErrorBody),
        (status = 503, description = "Not ready in time; retry", body = truckbed_core::ApiErrorBody),
    ))]
pub async fn master(
    State(state): State<AppState>,
    current: CurrentUser,
    Path(session): Path<String>,
    uri: axum::http::Uri,
) -> ApiResult<Response> {
    let session = own_session(&state, &current, &session).await?;
    Ok(playlist(session.master_playlist().await?, &uri))
}

/// A rendition's media playlist (`index.m3u8`), init segment (`init.mp4`) or media segment
/// (`{n}.m4s`), of one of your own playback sessions: someone else's is a 404, as if there
/// were none. So is one of a title you can't see any more, and that ends the session.
/// Segments are produced on demand; a request may wait for the encoder.
#[utoipa::path(get, path = "/playback/{session}/{rendition}/{file}", tag = "playback",
    params(
        ("session" = String, Path, description = "Playback session id"),
        ("rendition" = String, Path, description = "Rendition id, from the master playlist"),
        ("file" = String, Path, description = "`index.m3u8`, `init.mp4` or `{n}.m4s`"),
    ),
    responses(
        (status = 200, description = "Playlist or segment"),
        (status = 206, description = "Partial content"),
        (status = 304, description = "The client's copy is current"),
        (status = 401, body = truckbed_core::ApiErrorBody),
        (status = 403, body = truckbed_core::ApiErrorBody),
        (status = 404, body = truckbed_core::ApiErrorBody),
        (status = 412, description = "`precondition_failed`: the file isn't the version a condition in the headers asks for", body = truckbed_core::ApiErrorBody),
        (status = 416, description = "`range_not_satisfiable`: the range isn't in the file, or is more than one. `Content-Range` says the file's length", body = truckbed_core::ApiErrorBody),
        (status = 503, description = "Not ready in time; retry", body = truckbed_core::ApiErrorBody),
    ))]
pub async fn rendition_file(
    State(state): State<AppState>,
    current: CurrentUser,
    Path((session, rendition, file)): Path<(String, String, String)>,
    request: Request<Body>,
) -> ApiResult<Response> {
    let session = own_session(&state, &current, &session).await?;
    let rendition = session
        .rendition(&rendition)
        .ok_or_else(|| ApiError::not_found("rendition"))?
        .clone();
    let response = match file.as_str() {
        "index.m3u8" => return Ok(playlist(rendition.media_playlist(), request.uri())),
        "init.mp4" => media_file(&rendition.init_segment().await?, request).await?,
        name => {
            let index: usize = name
                .strip_suffix(".m4s")
                .and_then(|n| n.parse().ok())
                .ok_or_else(|| ApiError::not_found("file"))?;
            // A player that has moved on can have the segment deleted between its path being
            // handed out and the file being opened. Asking once more makes it again.
            let (parts, _) = request.into_parts();
            let ask = || Request::from_parts(parts.clone(), Body::empty());
            match media_file(&rendition.segment(index).await?, ask()).await {
                Err(e) if e.code() == "not_found" => {
                    media_file(&rendition.segment(index).await?, ask()).await?
                }
                answer => answer?,
            }
        }
    };
    // Looked up only now: the file may have taken a while to be made.
    let playback = state.playbacks.get(&session.id);
    Ok(paced(response, state.playbacks.pace(playback.as_ref())))
}

/// A session's state: each rendition's encoder, speed and whether it keeps up. Players use
/// `slow` to stop picking renditions the server can't encode in time (ABR encoder feedback).
/// A direct-play session has no renditions.
#[utoipa::path(get, path = "/playback/{session}", tag = "playback",
    params(("session" = String, Path, description = "Playback session id")),
    responses(
        (status = 200, body = SessionInfo),
        (status = 401, body = truckbed_core::ApiErrorBody),
        (status = 403, body = truckbed_core::ApiErrorBody),
        (status = 404, body = truckbed_core::ApiErrorBody),
    ))]
pub async fn session_info(
    State(state): State<AppState>,
    current: CurrentUser,
    Path(session): Path<String>,
) -> ApiResult<Json<SessionInfo>> {
    let playback = visible_playback(&state, &current, &session)?;
    Ok(Json(stream_info(&state, &playback).await))
}

/// Ends one of your own playback sessions, as a player does when it closes. An HLS session's
/// encoders stop and its files are deleted; a direct-play session's file URL stops answering.
/// Someone else's is a 404, as if there were none: `POST /playback/{session}/stop` stops it.
#[utoipa::path(delete, path = "/playback/{session}", tag = "playback",
    params(("session" = String, Path, description = "Playback session id")),
    responses(
        (status = 204, description = "Ended"),
        (status = 401, body = truckbed_core::ApiErrorBody),
        (status = 403, body = truckbed_core::ApiErrorBody),
        (status = 404, body = truckbed_core::ApiErrorBody),
    ))]
pub async fn stop_playback(
    State(state): State<AppState>,
    current: CurrentUser,
    Path(session): Path<String>,
) -> ApiResult<StatusCode> {
    let playback = own_playback(&state, &current, &session)?;
    if let Some(ended) = state.playbacks.end(&playback.id) {
        close(&state, ended).await;
    }
    Ok(StatusCode::NO_CONTENT)
}

/// A message's text, trimmed: 400 unless it is 1 to [`MESSAGE_MAX_CHARS`] characters.
fn message_text(text: &str) -> ApiResult<String> {
    let text = text.trim();
    let chars = text.chars().count();
    if chars == 0 || chars > MESSAGE_MAX_CHARS {
        return Err(ApiError::bad_request(format!(
            "a message must be 1 to {MESSAGE_MAX_CHARS} characters"
        )));
    }
    Ok(text.to_owned())
}

/// Stops anyone's playback session, optionally with a message its viewer sees with the
/// "stopped" notice. Needs the `manage_users` permission. Like `DELETE /playback/{session}`,
/// an HLS session's encoders stop and a direct-play URL stops answering; the player learns
/// so from its next progress report (`stopReason: stopped`, `stopMessage`).
#[utoipa::path(post, path = "/playback/{session}/stop", tag = "playback", request_body = StopRequest,
    params(("session" = String, Path, description = "Playback session id")),
    responses(
        (status = 204, description = "Ended"),
        (status = 400, description = "The message is empty after trimming or too long", body = truckbed_core::ApiErrorBody),
        (status = 401, body = truckbed_core::ApiErrorBody),
        (status = 403, body = truckbed_core::ApiErrorBody),
        (status = 404, body = truckbed_core::ApiErrorBody),
    ))]
pub async fn stop_with_message(
    State(state): State<AppState>,
    ManageUsers(current): ManageUsers,
    Path(session): Path<String>,
    Json(req): Json<StopRequest>,
) -> ApiResult<StatusCode> {
    let message = match req.message.as_deref().map(str::trim) {
        None | Some("") => None,
        Some(text) => Some(
            state
                .playbacks
                .new_message(message_text(text)?, current.user.display_name.clone()),
        ),
    };
    let ended = state
        .playbacks
        .end(&session)
        .ok_or_else(|| ApiError::not_found("playback session"))?;
    state
        .playbacks
        .mark_stopped(&ended, StopReason::Stopped, message);
    close(&state, ended).await;
    Ok(StatusCode::NO_CONTENT)
}

/// Sends a message to a playback's viewer. The player shows it over the picture and keeps
/// playing; it arrives with the player's next progress report (`messages`), and the viewer's
/// live feed gets `playback_message` so the player reports at once. A playback keeps the
/// newest few messages until then. Needs the `manage_users` permission.
#[utoipa::path(post, path = "/playback/{session}/message", tag = "playback", request_body = MessageRequest,
    params(("session" = String, Path, description = "Playback session id")),
    responses(
        (status = 204, description = "Sent"),
        (status = 400, description = "The text is empty after trimming or too long", body = truckbed_core::ApiErrorBody),
        (status = 401, body = truckbed_core::ApiErrorBody),
        (status = 403, body = truckbed_core::ApiErrorBody),
        (status = 404, body = truckbed_core::ApiErrorBody),
    ))]
pub async fn send_message(
    State(state): State<AppState>,
    ManageUsers(current): ManageUsers,
    Path(session): Path<String>,
    Json(req): Json<MessageRequest>,
) -> ApiResult<StatusCode> {
    let message = state
        .playbacks
        .new_message(message_text(&req.text)?, current.user.display_name);
    let user_id = state
        .playbacks
        .queue_message(&session, message)
        .ok_or_else(|| ApiError::not_found("playback session"))?;
    state.bus.publish(Event::PlaybackMessage {
        session_id: session,
        user_id,
    });
    Ok(StatusCode::NO_CONTENT)
}

/// Sends a message to everyone watching: every playback in progress, as
/// `POST /playback/{session}/message` does for one. Answers how many playbacks got it.
/// Needs the `manage_users` permission.
#[utoipa::path(post, path = "/playback/messages", tag = "playback", request_body = MessageRequest,
    responses(
        (status = 200, body = MessageSent),
        (status = 400, description = "The text is empty after trimming or too long", body = truckbed_core::ApiErrorBody),
        (status = 401, body = truckbed_core::ApiErrorBody),
        (status = 403, body = truckbed_core::ApiErrorBody),
    ))]
pub async fn message_everyone(
    State(state): State<AppState>,
    ManageUsers(current): ManageUsers,
    Json(req): Json<MessageRequest>,
) -> ApiResult<Json<MessageSent>> {
    let message = state
        .playbacks
        .new_message(message_text(&req.text)?, current.user.display_name);
    let reached = state.playbacks.queue_message_all(&message);
    let sent = reached.len() as u32;
    for (session_id, user_id) in reached {
        state.bus.publish(Event::PlaybackMessage {
            session_id,
            user_id,
        });
    }
    Ok(Json(MessageSent { sent }))
}

/// A subtitle track (keys from `subtitles` in the playback info): a text track as WebVTT
/// (`{key}.vtt`), or the original for players that draw it themselves (`nativeUrl`): ASS/SSA
/// as `{key}.ass`, PGS as `{key}.sup`. Times are on the source timeline. Converted once, then
/// cached.
#[utoipa::path(get, path = "/items/{id}/files/{file_id}/subtitles/{name}", tag = "playback",
    params(
        ("id" = i64, Path, description = "Item id"),
        ("file_id" = i64, Path, description = "Media file id"),
        ("name" = String, Path, description = "`{key}.vtt`, e.g. `s3.vtt` or `x7.vtt`; `{key}.ass` or `{key}.sup` for a track's `nativeUrl`"),
    ),
    responses(
        (status = 200, description = "WebVTT, ASS or PGS", content_type = "text/vtt"),
        (status = 206, description = "Partial content", content_type = "text/vtt"),
        (status = 304, description = "The client's copy is current"),
        (status = 401, body = truckbed_core::ApiErrorBody),
        (status = 403, body = truckbed_core::ApiErrorBody),
        (status = 404, body = truckbed_core::ApiErrorBody),
        (status = 412, description = "`precondition_failed`: the file isn't the version a condition in the headers asks for", body = truckbed_core::ApiErrorBody),
        (status = 416, description = "`range_not_satisfiable`: the range isn't in the file, or is more than one. `Content-Range` says the file's length", body = truckbed_core::ApiErrorBody),
        (status = 422, description = "Image subtitles can't be converted", body = truckbed_core::ApiErrorBody),
    ))]
pub async fn subtitle(
    State(state): State<AppState>,
    current: CurrentUser,
    Path((id, file_id, name)): Path<(i64, i64, String)>,
    request: Request<Body>,
) -> ApiResult<Response> {
    visible_item(&state, &current, id).await?;
    let file = media::file(&state.db, file_id)
        .await?
        .filter(|f| f.item_id == id)
        .ok_or_else(|| ApiError::not_found("file"))?;
    let (key, ext) = name
        .rsplit_once('.')
        .and_then(|(k, ext)| Some((SubtitleKey::parse(k)?, ext)))
        .ok_or_else(|| ApiError::not_found("subtitle"))?;
    let (target, content_type) = match ext {
        "vtt" => (subtitles::Target::WebVtt, "text/vtt; charset=utf-8"),
        "ass" => (subtitles::Target::Ass, "text/x-ssa; charset=utf-8"),
        "sup" => (subtitles::Target::Sup, "application/octet-stream"),
        _ => return Err(ApiError::not_found("subtitle")),
    };
    // Originals only in the format they're in (`nativeUrl`), WebVTT for any text track.
    let servable = |codec: &str| match target {
        subtitles::Target::WebVtt => subtitles::is_text_subtitle(codec),
        _ => subtitles::native_format(codec).is_some_and(|(_, e)| e == ext),
    };
    let (input, stream, mtime_ms) = match key {
        SubtitleKey::Stream(index) => {
            let streams = media::streams(&state.db, file.id).await?;
            let s = streams
                .iter()
                .find(|s| s.index == index && s.kind == Some(StreamKind::Subtitle))
                .ok_or_else(|| ApiError::not_found("subtitle"))?;
            let codec = s.codec.as_deref().unwrap_or("");
            if target != subtitles::Target::WebVtt && !servable(codec) {
                return Err(ApiError::not_found("subtitle"));
            }
            if !servable(codec) {
                return Err(ApiError::new(
                    StatusCode::UNPROCESSABLE_ENTITY,
                    "image_subtitle",
                    "image subtitles can't be converted to text; burn them in instead",
                ));
            }
            (
                std::path::PathBuf::from(&file.path),
                Some(index),
                file.mtime_ms,
            )
        }
        SubtitleKey::External(ext_id) => {
            let ext = media::external_subtitles(&state.db, file.id)
                .await?
                .into_iter()
                .find(|x| x.id == ext_id)
                .filter(|x| servable(&x.codec))
                .ok_or_else(|| ApiError::not_found("subtitle"))?;
            let mtime = tokio::fs::metadata(&ext.path)
                .await
                .ok()
                .and_then(|m| m.modified().ok())
                .and_then(|t| t.duration_since(std::time::UNIX_EPOCH).ok())
                .map_or(0, |d| d.as_millis() as i64);
            (std::path::PathBuf::from(&ext.path), None, mtime)
        }
    };
    let cached = subtitles::cache_path(&state.subtitle_cache, file.id, key, mtime_ms, ext);
    subtitles::convert_cached(
        &state.transcoder.config().ffmpeg_path,
        &input,
        stream,
        target,
        &cached,
        std::time::Duration::from_secs(300),
    )
    .await
    .map_err(|e| {
        // The detail (ffmpeg's own words, which can name server paths) stays in the log.
        tracing::warn!(path = %input.display(), %key, "subtitle conversion failed: {e}");
        ApiError::new(
            StatusCode::UNPROCESSABLE_ENTITY,
            "subtitle_failed",
            "this subtitle couldn't be converted; see the server log",
        )
    })?;
    let mut response = serve_file(&cached, request).await?;
    let headers = response.headers_mut();
    headers.insert(header::CONTENT_TYPE, HeaderValue::from_static(content_type));
    headers.insert(
        header::CACHE_CONTROL,
        HeaderValue::from_static("private, max-age=3600"),
    );
    Ok(response)
}

/// Every playback in progress, direct play included, with who is watching what, on which
/// device and from where. Stop one with `POST /playback/{session}/stop`. Needs the
/// `manage_users` permission; a demo visitor gets their own playbacks.
#[utoipa::path(get, path = "/playback", tag = "playback",
    responses(
        (status = 200, body = [crate::dto::ActiveSession]),
        (status = 401, body = truckbed_core::ApiErrorBody),
        (status = 403, body = truckbed_core::ApiErrorBody),
    ))]
pub async fn list_sessions(
    State(state): State<AppState>,
    sees: SeesUsers,
) -> Json<Vec<crate::dto::ActiveSession>> {
    Json(active_sessions(&state, sees.only()).await)
}

/// Playbacks in progress, everyone's or `only` one account's, with their user and title filled
/// in, oldest first. Lookups that fail leave the field empty rather than hiding the session.
pub(crate) async fn active_sessions(
    state: &AppState,
    only: Option<i64>,
) -> Vec<crate::dto::ActiveSession> {
    let mut out = Vec::new();
    let playbacks = state.playbacks.list().into_iter();
    for playback in playbacks.filter(|p| only.is_none_or(|id| p.user_id == id)) {
        let info = stream_info(state, &playback).await;
        let username = truckbed_db::users::get(&state.db, info.user_id)
            .await
            .ok()
            .flatten()
            .map(|u| u.display_name);
        let item = items::get(&state.db, info.item_id).await.ok().flatten();
        let (mut series_title, mut season_number) = (None, None);
        if let Some(item) = &item
            && item.kind == truckbed_core::model::ItemKind::Episode
            && let Some(season_id) = item.parent_id
            && let Ok(Some(season)) = items::get(&state.db, season_id).await
        {
            season_number = season.index_number;
            if let Some(series_id) = season.parent_id
                && let Ok(Some(series)) = items::get(&state.db, series_id).await
            {
                series_title = Some(series.title);
            }
        }
        let position_ms = match playback.position_ms {
            Some(at) => Some(at),
            None => truckbed_db::user_data::get(&state.db, info.user_id, info.item_id)
                .await
                .ok()
                .map(|d| d.position_ms),
        };
        out.push(crate::dto::ActiveSession {
            username,
            item_title: item.as_ref().map(|i| i.title.clone()),
            episode_number: item.as_ref().and_then(|i| i.index_number),
            runtime_ms: item.as_ref().and_then(|i| i.runtime_ms),
            series_title,
            season_number,
            position_ms,
            state: playback.state,
            started_at: playback.started_at,
            device: playback.device,
            client: playback.client,
            address: playback.address.map(|a| a.to_string()),
            remote: playback.remote,
            info,
        });
    }
    out
}

/// The transcoding hardware in use: encoder, GPU and what it can do. Needs a settings area,
/// whichever it is.
#[utoipa::path(get, path = "/system/transcoding", tag = "system",
    responses(
        (status = 200, body = truckbed_transcode::HardwareInfo),
        (status = 401, body = truckbed_core::ApiErrorBody),
        (status = 403, body = truckbed_core::ApiErrorBody),
    ))]
pub async fn hardware(
    State(state): State<AppState>,
    _manager: AnyArea,
) -> Json<truckbed_transcode::HardwareInfo> {
    Json(state.hardware.clone())
}

#[cfg(test)]
mod subtitle_offset_tests {
    use super::PlaybackRequest;

    #[test]
    fn accepts_and_defaults_subtitle_offset() {
        let explicit: PlaybackRequest =
            serde_json::from_str(r#"{"subtitleOffsetMs":-1500}"#).unwrap();
        assert_eq!(explicit.subtitle_offset_ms, -1500);
        let default: PlaybackRequest = serde_json::from_str("{}").unwrap();
        assert_eq!(default.subtitle_offset_ms, 0);
    }
}
