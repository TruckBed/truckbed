//! A client that goes away in the middle of its request: the server drops the handler at the
//! wait it is at, and a change made in more than one step is made whole all the same.

use std::time::Duration;

use serde_json::json;
use truckbed_core::events::Event;
use truckbed_events::Receiver;

use crate::accounts::{self, harness, link_token, next_mails};
use crate::common::{Harness, PASSWORD, hang_up_after, user, wait_for};
use crate::notifications::drain;
use crate::revocation::{is_unauthorized, token_url};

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
