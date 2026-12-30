pub mod account;
pub mod auth;
pub mod history;
pub mod invites;
pub mod items;
pub mod libraries;
pub mod logo;
pub mod matches;
pub mod metrics;
pub mod notifications;
pub mod playback;
pub mod playlists;
pub mod plugins;
pub mod roles;
pub mod security;
pub mod series;
pub mod settings;
pub mod system;
pub mod themes;
pub mod users;
pub mod views;

use crate::error::{ApiError, ApiResult};

/// Runs `change` to its end. The server drops a handler whose client went away, at whichever
/// wait it is at; a change made in more than one step runs in this task of its own instead, so
/// the steps after its first one follow whatever the client does.
pub(crate) async fn to_its_end<T: Send + 'static>(
    change: impl Future<Output = ApiResult<T>> + Send + 'static,
) -> ApiResult<T> {
    tokio::spawn(change).await.map_err(ApiError::internal)?
}
