//! Demo visitors (`server.demo`): entering without an account, how many there may be, what a
//! visitor may read and change, and how they go.

use std::time::Duration;

use axum::http::{Method, StatusCode, header};
use axum::response::IntoResponse;
use serde_json::{Value, json};
use truckbed_api::accounts::{AccountPolicy, MfaRequirement};
use truckbed_api::demo::{self, Limits};
use truckbed_core::events::Event;
use truckbed_db::users::{self, User};
use truckbed_db::{now_ms, sqlx};

use crate::caps::together;
use crate::common::{ADMIN_PASSWORD, Harness, Resp};
use crate::contract::wrong;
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
