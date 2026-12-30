//! Demo visitors (docs/decisions.md, "Demo visitors"): while `server.demo` is on, anyone may
//! enter without an account. A visitor is an account like any other, made on the spot and
//! deleted once it has been idle: what makes it one is `User::visitor`.

use std::time::Duration;

use axum::extract::MatchedPath;
use axum::http::request::Parts;
use axum::http::{HeaderValue, Method, StatusCode, header};
use rand::RngExt;
use truckbed_core::events::Event;
use truckbed_db::users::{self, NewVisitor, User};

use crate::dto::Problem;
use crate::error::{ApiError, ApiResult};
use crate::routes::to_its_end;
use crate::state::AppState;

/// What a visitor may change, as method and route below `/api/v1`: only what is their own.
/// Anything else that isn't a read is refused, a route nobody put here included.
pub const OWN_WRITES: &[(Method, &str)] = &[
    (Method::POST, "/auth/logout"),
    (Method::POST, "/items/bulk/played"),
    (Method::POST, "/items/{id}/playback"),
    (Method::POST, "/items/{id}/played"),
    (Method::DELETE, "/items/{id}/played"),
    (Method::POST, "/items/{id}/progress"),
    (Method::PUT, "/items/{id}/track-preferences"),
    (Method::DELETE, "/me/history"),
    (Method::DELETE, "/me/history/{entry}"),
    (Method::PATCH, "/me/preferences"),
    (Method::POST, "/me/quick-connect"),
    (Method::DELETE, "/me/sessions"),
    (Method::DELETE, "/me/sessions/{id}"),
    (Method::POST, "/me/views"),
    (Method::PUT, "/me/views/{id}"),
    (Method::DELETE, "/me/views/{id}"),
    (Method::DELETE, "/playback/{session}"),
    (Method::POST, "/playlists"),
    (Method::PATCH, "/playlists/{id}"),
    (Method::DELETE, "/playlists/{id}"),
    (Method::POST, "/playlists/{id}/items"),
    (Method::DELETE, "/playlists/{id}/items/{item}"),
    (Method::POST, "/playlists/{id}/items/{item}/move"),
];

/// What no visitor may read, whatever their role holds, as routes below `/api/v1`: the search
/// for a title's match (it asks the metadata provider, with the visitor's words), what a plugin
/// answers for itself, the folders of the machine and the server log. The log lines of the live
/// feed (`GET /events?logs=true`) are refused by its handler, which reads the query.
pub const HIDDEN_READS: &[&str] = &[
    "/items/{id}/match/candidates",
    "/plugins/{id}/http/{path}",
    "/system/directories",
    "/system/logs",
];

/// The problems of the server no visitor is told about, by their codes: on a demo a title is
/// missing because the owner took the film away, and no visitor can act on it.
const UNTOLD_PROBLEMS: &[&str] = &["library_titles_missing"];

/// Whether an account that may read the server's problems is told about this one.
pub(crate) fn is_told(user: &User, problem: &Problem) -> bool {
    !(user.visitor && UNTOLD_PROBLEMS.contains(&problem.code.as_str()))
}

/// The gate every signed-in request goes through: what a demo visitor may ask for at all. The
/// routes' own checks come after it, by the visitor's role. Other accounts pass.
pub(crate) fn admit(state: &AppState, user: &User, parts: &Parts) -> ApiResult<()> {
    if !user.visitor {
        return Ok(());
    }
    if !state.accounts.policy().demo {
        return Err(ApiError::unauthorized());
    }
    // The contract has no wildcards: it calls a plugin's `{*path}` `{path}`.
    let route = parts.extensions.get::<MatchedPath>();
    let route = route.map_or("", MatchedPath::as_str).replace("{*", "{");
    let route = route.strip_prefix(truckbed_core::API_PREFIX);
    let route = route.ok_or_else(hidden)?;
    if parts.method == Method::GET || parts.method == Method::HEAD {
        if HIDDEN_READS.contains(&route) {
            return Err(hidden());
        }
    } else if !OWN_WRITES.contains(&(parts.method.clone(), route)) {
        return Err(ApiError::new(
            StatusCode::FORBIDDEN,
            "demo_read_only",
            "this is a demo: it doesn't save changes to the server",
        ));
    }
    Ok(())
}

/// 403 `demo_hidden`: there is something here, and no visitor gets it.
pub(crate) fn hidden() -> ApiError {
    ApiError::new(
        StatusCode::FORBIDDEN,
        "demo_hidden",
        "this is a demo: it doesn't show this",
    )
}

/// How many visitors there may be, and how long they stay.
#[derive(Debug, Clone, Copy)]
pub struct Limits {
    pub visitors: i64,
    /// A visitor idle for longer than this gives their place to a new one when all are taken.
    pub replace_after: Duration,
    /// A visitor idle for longer than this is deleted.
    pub keep_for: Duration,
}

impl Default for Limits {
    fn default() -> Self {
        Self {
            visitors: 500,
            replace_after: Duration::from_secs(15 * 60),
            keep_for: Duration::from_secs(24 * 3600),
        }
    }
}

/// Seconds after which a visitor who found every place taken may try again.
const TRY_AGAIN: HeaderValue = HeaderValue::from_static("60");

/// Whether visitors may enter: the setting is on, and the server has its first admin. A visitor
/// who came before would be the account that says the server is set up.
pub(crate) async fn is_open(state: &AppState) -> ApiResult<bool> {
    Ok(state.accounts.policy().demo && users::count(&state.db).await? > 0)
}

/// Makes a visitor's account. When every place is taken it replaces the visitor idle longest,
/// or is refused with 503 `demo_full`.
pub async fn enter(state: &AppState, limits: &Limits) -> ApiResult<User> {
    let new = NewVisitor {
        username: format!("visitor-{:012x}", rand::rng().random::<u64>() >> 16),
        display_name: "Visitor".into(),
        password_hash: truckbed_auth::NO_PASSWORD.into(),
    };
    let (state, limits) = (state.clone(), *limits);
    to_its_end(async move {
        let entered = users::enter(&state.db, &new, limits.visitors, ms(limits.replace_after))
            .await?
            .ok_or_else(|| {
                ApiError::new(
                    StatusCode::SERVICE_UNAVAILABLE,
                    "demo_full",
                    "the demo is full right now; try again in a few minutes",
                )
                .with_header(header::RETRY_AFTER, TRY_AGAIN)
            })?;
        if let Some(role_id) = entered.role_created {
            state.bus.publish(Event::RoleCreated { role_id });
        }
        if let Some(user_id) = entered.replaced {
            state.end_account(user_id).await;
            state.bus.publish(Event::UserDeleted { user_id });
        }
        tracing::info!(
            user_id = entered.id,
            replaced = entered.replaced,
            "a demo visitor entered"
        );
        users::get(&state.db, entered.id)
            .await?
            .ok_or_else(|| ApiError::internal("visitor vanished"))
    })
    .await
}

/// Deletes the visitors who have been idle for longer than they are kept, with everything they
/// own. The server runs it every hour, whether it still is a demo or not.
pub async fn clean_up(state: &AppState, limits: &Limits) -> truckbed_db::Result<()> {
    let keep_for = ms(limits.keep_for);
    // What they play ends first, its history written: a deleted account's id can go to the next
    // one, which would get what is still running in its name.
    for user_id in users::idle_visitors(&state.db, keep_for).await? {
        state.end_account(user_id).await;
    }
    state.playbacks.flush().await;
    let deleted = users::delete_idle_visitors(&state.db, keep_for).await?;
    if !deleted.is_empty() {
        tracing::info!(visitors = deleted.len(), "idle demo visitors deleted");
    }
    for user_id in deleted {
        state.bus.publish(Event::UserDeleted { user_id });
    }
    Ok(())
}

fn ms(duration: Duration) -> i64 {
    i64::try_from(duration.as_millis()).unwrap_or(i64::MAX)
}
