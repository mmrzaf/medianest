//! The one way MediaNest talks to the network: map tiles and recognition
//! models, never anything about the library.

use std::time::Duration;

/// How MediaNest names itself to the servers it asks, with where to find
/// out more, as OpenStreetMap's tile policy asks of every client.
pub const USER_AGENT: &str = concat!(
    "MediaNest/",
    env!("CARGO_PKG_VERSION"),
    " (+",
    env!("CARGO_PKG_HOMEPAGE"),
    ")"
);

/// A client that names MediaNest and gives up on a stalled server.
#[must_use]
pub fn agent(timeout: Duration) -> ureq::Agent {
    ureq::Agent::config_builder()
        .user_agent(USER_AGENT)
        .timeout_connect(Some(Duration::from_secs(10)))
        .timeout_global(Some(timeout))
        .build()
        .new_agent()
}
