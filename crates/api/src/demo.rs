//! Demo visitors (docs/decisions.md, "Demo visitors"): while `server.demo` is on, anyone may
//! enter without an account. A visitor is an account like any other, made on the spot and
//! deleted once it has been idle: what makes it one is `User::visitor`.

use std::time::Duration;

use axum::http::{HeaderValue, StatusCode, header};
use rand::RngExt;
use truckbed_core::events::Event;
use truckbed_db::users::{self, NewVisitor, User};

use crate::error::{ApiError, ApiResult};
use crate::state::AppState;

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
        end_playbacks(state, user_id).await;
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
}

/// Ends what an account that goes is still playing.
async fn end_playbacks(state: &AppState, user_id: i64) {
    for playback in state.playbacks.list() {
        if playback.user_id == user_id
            && let Some(ended) = state.playbacks.end(&playback.id)
        {
            crate::playbacks::finish(state, ended);
            state.transcoder.stop(&playback.id).await;
        }
    }
}

fn ms(duration: Duration) -> i64 {
    i64::try_from(duration.as_millis()).unwrap_or(i64::MAX)
}
