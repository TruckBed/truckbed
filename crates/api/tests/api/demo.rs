//! Demo visitors (`server.demo`): entering without an account, how many there may be, what a
//! visitor may read and change, and how they go.

use std::collections::{BTreeMap, BTreeSet};
use std::time::Duration;

use axum::body::Body;
use axum::http::{Method, Request, StatusCode, header};
use axum::response::IntoResponse;
use http_body_util::BodyExt;
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use tower::ServiceExt;
use truckbed_api::accounts::{AccountPolicy, MfaRequirement};
use truckbed_api::demo::{self, HIDDEN_READS, Limits, OWN_WRITES};
use truckbed_api::playbacks::PlaybackPolicy;
use truckbed_core::events::Event;
use truckbed_core::model::{LibraryKind, SettingsArea};
use truckbed_db::users::{self, User};
use truckbed_db::{accounts, libraries, now_ms, sqlx};
use truckbed_settings::{Settings, SettingsRegistry, SettingsSection};

use crate::accounts::confirmed_address;
use crate::caps::together;
use crate::common::{
    ADMIN_PASSWORD, Harness, Resp, direct, hang_up_after, movie, next_frame, open_events,
    read_until, series, start, user, with_files, with_live_accounts,
};
use crate::contract::{OPERATIONS, example, wrong};
use crate::hang_ups::heard;
use crate::notifications::drain;

const ENTER: &str = "/api/v1/auth/demo";

/// A server that is a demo, set up. Returns the admin's token too.
async fn a_demo() -> (Harness, String) {
    let h = Harness::builder()
        .account_policy(AccountPolicy {
            demo: true,
            ..AccountPolicy::default()
        })
        .build()
        .await;
    let admin = h.admin().await;
    (h, admin)
}

/// Asks to enter from `address`.
async fn ask(h: &Harness, address: &str) -> Resp {
    let from = [("x-forwarded-for", address)];
    h.send(Method::POST, ENTER, None, Some(json!({})), &from)
        .await
}

/// Enters, from an address of its own, and returns the visitor's id and token.
async fn visitor(h: &Harness) -> (i64, String) {
    let entered: i64 = sqlx::query_scalar("SELECT COALESCE(MAX(id), 0) FROM users")
        .fetch_one(h.state.db.pool())
        .await
        .unwrap();
    let body = ask(h, &format!("203.0.113.{entered}")).await.json_ok();
    let token = body["token"].as_str().unwrap().to_owned();
    (body["user"]["id"].as_i64().unwrap(), token)
}

#[tokio::test]
async fn anyone_enters_a_demo_with_an_account_of_their_own() {
    let (h, admin) = a_demo().await;
    let options = h.get("/api/v1/auth/options", None).await.json_ok();
    assert_eq!(options["demo"], true);
    let mut bus = h.state.bus.subscribe();

    let device = json!({"deviceName": " Laptop ", "client": "truckbed-web"});
    let r = h.post(ENTER, None, device).await;
    let body = r.json_ok();
    let token = body["token"].as_str().unwrap();
    let cookie = r.headers[header::SET_COOKIE].to_str().unwrap();
    assert!(
        cookie.starts_with(&format!("truckbed_session={token};")),
        "{cookie}"
    );
    let user = &body["user"];
    assert_eq!(user["visitor"], true, "{user}");
    assert_eq!(user["displayName"], "Visitor");
    assert_eq!(user["roleName"], "Demo visitor");
    // The role starts without the two areas that are about other people.
    let left_out = [SettingsArea::Logs, SettingsArea::Notifications];
    let areas = SettingsArea::ALL.iter().filter(|a| !left_out.contains(a));
    assert_eq!(
        user["settingsAreas"],
        json!(areas.collect::<Vec<_>>()),
        "{user}"
    );
    assert_eq!(user["email"], Value::Null);
    let username = user["username"].as_str().unwrap();
    let digits = username.strip_prefix("visitor-").unwrap();
    let hex = |c: char| c.is_ascii_digit() || ('a'..='f').contains(&c);
    assert!(digits.len() == 12 && digits.chars().all(hex), "{username}");

    let me = h.get("/api/v1/auth/me", Some(token)).await.json_ok();
    assert_eq!((&me["id"], &me["visitor"]), (&user["id"], &json!(true)));
    let devices = h.get("/api/v1/me/sessions", Some(token)).await.json_ok();
    assert_eq!(devices.as_array().unwrap().len(), 1);
    assert_eq!(devices[0]["deviceName"], "Laptop", "{devices}");
    assert_eq!(devices[0]["client"], "truckbed-web");

    // Nobody signed up: the role the first visitor made is all there is to hear of.
    let role_id = user["roleId"].as_i64().unwrap();
    assert_eq!(drain(&mut bus), [Event::RoleCreated { role_id }]);
    let (second, _) = visitor(&h).await;
    assert_eq!(drain(&mut bus), []);
    assert_ne!(Some(second), user["id"].as_i64());

    // There is no password to sign in with, and other accounts aren't visitors.
    for password in ["", "!", "not-a-real-password"] {
        let r = h.login(username, password).await;
        let problem = wrong(&r, StatusCode::UNAUTHORIZED, "invalid_credentials");
        assert_eq!(problem, None, "{password:?}");
    }
    let me = h.get("/api/v1/auth/me", Some(&admin)).await.json_ok();
    assert_eq!(me["visitor"], false);
}

#[tokio::test]
async fn nobody_enters_a_server_that_is_no_demo_or_is_not_set_up() {
    let h = Harness::new().await;
    let refused = async |what: &str| {
        let r = ask(&h, "203.0.113.1").await;
        assert_eq!(wrong(&r, StatusCode::FORBIDDEN, "demo_off"), None, "{what}");
        let options = h.get("/api/v1/auth/options", None).await.json_ok();
        assert_eq!(options["demo"], false, "{what}");
    };
    refused("off, and not set up").await;
    // A visitor who came first would be the account that says the server is set up.
    h.set_policy(|p| p.demo = true);
    refused("on, and not set up").await;
    h.set_policy(|p| p.demo = false);
    h.admin().await;
    refused("off").await;
    h.set_policy(|p| p.demo = true);
    ask(&h, "203.0.113.1").await.json_ok();
}

#[tokio::test]
async fn the_eleventh_entry_from_one_address_waits() {
    let (h, _) = a_demo().await;
    for n in 1..=10 {
        let r = ask(&h, "203.0.113.1").await;
        assert_eq!(r.status, StatusCode::OK, "entry {n}: {}", r.text());
    }
    let r = ask(&h, "203.0.113.1").await;
    let status = StatusCode::TOO_MANY_REQUESTS;
    assert_eq!(wrong(&r, status, "too_many_requests"), None);
    assert!(r.headers.contains_key(header::RETRY_AFTER));
    ask(&h, "203.0.113.2").await.json_ok();
}

#[tokio::test]
async fn required_two_step_sign_in_does_not_ask_a_visitor() {
    let (h, admin) = a_demo().await;
    let (_, token) = visitor(&h).await;
    for require in [MfaRequirement::Admins, MfaRequirement::Everyone] {
        h.set_policy(|p| p.require_mfa = require);
        let me = h.get("/api/v1/auth/me", Some(&token)).await.json_ok();
        assert_eq!(me["mfaSetupRequired"], false, "{require:?}");
        h.get("/api/v1/libraries", Some(&token)).await.json_ok();
        let r = h.get("/api/v1/libraries", Some(&admin)).await;
        let asked = wrong(&r, StatusCode::FORBIDDEN, "mfa_setup_required");
        assert_eq!(asked, None, "{require:?}");
    }
    h.login("admin", ADMIN_PASSWORD).await.json_ok();
}

/// The reads of the contract by what a visitor gets from them, beside `demo::HIDDEN_READS`.
/// Their own: their account's data, and the titles their role lets them see.
const OWN_READS: [&str; 33] = [
    "/auth/me",
    "/events",
    "/items/latest",
    "/items/resume",
    "/items/{id}",
    "/items/{id}/children",
    "/items/{id}/files/{file_id}/subtitles/{name}",
    "/items/{id}/images/{kind}",
    "/items/{id}/next-episode",
    "/items/{id}/similar",
    "/items/{id}/stream",
    "/items/{id}/track-preferences",
    "/libraries",
    "/libraries/{id}",
    "/libraries/{id}/filters",
    "/libraries/{id}/items",
    "/libraries/{id}/items/genres",
    "/libraries/{id}/items/ids",
    "/me/history",
    "/me/passkeys",
    "/me/preferences",
    "/me/sessions",
    "/me/statistics",
    "/me/totp",
    "/me/views",
    "/playback/{session}",
    "/playback/{session}/master.m3u8",
    "/playback/{session}/{rendition}/{file}",
    "/playlists",
    "/playlists/{id}",
    "/search",
    "/themes",
    "/ui/extensions",
];
/// The dashboard, as anyone with their role reads it.
const VIEWS: [&str; 11] = [
    "/libraries/activity",
    "/plugins",
    "/plugins/{id}",
    "/plugins/{id}/settings",
    "/settings",
    "/settings/audit",
    "/settings/export",
    "/system/metrics",
    "/system/problems",
    "/system/transcoding",
    "/users/{id}/avatar",
];
/// What the visitors' role doesn't hold as it is made (the Notifications area): refused as
/// for anyone without it.
const LEFT_OUT: [&str; 2] = ["/notifications/destinations", "/notifications/options"];
/// What only `manage_users` gives anyone else, narrowed (`SeesUsers`).
const NARROWED: [&str; 9] = [
    "/invites",
    "/playback",
    "/roles",
    "/statistics/most-played",
    "/statistics/users",
    "/users",
    "/users/{id}/history",
    "/users/{id}/sessions",
    "/users/{id}/statistics",
];

/// Every operation of the contract, as a visitor. A route added later is refused if it changes
/// anything, and fails this test if it is a read, until somebody says what a visitor gets.
#[tokio::test]
async fn a_visitor_gets_from_every_route_what_its_class_says() {
    let (h, _) = a_demo().await;
    // The ids an `example` holds name something: account, library and title 1.
    assert_eq!(movie(&h, "Heat").await, (1, 1));
    let (id, token) = visitor(&h).await;
    let mut problems = Vec::new();
    let mut found = BTreeSet::new();
    for operation in OPERATIONS.iter().filter(|o| !o.is_public()) {
        let name = operation.name();
        let route = operation.path.strip_prefix("/api/v1").unwrap();
        let method = &operation.method;
        let is_read = method == Method::GET;
        let own = OWN_WRITES.iter().any(|(m, r)| (m, *r) == (method, route));
        let listed = |list: &[&str]| is_read && list.contains(&route);
        let classes: Vec<&str> = [
            ("own", own || listed(&OWN_READS)),
            ("view", listed(&VIEWS)),
            ("left out", listed(&LEFT_OUT)),
            ("narrowed", listed(&NARROWED)),
            ("hidden", listed(HIDDEN_READS)),
            ("refused", !is_read && !own),
        ]
        .into_iter()
        .filter_map(|(class, is)| is.then_some(class))
        .collect();
        let [class] = classes[..] else {
            problems.push(format!("{name}: class it in demo.rs, it is {classes:?}"));
            continue;
        };
        found.insert((method.to_string(), route));

        if route == "/events" {
            drop(open_events(&h, &token, "").await);
            continue;
        }
        // What signs the caller out gets a visitor of its own.
        let signs_out = own && (route == "/auth/logout" || route.starts_with("/me/sessions"));
        let token = if signs_out {
            &visitor(&h).await.1
        } else {
            &token
        };
        let mine = if class == "narrowed" { id } else { 1 };
        let uri = operation.uri("id", &mine.to_string());
        let body = operation.json_body().map(example);
        let r = h.send(method.clone(), &uri, Some(token), body, &[]).await;
        let problem = match class {
            "hidden" => wrong(&r, StatusCode::FORBIDDEN, "demo_hidden"),
            "left out" => wrong(&r, StatusCode::FORBIDDEN, "forbidden"),
            "refused" => wrong(&r, StatusCode::FORBIDDEN, "demo_read_only"),
            _ => [StatusCode::UNAUTHORIZED, StatusCode::FORBIDDEN]
                .contains(&r.status)
                .then(|| format!("{}: {}", r.status, r.text())),
        };
        if let Some(problem) = problem {
            problems.push(format!("{name} ({class}): {problem}"));
        }
        if is_read {
            // The router answers HEAD with the GET handler.
            let head = h.send(Method::HEAD, &uri, Some(token), None, &[]).await;
            if head.status != r.status {
                problems.push(format!("HEAD {route}: {}, not {}", head.status, r.status));
            }
        }
    }
    let reads = [&OWN_READS[..], &VIEWS, &LEFT_OUT, &NARROWED, HIDDEN_READS].concat();
    let reads = reads.into_iter().map(|route| (Method::GET, route));
    for (method, route) in reads.chain(OWN_WRITES.iter().cloned()) {
        if !found.contains(&(method.to_string(), route)) {
            problems.push(format!("{method} {route}: listed, but no such route"));
        }
    }
    assert!(problems.is_empty(), "{}", problems.join("\n"));
}

/// On a demo a title is missing because the owner took the film away. The admin is told, and a
/// visitor is told everything but that.
#[tokio::test]
async fn a_visitor_is_not_told_about_missing_titles() {
    let (h, admin) = a_demo().await;
    let (_, token) = visitor(&h).await;
    let films = h.media.path();
    for name in ["Alien (1979).mkv", "Brazil (1985).mkv"] {
        std::fs::write(films.join(name), b"x").unwrap();
    }
    let add = async |name: &str, folder: &str| {
        let folder = [folder.to_owned()];
        libraries::create(&h.state.db, name, LibraryKind::Movies, &folder)
            .await
            .unwrap()
    };
    add("Away", "/definitely/not/here").await;
    let library = add("Films", films.to_str().unwrap()).await;
    h.state.library.scan(library, false).await.unwrap();
    std::fs::remove_file(films.join("Alien (1979).mkv")).unwrap();
    h.state.library.scan(library, false).await.unwrap();

    // What the index finds out meanwhile about the files is left out.
    let codes = async |token: &str| -> Vec<String> {
        let problems = h.get("/api/v1/system/problems", Some(token)).await;
        let problems = problems.json_ok();
        let codes = problems.as_array().unwrap().iter();
        let codes = codes.map(|p| p["code"].as_str().unwrap().to_owned());
        codes.filter(|code| code.starts_with("library_")).collect()
    };
    let (missing, away) = ("library_titles_missing", "library_folder_missing");
    assert_eq!(codes(&admin).await, [away, missing]);
    assert_eq!(codes(&token).await, [away]);
}

/// Everything on the list of a visitor's own changes works for them, on what is theirs: a
/// route missing from it, or one that asks for more than a visitor has, fails here.
#[tokio::test]
async fn a_visitor_changes_what_is_their_own() {
    let (h, _) = a_demo().await;
    let (library, film) = movie(&h, "Heat").await;
    let (.., [episode, ..]) = series(&h, "Firefly").await;
    let (_, token) = visitor(&h).await;
    h.state.playbacks.set_policy(PlaybackPolicy {
        history_min_seconds: 0,
        ..PlaybackPolicy::default()
    });
    let mut left: Vec<(Method, &str)> = OWN_WRITES.to_vec();
    // Sends one, with `ids` for the parameters of its route, and returns the answer.
    let mut change = async |method: Method, route: &'static str, ids: &[&Value], body: Value| {
        let mut uri = format!("/api/v1{route}");
        for id in ids {
            let (from, to) = (uri.find('{').unwrap(), uri.find('}').unwrap());
            let id = id.as_str().map_or_else(|| id.to_string(), str::to_owned);
            uri.replace_range(from..=to, &id);
        }
        let body = (!body.is_null()).then_some(body);
        let r = h.send(method.clone(), &uri, Some(&token), body, &[]).await;
        assert!(r.status.is_success(), "{method} {uri}: {}", r.text());
        left.retain(|own| *own != (method.clone(), route));
        serde_json::from_slice::<Value>(&r.body).unwrap_or_default()
    };
    let get = async |uri: &str| {
        h.get(&format!("/api/v1{uri}"), Some(&token))
            .await
            .json_ok()
    };
    let (post, put) = (Method::POST, Method::PUT);
    let (patch, delete) = (Method::PATCH, Method::DELETE);
    let film = json!(film);
    let none = Value::Null;

    for ends in [false, true] {
        let playing = change(post.clone(), "/items/{id}/playback", &[&film], direct()).await;
        let session = &playing["sessionId"];
        let at = json!({"positionMs": 60_000, "sessionId": session});
        change(post.clone(), "/items/{id}/progress", &[&film], at).await;
        let route = "/playback/{session}";
        change(delete.clone(), route, &[session], none.clone()).await;
        h.state.playbacks.flush().await;
        let entry = get("/me/history").await["entries"][0]["id"].clone();
        if ends {
            change(delete.clone(), "/me/history", &[], none.clone()).await;
        } else {
            let route = "/me/history/{entry}";
            change(delete.clone(), route, &[&entry], none.clone()).await;
        }
        assert_eq!(get("/me/history").await["entries"], json!([]));
    }
    let played = "/items/{id}/played";
    change(post.clone(), played, &[&film], none.clone()).await;
    change(delete.clone(), played, &[&film], none.clone()).await;
    let several = json!({"ids": [film], "played": true});
    change(post.clone(), "/items/bulk/played", &[], several).await;
    let tracks = json!({"audio": null, "subtitle": null});
    let route = "/items/{id}/track-preferences";
    change(put.clone(), route, &[&json!(episode)], tracks).await;

    let list = change(post.clone(), "/playlists", &[], json!({"name": "Mine"})).await;
    let list = &list["id"];
    let named = json!({"name": "Still mine"});
    change(patch.clone(), "/playlists/{id}", &[list], named).await;
    let films = json!({"itemIds": [film]});
    change(post.clone(), "/playlists/{id}/items", &[list], films).await;
    let route = "/playlists/{id}/items/{item}/move";
    change(post.clone(), route, &[list, &film], json!({"before": null})).await;
    let route = "/playlists/{id}/items/{item}";
    change(delete.clone(), route, &[list, &film], none.clone()).await;
    change(delete.clone(), "/playlists/{id}", &[list], none.clone()).await;

    let view = json!({"name": "Long ones", "libraryId": library, "query": {}});
    let made = change(post.clone(), "/me/views", &[], view.clone()).await;
    change(put, "/me/views/{id}", &[&made["id"]], view).await;
    let route = "/me/views/{id}";
    change(delete.clone(), route, &[&made["id"]], none.clone()).await;
    let compact = json!({"density": "compact"});
    change(patch, "/me/preferences", &[], compact).await;

    // Two more devices, which the visitor lets in with their codes and signs out again.
    for route in ["/me/sessions/{id}", "/me/sessions"] {
        let tv = json!({"deviceName": "TV", "client": "tv"});
        let tv = h.post("/api/v1/auth/quick-connect", None, tv).await;
        let tv = tv.json_ok();
        let code = json!({"code": tv["code"]});
        change(post.clone(), "/me/quick-connect", &[], code).await;
        let secret = json!({"secret": tv["secret"]});
        let poll = "/api/v1/auth/quick-connect/poll";
        let tv = h.post(poll, None, secret).await.json_ok()["token"].clone();
        let tv = tv.as_str();
        let me = h.get("/api/v1/auth/me", tv).await.json_ok();
        assert_eq!(me["visitor"], true, "{me}");
        let devices = get("/me/sessions").await;
        let devices = devices.as_array().unwrap();
        assert_eq!(devices.len(), 2, "{devices:?}");
        let other = devices.iter().find(|d| d["current"] == false).unwrap();
        let ids = [&other["id"]];
        let ids = if route.contains('{') { &ids[..] } else { &[] };
        change(delete.clone(), route, ids, none.clone()).await;
        assert!(is_refused(&h.get("/api/v1/auth/me", tv).await), "{route}");
    }
    change(post, "/auth/logout", &[], none).await;
    assert!(is_refused(&h.get("/api/v1/auth/me", Some(&token)).await));
    assert_eq!(left, [], "a change no visitor tried");
}

/// Nobody can make a demo account theirs to keep, or anyone else's to see.
#[tokio::test]
async fn a_visitors_own_profile_is_fixed() {
    let (h, _) = a_demo().await;
    let (_, token) = visitor(&h).await;
    let before = h.get("/api/v1/auth/me", Some(&token)).await.json_ok();
    let new_password = json!({"currentPassword": "!", "newPassword": "a good password 1"});
    for (method, uri, body) in [
        (Method::PATCH, "/me", json!({"displayName": "The owner"})),
        (Method::PUT, "/me/avatar", json!({})),
        (Method::DELETE, "/me/avatar", json!({})),
        (Method::PUT, "/auth/password", new_password),
        (Method::POST, "/me/totp", json!({"password": "!"})),
        (Method::POST, "/me/passkeys/start", json!({"password": "!"})),
    ] {
        let uri = format!("/api/v1{uri}");
        let r = h.send(method.clone(), &uri, Some(&token), Some(body), &[]);
        let problem = wrong(&r.await, StatusCode::FORBIDDEN, "demo_read_only");
        assert_eq!(problem, None, "{method} {uri}");
    }
    let after = h.get("/api/v1/auth/me", Some(&token)).await.json_ok();
    assert_eq!(after, before);
}

/// The live feed has the server log in it for those who ask and may: no visitor may.
#[tokio::test]
async fn a_visitors_live_feed_never_has_the_log() {
    let (h, _) = a_demo().await;
    let (_, token) = visitor(&h).await;
    for query in ["logs=true", "lo%67s=tru%65"] {
        let uri = format!("/api/v1/events?{query}");
        // A feed that opens doesn't end, so its body isn't waited for.
        let request = Request::builder()
            .uri(&uri)
            .header(header::AUTHORIZATION, format!("Bearer {token}"))
            .body(Body::empty())
            .unwrap();
        let answer = h.app.clone().oneshot(request).await.unwrap();
        assert_eq!(answer.status(), StatusCode::FORBIDDEN, "{uri}");
        let r = h.get(&uri, Some(&token)).await;
        let problem = wrong(&r, StatusCode::FORBIDDEN, "demo_hidden");
        assert_eq!(problem, None, "{uri}");
    }
    drop(open_events(&h, &token, "?logs=false").await);
}

/// The settings section `server.demo` is in, as the server binary has it.
#[derive(Debug, Default, Serialize, Deserialize, schemars::JsonSchema)]
#[serde(default, deny_unknown_fields)]
struct Server {
    /// Demo mode
    demo: bool,
}

impl SettingsSection for Server {
    const KEY: &'static str = "server";
    const TITLE: &'static str = "Server";
    const AREA: SettingsArea = SettingsArea::Server;
}

fn policy(settings: &Settings) -> Result<AccountPolicy, String> {
    Ok(AccountPolicy {
        demo: settings.get::<Server>().demo,
        ..AccountPolicy::default()
    })
}

/// Saving the setting is all it takes: from then on nobody enters, and whoever is in is
/// signed out of everything they hold, a player's stream token and an open feed too.
#[tokio::test]
async fn switching_the_demo_off_refuses_every_visitor_at_once() {
    let mut registry = SettingsRegistry::new();
    registry.register::<Server>();
    let h = Harness::builder().settings(registry).build().await;
    let h = with_live_accounts(h, policy);
    let admin = h.admin().await;
    let save = async |on: bool| {
        let values = json!({"demo": on});
        let r = h.put("/api/v1/settings/server", Some(&admin), values).await;
        assert_eq!(r.status, StatusCode::OK, "{}", r.text());
    };
    let (_, film) = movie(&h, "Heat").await;
    with_files(&h, film, b"0123456789").await;
    save(true).await;
    let (_, token) = visitor(&h).await;
    let mut play = direct();
    play["streamToken"] = true.into();
    let uri = format!("/api/v1/items/{film}/playback");
    let info = h.post(&uri, Some(&token), play).await.json_ok();
    let (url, st) = (&info["url"], &info["streamToken"]);
    let stream = format!("{}&st={}", url.as_str().unwrap(), st.as_str().unwrap());
    let cookie = format!("truckbed_session={token}");
    let as_visitor = async |uri: &str| {
        let extra = [("cookie", cookie.as_str())];
        h.send(Method::GET, uri, None, None, &extra).await
    };
    assert_eq!(as_visitor("/api/v1/auth/me").await.status, StatusCode::OK);
    assert_eq!(h.get(&stream, None).await.text(), "0123456789");
    let mut feed = open_events(&h, &token, "").await;

    save(false).await;
    assert!(is_refused(&as_visitor("/api/v1/auth/me").await), "a cookie");
    assert!(is_refused(&h.get(&stream, None).await), "a stream token");
    let r = ask(&h, "203.0.113.9").await;
    assert_eq!(wrong(&r, StatusCode::FORBIDDEN, "demo_off"), None);
    let options = h.get("/api/v1/auth/options", None).await.json_ok();
    assert_eq!(options["demo"], false);
    let r = h.get("/api/v1/auth/me", Some(&admin)).await;
    assert_eq!(r.status, StatusCode::OK, "the admin stays");
    let ends = async { while feed.frame().await.is_some() {} };
    let within = Duration::from_secs(10);
    let ended = tokio::time::timeout(within, ends).await;
    ended.expect("the open feed ends when its sign-in is next looked at");

    // The account is still there until its 24 hours are over.
    save(true).await;
    assert_eq!(as_visitor("/api/v1/auth/me").await.status, StatusCode::OK);
}

/// 401 `unauthorized`, as for a sign-in nobody has.
fn is_refused(r: &Resp) -> bool {
    wrong(r, StatusCode::UNAUTHORIZED, "unauthorized").is_none()
}

/// What a visitor's request has in it that nobody else may be shown.
const DEVICE: &str = "first-visitors-laptop";
const CLIENT: &str = "first-visitors-client";
const ADDRESS: &str = "198.51.100.77";
const LIST: &str = "first-visitors-list";
/// The admin's address, and one an invite went to.
const EMAILS: [&str; 2] = ["owner@example.org", "friend@example.org"];

/// Enters as the visitor who does things: a playback that is in their history and one that is
/// running, and a playlist. Returns their id, their username, their token and the session.
async fn busy_visitor(h: &Harness, film: i64) -> (i64, String, String, String) {
    let device = json!({"deviceName": DEVICE, "client": CLIENT});
    let body = h.post(ENTER, None, device).await.json_ok();
    let id = body["user"]["id"].as_i64().unwrap();
    let username = body["user"]["username"].as_str().unwrap().to_owned();
    let token = body["token"].as_str().unwrap().to_owned();
    h.state.playbacks.set_policy(PlaybackPolicy {
        history_min_seconds: 0,
        ..PlaybackPolicy::default()
    });
    let from = [("x-forwarded-for", ADDRESS)];
    let mut session = String::new();
    for ends in [true, false] {
        let uri = format!("/api/v1/items/{film}/playback");
        let r = h
            .send(Method::POST, &uri, Some(&token), Some(direct()), &from)
            .await;
        session = r.json_ok()["sessionId"].as_str().unwrap().to_owned();
        if ends {
            let uri = format!("/api/v1/playback/{session}");
            let r = h.delete(&uri, Some(&token)).await;
            assert_eq!(r.status, StatusCode::NO_CONTENT, "{}", r.text());
        }
    }
    h.state.playbacks.flush().await;
    let list = json!({"name": LIST});
    let r = h.post("/api/v1/playlists", Some(&token), list).await;
    let list = r.json_at(StatusCode::CREATED)["id"].clone();
    let uri = format!("/api/v1/playlists/{list}/items");
    let r = h.post(&uri, Some(&token), json!({"itemIds": [film]})).await;
    assert!(r.status.is_success(), "{}", r.text());
    let history = h.get("/api/v1/me/history", Some(&token)).await.json_ok();
    assert_eq!(history["entries"][0]["address"], ADDRESS, "{history}");
    (id, username, token, session)
}

/// The ids in a list of accounts, sorted.
fn ids(list: &Value, field: &str) -> Vec<i64> {
    let list = list.as_array().unwrap();
    let mut ids: Vec<i64> = list.iter().map(|u| u[field].as_i64().unwrap()).collect();
    ids.sort_unstable();
    ids
}

/// Two visitors share nothing, and no address of anyone's reaches either: whatever the
/// visitors' role holds.
#[tokio::test]
async fn a_visitor_sees_nothing_of_another() {
    let (h, admin) = a_demo().await;
    let (_, film) = movie(&h, "Heat").await;
    confirmed_address(&h, 1, EMAILS[0]).await;
    let (first, username, _, session) = busy_visitor(&h, film).await;
    let (second, token) = visitor(&h).await;
    let member = json!({"username": "sam", "password": "a good password 1"});
    let member = h.post("/api/v1/users", Some(&admin), member).await;
    let member = member.json_at(StatusCode::CREATED)["id"].as_i64().unwrap();
    // The member signs in with an authenticator app and a passkey.
    let db = &h.state.db;
    assert!(accounts::begin_totp(db, member, b"secret").await.unwrap());
    assert!(accounts::enable_totp(db, member, &[]).await.unwrap());
    sqlx::query(
        "INSERT INTO passkeys (user_id, credential_id, rp_id, name, credential, created_at)
         VALUES (?, x'01', 'localhost', 'Key', '{}', 0)",
    )
    .bind(member)
    .execute(db.pool())
    .await
    .unwrap();
    let invite = json!({"note": "for a friend"});
    let invite = h.post("/api/v1/invites", Some(&admin), invite).await;
    invite.json_at(StatusCode::CREATED);
    sqlx::query("UPDATE invites SET email = ?")
        .bind(EMAILS[1])
        .execute(h.state.db.pool())
        .await
        .unwrap();
    let get = async |uri: &str| h.get(&format!("/api/v1{uri}"), Some(&token)).await;

    let role_id = h.get("/api/v1/auth/me", Some(&token)).await.json_ok()["roleId"].clone();
    for everything in [false, true] {
        if everything {
            let all = json!({
                "permissions": ["manage_users", "manage_libraries", "manage_plugins"],
                "settingsAreas": SettingsArea::ALL,
            });
            let uri = format!("/api/v1/roles/{role_id}");
            h.patch(&uri, Some(&admin), all).await.json_ok();
        }
        assert_eq!(get("/playback").await.json_ok(), json!([]));
        assert_eq!(get("/invites").await.json_ok(), json!([]));
        let accounts = get("/users").await.json_ok();
        assert_eq!(ids(&accounts, "id"), [1, second, member]);
        for account in accounts.as_array().unwrap() {
            assert_eq!(account["email"], Value::Null, "{account}");
            assert_eq!(account["emailVerified"], false, "{account}");
            assert_eq!(account["totpEnabled"], false, "{account}");
            assert_eq!(account["passkeys"], 0, "{account}");
        }
        let totals = get("/statistics/users").await.json_ok();
        assert_eq!(ids(&totals["users"], "userId"), [1, second, member]);
        let played = get("/statistics/most-played").await.json_ok();
        assert_eq!(played["movies"][0]["title"], "Heat", "{played}");
        let roles = get("/roles").await.json_ok();
        assert_eq!(roles.as_array().unwrap().len(), 3, "{roles}");

        for part in ["sessions", "history", "statistics"] {
            get(&format!("/users/{second}/{part}")).await.json_ok();
            // One nobody has is answered the same: it doesn't tell which visitors there are.
            for id in [first, member, 1, 999] {
                let r = get(&format!("/users/{id}/{part}")).await;
                let problem = wrong(&r, StatusCode::FORBIDDEN, "demo_hidden");
                assert_eq!(problem, None, "{part} of {id}");
            }
        }

        // The same for every read there is, asked for what is the first visitor's.
        for operation in OPERATIONS.iter() {
            let name = operation.name();
            if operation.method != Method::GET || operation.path == "/api/v1/events" {
                continue;
            }
            let uri = operation.path.replace("{id}", &first.to_string());
            let uri = operation.fill(&uri.replace("{session}", &session));
            let text = h.get(&uri, Some(&token)).await.text();
            for secret in [DEVICE, CLIENT, ADDRESS, LIST, &username]
                .iter()
                .chain(&EMAILS)
            {
                assert!(!text.contains(secret), "{name} has {secret}: {text}");
            }
        }
    }

    // The admin sees all of it, as before.
    let accounts = h.get("/api/v1/users", Some(&admin)).await.json_ok();
    assert_eq!(ids(&accounts, "id"), [1, first, second, member]);
    assert_eq!(accounts[0]["email"], EMAILS[0], "{accounts}");
    let accounts = accounts.as_array().unwrap();
    let sam = accounts.iter().find(|a| a["id"] == member).unwrap();
    let signs_in = (&sam["totpEnabled"], &sam["passkeys"]);
    assert_eq!(signs_in, (&json!(true), &json!(1)), "{sam}");
    let playing = h.get("/api/v1/playback", Some(&admin)).await.json_ok();
    assert_eq!(playing[0]["address"], ADDRESS, "{playing}");
}

/// A visitor's live feed has their own playbacks in it and nobody else's, neither as a list nor
/// as events, whatever their role holds.
#[tokio::test]
async fn a_visitors_live_feed_is_about_them() {
    let (h, admin) = a_demo().await;
    let (_, film) = movie(&h, "Heat").await;
    let (second, token) = visitor(&h).await;
    let role_id = h.get("/api/v1/auth/me", Some(&token)).await.json_ok()["roleId"].clone();
    for everything in [false, true] {
        if everything {
            let all = json!({"permissions": ["manage_users"], "settingsAreas": ["logs"]});
            let uri = format!("/api/v1/roles/{role_id}");
            h.patch(&uri, Some(&admin), all).await.json_ok();
        }
        let mut feed = open_events(&h, &token, "").await;
        let (first, ..) = busy_visitor(&h, film).await;
        start(&h, &admin, film, None).await;
        let own = start(&h, &token, film, None).await;
        let listed = |seen: &[(String, Value)]| {
            let lists = seen.iter().filter(|(kind, _)| kind == "sessions");
            lists.map(|(_, list)| list.clone()).collect::<Vec<_>>()
        };
        let has_own = |list: &Value| list.as_array().unwrap().iter().any(|s| s["id"] == own);
        let seen = read_until(&mut feed, |seen| listed(seen).iter().any(has_own)).await;
        for (kind, data) in &seen {
            let text = data.to_string();
            for secret in [DEVICE, CLIENT, ADDRESS] {
                assert!(!text.contains(secret), "{kind} has {secret}: {text}");
            }
            if let Some(about) = data.get("userId") {
                assert_eq!(about, second, "{kind}: {text}");
            }
        }
        for list in listed(&seen) {
            for playback in list.as_array().unwrap() {
                assert_eq!(playback["userId"], second, "{list}; {first} plays too");
            }
        }
        for playback in h.state.playbacks.list() {
            h.state.playbacks.end(&playback.id);
        }
    }
}

/// SQLite gives the highest account id out again once that account is gone, and the same goes
/// for sign-ins: a feed left open doesn't carry on as the next visitor's.
#[tokio::test]
async fn a_feed_ends_with_its_account_when_the_next_one_gets_its_id() {
    let (h, _) = a_demo().await;
    let (first, token) = visitor(&h).await;
    sqlx::query("UPDATE users SET created_at = 1 WHERE id = ?")
        .bind(first)
        .execute(h.state.db.pool())
        .await
        .unwrap();
    let mut feed = open_events(&h, &token, "").await;
    // A new feed looks at its sign-in once more, in its first few turns. Past them, only an
    // event about the account makes it look before five seconds are over.
    for _ in 0..20 {
        h.state.bus.publish(Event::AppearanceChanged);
        while !next_frame(&mut feed)
            .await
            .unwrap()
            .contains("appearance_changed")
        {}
    }
    assert!(users::delete(&h.state.db, first).await.unwrap());
    let (second, _) = visitor(&h).await;
    assert_eq!(second, first, "the case this test is about");
    let deleted = Event::UserDeleted { user_id: first };
    h.state.bus.publish(deleted);
    let theirs = Event::WatchHistoryCleared { user_id: second };
    h.state.bus.publish(theirs);
    while let Some(message) = next_frame(&mut feed).await {
        assert!(!message.contains("watch_history_cleared"), "{message}");
    }
}

/// Room for three, and the places of those idle for a minute.
const THREE: Limits = Limits {
    visitors: 3,
    replace_after: Duration::from_secs(60),
    keep_for: Duration::from_secs(3600),
};

/// Makes an account last active this long ago.
async fn idle_for(h: &Harness, id: i64, idle: Duration) {
    sqlx::query("UPDATE users SET last_active_at = ? WHERE id = ?")
        .bind(now_ms() - idle.as_millis() as i64)
        .bind(id)
        .execute(h.state.db.pool())
        .await
        .unwrap();
}

/// The ids of the visitors there are.
async fn visitors(h: &Harness) -> Vec<i64> {
    let all = users::list(&h.state.db).await.unwrap();
    let mut ids: Vec<i64> = all.iter().filter(|u| u.visitor).map(|u| u.id).collect();
    ids.sort_unstable();
    ids
}

/// Whether [`demo::enter`] found every place taken.
fn is_full(answer: Result<User, truckbed_api::ApiError>) -> bool {
    match answer {
        Ok(_) => false,
        Err(e) => {
            assert_eq!(e.code(), "demo_full");
            let status = e.into_response().status();
            assert_eq!(status, StatusCode::SERVICE_UNAVAILABLE);
            true
        }
    }
}

#[tokio::test]
async fn one_more_than_fit_takes_the_place_of_the_visitor_idle_longest() {
    let (h, _) = a_demo().await;
    let mut ids = Vec::new();
    for _ in 0..3 {
        ids.push(demo::enter(&h.state, &THREE).await.unwrap().id);
    }
    assert!(is_full(demo::enter(&h.state, &THREE).await), "all active");
    idle_for(&h, ids[1], Duration::from_secs(50)).await;
    assert!(is_full(demo::enter(&h.state, &THREE).await), "50 s idle");
    assert_eq!(visitors(&h).await, ids);

    idle_for(&h, ids[0], Duration::from_secs(70)).await;
    idle_for(&h, ids[1], Duration::from_secs(90)).await;
    // Only visitors make room, however long the admin was away.
    idle_for(&h, 1, Duration::from_secs(9000)).await;
    let mut bus = h.state.bus.subscribe();
    let fourth = demo::enter(&h.state, &THREE).await.unwrap().id;
    assert_eq!(visitors(&h).await, [ids[0], ids[2], fourth]);
    assert!(users::get(&h.state.db, 1).await.unwrap().is_some());
    // Whoever still shows that account's pages hears that it is gone.
    let gone = Event::UserDeleted { user_id: ids[1] };
    assert_eq!(drain(&mut bus), [gone]);

    // One of never any activity counts from when it was made.
    sqlx::query("UPDATE users SET last_active_at = NULL, created_at = ? WHERE id = ?")
        .bind(now_ms() - 80_000)
        .bind(ids[2])
        .execute(h.state.db.pool())
        .await
        .unwrap();
    let fifth = demo::enter(&h.state, &THREE).await.unwrap().id;
    assert_eq!(visitors(&h).await, [ids[0], fourth, fifth]);
}

/// A visitor who goes away while the server makes room for them: the one whose place it was
/// ends whole all the same.
#[tokio::test]
async fn a_replaced_visitor_ends_whole_when_the_new_one_goes_away() {
    let (h, _) = a_demo().await;
    let (_, film) = movie(&h, "Film").await;
    let (first, token) = visitor(&h).await;
    start(&h, &token, film, None).await;
    idle_for(&h, first, Duration::from_secs(70)).await;
    let mut bus = h.state.bus.subscribe();
    let one = Limits {
        visitors: 1,
        ..THREE
    };
    let enter = async {
        let entered = demo::enter(&h.state, &one).await;
        panic!("it answered: {}", entered.is_ok())
    };
    hang_up_after(&h, "DELETE ON users", enter).await;
    heard(&mut bus, &Event::UserDeleted { user_id: first }).await;
    assert!(h.state.playbacks.list().is_empty());
}

/// Entries at the same moment: exactly as many as there is room for. A count followed by an
/// insert would let all of them in.
#[tokio::test]
async fn simultaneous_entries_never_go_over_the_cap() {
    let (h, _) = a_demo().await;
    let first = demo::enter(&h.state, &THREE).await.unwrap().id;
    let entries = (0..20).map(|_| demo::enter(&h.state, &THREE));
    let full = together(&h, entries).await.into_iter().map(is_full);
    let full = full.filter(|full| *full).count();
    let now = visitors(&h).await;
    assert_eq!((now.len(), full), (3, 18), "visitors, and refusals");

    // With one place to give up, one more gets in.
    idle_for(&h, first, Duration::from_secs(90)).await;
    let entries = (0..20).map(|_| demo::enter(&h.state, &THREE));
    let full = together(&h, entries).await.into_iter().map(is_full);
    let full = full.filter(|full| *full).count();
    let after = visitors(&h).await;
    assert_eq!((after.len(), full), (3, 19), "visitors, and refusals");
    assert!(!after.contains(&first));
    let role = users::get(&h.state.db, now[1]).await.unwrap().unwrap();
    assert_eq!(role.role_name, "Demo visitor", "one role for all of them");
}

/// The route's own numbers: 500 visitors, and a place after 15 minutes.
#[tokio::test]
async fn a_full_demo_says_so_and_when_to_try_again() {
    let (h, _) = a_demo().await;
    let (first, _) = visitor(&h).await;
    sqlx::query(
        "WITH RECURSIVE n(x) AS (SELECT 2 UNION ALL SELECT x + 1 FROM n WHERE x < 500)
         INSERT INTO users (username, display_name, password_hash, role_id, visitor,
             created_at, updated_at)
         SELECT 'v' || x, 'Visitor', '!', role_id, 1, created_at, updated_at
         FROM n JOIN users u ON u.id = ?",
    )
    .bind(first)
    .execute(h.state.db.pool())
    .await
    .unwrap();
    assert_eq!(visitors(&h).await.len(), 500);
    idle_for(&h, first, Duration::from_secs(14 * 60)).await;
    let r = ask(&h, "198.51.100.1").await;
    let status = StatusCode::SERVICE_UNAVAILABLE;
    assert_eq!(wrong(&r, status, "demo_full"), None);
    assert_eq!(r.headers[header::RETRY_AFTER], "60");
    idle_for(&h, first, Duration::from_secs(16 * 60)).await;
    ask(&h, "198.51.100.1").await.json_ok();
    let now = visitors(&h).await;
    assert_eq!((now.len(), now.contains(&first)), (500, false));
}

/// How many rows each table has that belong to this account.
async fn rows_of(h: &Harness, user: i64) -> BTreeMap<String, i64> {
    let db = h.state.db.pool();
    let references: Vec<(String, String)> = sqlx::query_as(
        "SELECT t.name, f.\"from\" FROM sqlite_master t, pragma_foreign_key_list(t.name) f
         WHERE t.type = 'table' AND f.\"table\" = 'users' AND f.on_delete = 'CASCADE'",
    )
    .fetch_all(db)
    .await
    .unwrap();
    let mut rows = BTreeMap::new();
    for (table, column) in references {
        let count = format!("SELECT COUNT(*) FROM {table} WHERE {column} = ?");
        let count: i64 = sqlx::query_scalar(sqlx::AssertSqlSafe(count))
            .bind(user)
            .fetch_one(db)
            .await
            .unwrap();
        if count > 0 {
            rows.insert(table, count);
        }
    }
    rows
}

/// One round of the hourly cleanup.
#[tokio::test]
async fn an_idle_visitor_goes_with_everything_they_own() {
    let (h, admin) = a_demo().await;
    let (_, film) = movie(&h, "Heat").await;
    let limits = Limits::default();
    let (idle, _, token, session) = busy_visitor(&h, film).await;
    let at = json!({"positionMs": 600_000, "sessionId": session});
    let uri = format!("/api/v1/items/{film}/progress");
    h.post(&uri, Some(&token), at).await.json_ok();
    let compact = json!({"density": "compact"});
    let uri = "/api/v1/me/preferences";
    h.patch(uri, Some(&token), compact).await.json_ok();
    let (active, _) = visitor(&h).await;
    let (member, _) = user(&h, &admin, "sam", json!({})).await;
    let owned = rows_of(&h, idle).await;
    for table in [
        "sessions",
        "user_item_data",
        "watch_history",
        "playlists",
        "user_preferences",
    ] {
        assert!(owned.contains_key(table), "{table}: {owned:?}");
    }
    let kept = (rows_of(&h, active).await, rows_of(&h, member).await);

    let day = Duration::from_secs(24 * 3600);
    let minute = Duration::from_secs(60);
    idle_for(&h, idle, day - minute).await;
    idle_for(&h, active, day - minute).await;
    idle_for(&h, member, day * 400).await;
    idle_for(&h, 1, day * 400).await;
    let mut feed = open_events(&h, &admin, "").await;
    let mut bus = h.state.bus.subscribe();
    demo::clean_up(&h.state, &limits).await.unwrap();
    assert_eq!(visitors(&h).await, [idle, active], "a minute is left");
    assert_eq!(drain(&mut bus), []);

    idle_for(&h, idle, day + minute).await;
    demo::clean_up(&h.state, &limits).await.unwrap();
    assert_eq!(visitors(&h).await, [active]);
    assert_eq!(rows_of(&h, idle).await, BTreeMap::new());
    let now = (rows_of(&h, active).await, rows_of(&h, member).await);
    assert_eq!(now, kept, "the others keep what is theirs");
    for account in [1, member] {
        let still = users::get(&h.state.db, account).await.unwrap();
        assert!(still.is_some(), "{account}, away for longer, is no visitor");
    }

    // What they played has ended, and whoever shows the account hears that it is gone.
    assert!(!h.state.playbacks.contains(&session));
    let heard = drain(&mut bus);
    let gone = Event::UserDeleted { user_id: idle };
    let stopped =
        |e: &Event| matches!(e, Event::PlaybackStopped { user_id, .. } if *user_id == idle);
    assert_eq!(heard.len(), 2, "{heard:?}");
    assert!(stopped(&heard[0]) && heard[1] == gone, "{heard:?}");
    let is_gone = |(_, data): &(String, Value)| data["type"] == "user_deleted";
    read_until(&mut feed, |seen| seen.iter().any(is_gone)).await;
    let r = h.get("/api/v1/auth/me", Some(&token)).await;
    assert!(is_refused(&r), "{}", r.text());
    demo::clean_up(&h.state, &limits).await.unwrap();
    assert_eq!(drain(&mut bus), []);
}
