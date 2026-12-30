//! A client that goes away in the middle of its request: the server drops the handler at the
//! wait it is at, and a change made in more than one step is made whole all the same.

use std::path::{Path, PathBuf};
use std::time::Duration;

use axum::body::Body;
use axum::http::{Method, StatusCode};
use serde_json::{Value, json};
use truckbed_auth::mfa;
use truckbed_core::events::Event;
use truckbed_db::{libraries, sqlx};
use truckbed_events::Receiver;
use wiremock::MockServer;

use crate::accounts::{self, HOST, ORIGIN, SoftAuthenticator, harness, link_token, next_mails};
use crate::branding::picture;
use crate::common::{
    ADMIN_PASSWORD, Harness, PASSWORD, SETUP_TOKEN, direct, hang_up_after, hang_up_once, movie,
    user, wait_for,
};
use crate::limits::with_stand_in_ffmpeg;
use crate::notifications::{drain, webhook};
use crate::revocation::{is_unauthorized, token_url};
use crate::themes::colors;

const LIMIT: Duration = Duration::from_secs(5);
const NEW_PASSWORD: &str = "another password 1";

/// Signs `name` in on another device and returns its token.
async fn sign_in(h: &Harness, name: &str, password: &str) -> String {
    let signed_in = h.login(name, password).await.json_ok();
    signed_in["token"].as_str().unwrap().to_owned()
}

/// Waits until the account has this many sign-ins left.
async fn sign_ins_left(h: &Harness, admin: &str, id: i64, expected: usize) {
    let uri = format!("/api/v1/users/{id}/sessions");
    wait_for("the other sign-ins to end", LIMIT, async || {
        let list = h.get(&uri, Some(admin)).await.json_ok();
        match list.as_array().unwrap().len() {
            left if left == expected => Ok(()),
            left => Err(format!("{left} are left, not {expected}")),
        }
    })
    .await;
}

/// The step that stores a new password.
const PASSWORD_STORED: &str = "UPDATE OF password_hash ON users";

#[tokio::test]
async fn your_new_password_signs_the_other_devices_out() {
    let h = Harness::new().await;
    let admin = h.admin().await;
    let (sam, own) = user(&h, &admin, "sam", json!({})).await;
    sign_in(&h, "sam", PASSWORD).await;
    let body = json!({"currentPassword": PASSWORD, "newPassword": NEW_PASSWORD});
    let change = h.put("/api/v1/auth/password", Some(&own), body);
    hang_up_after(&h, PASSWORD_STORED, change).await;
    sign_ins_left(&h, &admin, sam, 1).await;
    h.get("/api/v1/auth/me", Some(&own)).await.json_ok();
    sign_in(&h, "sam", NEW_PASSWORD).await;
}

#[tokio::test]
async fn a_password_set_with_a_reset_link_signs_every_device_out() {
    let h = harness().await;
    let admin = h.admin().await;
    let sam = accounts::user(&h, &admin, "sam", Some("sam@example.com")).await;
    sign_in(&h, "sam", "user-password").await;
    let send = format!("/api/v1/users/{sam}/password-reset");
    h.post(&send, Some(&admin), json!({})).await;
    let link = link_token(&next_mails(&h, 1).await[0]);
    let body = json!({"token": link, "newPassword": NEW_PASSWORD});
    let confirm = h.post("/api/v1/auth/password-reset/confirm", None, body);
    hang_up_after(&h, PASSWORD_STORED, confirm).await;
    sign_ins_left(&h, &admin, sam, 0).await;
    sign_in(&h, "sam", NEW_PASSWORD).await;
}

#[tokio::test]
async fn an_account_given_a_password_or_disabled_is_signed_out() {
    let h = Harness::new().await;
    let admin = h.admin().await;
    for (name, change) in [
        ("sam", json!({"password": NEW_PASSWORD})),
        ("kim", json!({"disabled": true})),
    ] {
        let (id, _) = user(&h, &admin, name, json!({})).await;
        let uri = format!("/api/v1/users/{id}");
        let change = h.patch(&uri, Some(&admin), change);
        hang_up_after(&h, PASSWORD_STORED, change).await;
        sign_ins_left(&h, &admin, id, 0).await;
    }
    sign_in(&h, "sam", NEW_PASSWORD).await;
}

/// Waits until the bus has had this event.
pub async fn heard(bus: &mut Receiver, event: &Event) {
    let mut seen = Vec::new();
    wait_for("an event", LIMIT, async || {
        seen.extend(drain(bus));
        match seen.contains(event) {
            true => Ok(()),
            false => Err(format!("{seen:?}, no {event:?}")),
        }
    })
    .await;
}

/// A deleted account's id can go to the next account made (SQLite gives the highest one out
/// again), so what it plays ends with it, and whoever shows it hears that it is gone.
#[tokio::test]
async fn a_deleted_account_ends_with_what_it_plays() {
    let h = Harness::new().await;
    let admin = h.admin().await;
    let (viewer, url) = token_url(&h, &admin).await;
    let mut bus = h.state.bus.subscribe();
    let delete = format!("/api/v1/users/{viewer}");
    hang_up_after(&h, "DELETE ON users", h.delete(&delete, Some(&admin))).await;
    wait_for("the account's playback to end", LIMIT, async || {
        match h.state.playbacks.list().len() {
            0 => Ok(()),
            n => Err(format!("{n} still running")),
        }
    })
    .await;
    heard(&mut bus, &Event::UserDeleted { user_id: viewer }).await;

    let (next, _) = user(&h, &admin, "next", json!({})).await;
    assert_eq!(next, viewer, "the next account has the deleted one's id");
    is_unauthorized(&h, &url, "the id is another account's").await;
}

/// A library's folder for a test, empty.
fn folder(h: &Harness, name: &str) -> PathBuf {
    let path = h.media.path().join(name);
    std::fs::create_dir(&path).unwrap();
    path
}

/// Waits until exactly these folders are watched, each for its library.
async fn watched(h: &Harness, expected: &[(PathBuf, i64)]) {
    let watcher = h.state.watcher.as_ref().unwrap();
    wait_for("the watched folders", LIMIT, async || {
        let now = watcher.watched();
        match now == expected {
            true => Ok(()),
            false => Err(format!("{now:?} are watched, not {expected:?}")),
        }
    })
    .await;
}

/// Waits until a scan of the library has ended.
async fn scanned(bus: &mut Receiver, library_id: i64) {
    let ended = Event::LibraryScanFinished {
        library_id,
        added: 0,
        updated: 0,
        removed: 0,
        failed: 0,
    };
    heard(bus, &ended).await;
}

const LIBRARIES: &str = "/api/v1/libraries";

/// A library in this folder, watched and scanned. Returns its id.
async fn library(h: &Harness, admin: &str, path: &Path) -> i64 {
    let mut bus = h.state.bus.subscribe();
    let body = json!({"name": "Films", "kind": "movies", "paths": [path]});
    let made = h.post(LIBRARIES, Some(admin), body).await;
    let id = made.json_at(StatusCode::CREATED)["id"].as_i64().unwrap();
    watched(h, &[(path.to_owned(), id)]).await;
    scanned(&mut bus, id).await;
    id
}

#[tokio::test]
async fn a_new_library_is_watched_and_scanned() {
    let h = Harness::builder().watched().build().await;
    let admin = h.admin().await;
    let films = folder(&h, "films");
    let mut bus = h.state.bus.subscribe();
    let body = json!({"name": "Films", "kind": "movies", "paths": [films]});
    let make = h.post(LIBRARIES, Some(&admin), body);
    hang_up_after(&h, "INSERT ON library_paths", make).await;
    let id = libraries::list(&h.state.db).await.unwrap()[0].id;
    scanned(&mut bus, id).await;
    watched(&h, &[(films, id)]).await;
}

#[tokio::test]
async fn a_librarys_new_folder_is_watched_and_scanned() {
    let h = Harness::builder().watched().build().await;
    let admin = h.admin().await;
    let id = library(&h, &admin, &folder(&h, "films")).await;
    let moved = folder(&h, "moved");
    let mut bus = h.state.bus.subscribe();
    let uri = format!("{LIBRARIES}/{id}");
    let change = h.patch(&uri, Some(&admin), json!({"paths": [moved]}));
    hang_up_after(&h, "INSERT ON library_paths", change).await;
    scanned(&mut bus, id).await;
    watched(&h, &[(moved, id)]).await;
}

#[tokio::test]
async fn a_deleted_librarys_folder_is_watched_no_more() {
    let h = Harness::builder().watched().build().await;
    let admin = h.admin().await;
    let id = library(&h, &admin, &folder(&h, "films")).await;
    let uri = format!("{LIBRARIES}/{id}");
    let delete = h.delete(&uri, Some(&admin));
    hang_up_after(&h, "DELETE ON libraries", delete).await;
    watched(&h, &[]).await;
}

/// Sends a request from a browser on the server's page and goes away after `step`.
async fn dropped(
    h: &Harness,
    step: &str,
    (method, uri): (Method, &str),
    who: Option<&str>,
    body: Value,
) {
    let uri = format!("/api/v1{uri}");
    let browser = [("origin", ORIGIN), ("host", HOST)];
    let request = h.send(method, &uri, who, Some(body), &browser);
    hang_up_after(h, step, request).await;
}

/// The id given out last in a table.
async fn newest(h: &Harness, table: &str) -> i64 {
    let id = format!("SELECT MAX(id) FROM {table}");
    sqlx::query_scalar(sqlx::AssertSqlSafe(id))
        .fetch_one(h.state.db.pool())
        .await
        .unwrap()
}

/// A change is stored first, and open pages, plugins and notifications hear of it next. Each
/// of these requests is dropped in between.
#[tokio::test]
async fn a_change_is_told_without_the_client_that_made_it() {
    let h = harness().await;
    h.set_policy(|p| p.open_signup = true);
    let admin = h.admin().await;
    let (sam, token) = user(&h, &admin, "sam", json!({})).await;
    let (admin, sams) = (Some(admin.as_str()), Some(token.as_str()));
    let (_, film) = movie(&h, "Film").await;
    let db = &h.state.db;
    let mut entries = Vec::new();
    for _ in 0..2 {
        let entry: i64 = sqlx::query_scalar(
            "INSERT INTO watch_history (user_id, item_id, kind, title, started_at, ended_at, play_method)
             VALUES (?, ?, 'movie', 'Film', 0, 0, 'direct') RETURNING id",
        )
        .bind(sam)
        .bind(film)
        .fetch_one(db.pool())
        .await
        .unwrap();
        entries.push(entry);
    }
    let address = json!({"email": "sam@example.com", "currentPassword": PASSWORD});
    h.patch("/api/v1/me", sams, address).await.json_ok();
    let link = link_token(&next_mails(&h, 1).await[0]);
    let password = json!({"password": PASSWORD});
    let begin = h.post("/api/v1/me/totp", sams, password.clone()).await;
    begin.json_ok();
    let secret = truckbed_db::accounts::totp(db, sam).await.unwrap().unwrap();
    let code = mfa::totp_code(&secret.secret, mfa::unix_secs());
    let browser = [("origin", ORIGIN), ("host", HOST)];
    let (post, start) = (Method::POST, "/api/v1/me/passkeys/start");
    let start = h.send(post, start, sams, Some(password.clone()), &browser);
    let start = start.await.json_ok();
    let credential = SoftAuthenticator::new().create(&start["options"]);
    let finish = json!({"ceremony": start["ceremony"], "name": "Phone", "credential": credential});
    let appearance = h.get("/api/v1/themes", admin).await.json_ok()["server"].clone();

    let mut bus = h.state.bus.subscribe();
    let mut expected = Vec::new();
    let mut expect = |what: &'static str, event| expected.push((what, event));
    let (create, replace) = (Method::POST, Method::PUT);
    let (change, delete) = (Method::PATCH, Method::DELETE);
    let of_sam = Event::UserUpdated { user_id: sam };
    let none = || json!({});

    // Accounts.
    let step = "UPDATE OF enabled_at ON user_totp";
    let uri = (create.clone(), "/me/totp/confirm");
    dropped(&h, step, uri, sams, json!({"code": code})).await;
    expect("authenticator on", of_sam.clone());
    let uri = (create.clone(), "/me/totp/disable");
    dropped(&h, "DELETE ON user_totp", uri, sams, password.clone()).await;
    expect("authenticator off", of_sam.clone());
    let uri = (create.clone(), "/me/passkeys/finish");
    dropped(&h, "INSERT ON passkeys", uri, sams, finish).await;
    expect("passkey added", of_sam.clone());
    let remove = format!("/me/passkeys/{}/remove", newest(&h, "passkeys").await);
    let uri = (create.clone(), remove.as_str());
    dropped(&h, "DELETE ON passkeys", uri, sams, password).await;
    expect("passkey removed", of_sam.clone());
    truckbed_db::accounts::begin_totp(db, sam, b"secret")
        .await
        .unwrap();
    let mfa = format!("/users/{sam}/mfa");
    let uri = (delete.clone(), mfa.as_str());
    dropped(&h, "DELETE ON user_totp", uri, admin, none()).await;
    expect("second step reset", of_sam.clone());
    let step = "UPDATE OF email_verified ON users";
    let uri = (create.clone(), "/auth/verify-email");
    dropped(&h, step, uri, None, json!({"token": link})).await;
    expect("address confirmed", of_sam.clone());
    let step = "UPDATE OF display_name ON users";
    let uri = (change.clone(), "/me");
    dropped(&h, step, uri, sams, json!({"displayName": "Sam S"})).await;
    expect("profile changed", of_sam.clone());
    let picture = Body::from(picture(40, 40, image::ImageFormat::Png));
    let put = h.send_body(
        Method::PUT,
        "/api/v1/me/avatar",
        sams,
        picture,
        &[("content-type", "image/png")],
    );
    hang_up_after(&h, "INSERT ON user_avatars", put).await;
    expect("picture set", of_sam.clone());
    let uri = (delete.clone(), "/me/avatar");
    dropped(&h, "DELETE ON user_avatars", uri, sams, none()).await;
    expect("picture removed", of_sam);
    let account = |name: &str| json!({"username": name, "password": PASSWORD});
    let uri = (create.clone(), "/users");
    dropped(&h, "INSERT ON users", uri, admin, account("kim")).await;
    let user_id = newest(&h, "users").await;
    expect("account made", Event::UserCreated { user_id });
    let uri = (create.clone(), "/auth/signup");
    dropped(&h, "INSERT ON users", uri, None, account("lee")).await;
    let signed_up = Event::UserSignedUp {
        user_id: newest(&h, "users").await,
        invite_id: None,
    };
    expect("signed up", signed_up);

    // Roles and themes.
    let uri = (create.clone(), "/roles");
    dropped(&h, "INSERT ON roles", uri, admin, json!({"name": "Crew"})).await;
    let role_id = newest(&h, "roles").await;
    expect("role made", Event::RoleCreated { role_id });
    let role = format!("/roles/{role_id}");
    let uri = (change.clone(), role.as_str());
    dropped(&h, "UPDATE ON roles", uri, admin, json!({"name": "Cast"})).await;
    expect("role changed", Event::RoleUpdated { role_id });
    let uri = (delete.clone(), role.as_str());
    dropped(&h, "DELETE ON roles", uri, admin, none()).await;
    expect("role deleted", Event::RoleDeleted { role_id });
    let body = json!({"name": "Dusk", "colors": colors("#101010", "#ffffff")});
    let uri = (create.clone(), "/themes");
    dropped(&h, "INSERT ON themes", uri, admin, body).await;
    expect("theme made", Event::AppearanceChanged);
    let theme = format!("/themes/custom-{}", newest(&h, "themes").await);
    let uri = (change, theme.as_str());
    dropped(&h, "UPDATE ON themes", uri, admin, json!({"name": "Dawn"})).await;
    expect("theme changed", Event::AppearanceChanged);
    let uri = (delete.clone(), theme.as_str());
    dropped(&h, "DELETE ON themes", uri, admin, none()).await;
    expect("theme deleted", Event::AppearanceChanged);
    let uri = (replace, "/appearance");
    dropped(&h, "UPDATE ON appearance", uri, admin, appearance).await;
    expect("server theme set", Event::AppearanceChanged);

    // What someone watched.
    let watched = |played| Event::ItemPlayed {
        user_id: sam,
        item_id: film,
        played,
    };
    let played = format!("/items/{film}/played");
    let uri = (create.clone(), played.as_str());
    dropped(&h, "INSERT ON user_item_data", uri, sams, none()).await;
    expect("marked watched", watched(true));
    let body = json!({"ids": [film], "played": false});
    let uri = (create.clone(), "/items/bulk/played");
    dropped(&h, "UPDATE ON user_item_data", uri, sams, body).await;
    expect("many marked unwatched", watched(false));
    let progress = format!("/items/{film}/progress");
    let uri = (create, progress.as_str());
    let body = json!({"positionMs": 60_000});
    dropped(&h, "UPDATE ON user_item_data", uri, sams, body).await;
    let progress = Event::PlaybackProgress {
        user_id: sam,
        item_id: film,
        position_ms: 60_000,
    };
    expect("progress reported", progress);
    let entry = format!("/me/history/{}", entries[0]);
    let uri = (delete.clone(), entry.as_str());
    dropped(&h, "DELETE ON watch_history", uri, sams, none()).await;
    expect("history entry removed", watched(false));
    let history = format!("/users/{sam}/history");
    let uri = (delete, history.as_str());
    dropped(&h, "DELETE ON watch_history", uri, admin, none()).await;
    expect(
        "history cleared",
        Event::WatchHistoryCleared { user_id: sam },
    );

    let mut seen = Vec::new();
    wait_for("every change to be told", LIMIT, async || {
        seen.extend(drain(&mut bus));
        let mut heard = seen.clone();
        let mut missing = Vec::new();
        for (what, event) in &expected {
            match heard.iter().position(|e| e == event) {
                Some(i) => _ = heard.swap_remove(i),
                None => missing.push(what),
            }
        }
        match missing.len() {
            0 => Ok(()),
            n => Err(format!("{n} of {} aren't: {missing:?}", expected.len())),
        }
    })
    .await;
}

/// The emails a change brings with it: the old address hears that it was replaced, and new
/// addresses, new accounts and invited people get their links.
#[tokio::test]
async fn the_emails_about_a_change_are_sent() {
    let h = harness().await;
    h.set_policy(|p| {
        p.open_signup = true;
        p.verify_email = true;
    });
    let admin = h.admin().await;
    let sam = accounts::user(&h, &admin, "sam", Some("sam@example.com")).await;
    let token = sign_in(&h, "sam", "user-password").await;
    let admin = Some(admin.as_str());

    let reset = format!("/users/{sam}/password-reset");
    let uri = (Method::POST, reset.as_str());
    dropped(&h, "INSERT ON email_tokens", uri, admin, json!({})).await;
    let step = "UPDATE OF email ON users";
    let body = json!({"email": "new@example.com", "currentPassword": "user-password"});
    dropped(&h, step, (Method::PATCH, "/me"), Some(&token), body).await;
    let body = json!({"username": "lee", "password": PASSWORD, "email": "lee@example.com"});
    let uri = (Method::POST, "/auth/signup");
    dropped(&h, "INSERT ON users", uri, None, body).await;
    let body = json!({"email": "friend@example.com"});
    let uri = (Method::POST, "/invites");
    dropped(&h, "INSERT ON invites", uri, admin, body).await;

    let expected = ["friend", "lee", "new", "sam", "sam"].map(|n| format!("{n}@example.com"));
    wait_for("the emails", LIMIT, async || {
        let sent = h.outbox.lock().unwrap();
        let mut to: Vec<_> = sent.iter().map(|mail| mail.to.clone()).collect();
        to.sort();
        match to == expected {
            true => Ok(()),
            false => Err(format!("they went to {to:?}")),
        }
    })
    .await;
}

#[tokio::test]
async fn the_first_account_ends_the_setup() {
    let h = Harness::new().await;
    let mut bus = h.state.bus.subscribe();
    let body = json!({"setupToken": SETUP_TOKEN, "username": "admin", "password": ADMIN_PASSWORD});
    let uri = (Method::POST, "/setup");
    dropped(&h, "INSERT ON users", uri, None, body).await;
    heard(&mut bus, &Event::UserCreated { user_id: 1 }).await;
    assert_eq!(*h.state.setup_token.lock().unwrap(), None);
}

#[tokio::test]
async fn the_library_index_stops_and_goes_on_as_it_was_stored() {
    let h = Harness::new().await;
    let admin = h.admin().await;
    for (what, step, paused) in [
        ("pause", "INSERT ON meta", true),
        ("resume", "DELETE ON meta", false),
    ] {
        let uri = format!("/libraries/index/{what}");
        let uri = (Method::POST, uri.as_str());
        dropped(&h, step, uri, Some(&admin), json!({})).await;
        wait_for("the index", LIMIT, async || {
            match h.state.library.index_status().paused {
                now if now == paused => Ok(()),
                now => Err(format!("paused: {now}, after {what}")),
            }
        })
        .await;
    }
}

/// A destination that is changed or deleted is failing no more, and what waited for it goes.
#[tokio::test]
async fn a_failing_destination_is_forgotten_when_it_changes_or_goes() {
    let server = MockServer::start().await;
    let h = Harness::new().await;
    let admin = h.admin().await;
    let events = json!(["sign_in_lockout"]);
    let id = webhook(&h, &admin, "Broken", &server.uri(), events).await;
    let uri = format!("/notifications/destinations/{id}");
    let failing = async |expected: bool| {
        wait_for("the destination", LIMIT, async || {
            match h.state.notifications.failure(id).is_some() {
                now if now == expected => Ok(()),
                now => Err(format!("failing: {now}")),
            }
        })
        .await;
    };
    for (method, step, body) in [
        (Method::PATCH, "UPDATE", json!({"name": "Mended"})),
        (Method::DELETE, "DELETE", json!({})),
    ] {
        h.state.bus.publish(Event::SignInLockedOut {
            // Not the same one twice: a repeat isn't sent.
            name: method.to_string(),
            address: None,
            user_id: None,
        });
        failing(true).await;
        let step = format!("{step} ON notification_destinations");
        dropped(&h, &step, (method, uri.as_str()), Some(&admin), body).await;
        failing(false).await;
    }
}

#[tokio::test]
async fn a_title_marked_for_a_refresh_gets_it() {
    for uri in ["/items/{id}/refresh", "/items/bulk/refresh"] {
        let server = MockServer::start().await;
        let h = Harness::builder().tmdb(&server).build().await;
        let admin = h.admin().await;
        let (_, film) = movie(&h, "Film").await;
        let to = uri.replace("{id}", &film.to_string());
        let step = "UPDATE OF metadata_wanted ON items";
        let body = json!({"ids": [film]});
        dropped(&h, step, (Method::POST, &to), Some(&admin), body).await;
        wait_for("the title to be looked up", LIMIT, async || {
            match server.received_requests().await.unwrap().len() {
                0 => Err(format!("nobody asked the provider after {uri}")),
                _ => Ok(()),
            }
        })
        .await;
    }
}

/// A player ends its playback as its page closes, so this client rarely stays for the answer:
/// the converted video goes all the same.
#[tokio::test]
async fn an_ended_playback_leaves_no_files() {
    let (h, _bin) = with_stand_in_ffmpeg().await;
    let admin = h.admin().await;
    let (_, film) = movie(&h, "Film").await;
    let mut body = direct();
    body["forceTranscode"] = json!(true);
    let uri = format!("/api/v1/items/{film}/playback");
    let info = h.post(&uri, Some(&admin), body).await.json_ok();
    let id = info["sessionId"].as_str().unwrap();
    let files = h.config_file.with_file_name("transcodes");
    let files = files.join(format!("session-{id}"));
    assert!(files.is_dir(), "{info}");

    let uri = format!("/api/v1/playback/{id}");
    let ended = || h.state.transcoder.get(id).is_none();
    hang_up_once(ended, h.delete(&uri, Some(&admin))).await;
    wait_for("the session's folder to go", LIMIT, async || {
        match files.exists() {
            false => Ok(()),
            true => Err("it is still there".to_owned()),
        }
    })
    .await;
}
