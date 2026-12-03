//! Optional application services: caching, scheduling, events, realtime transports,
//! background jobs, email, and file storage.

#[cfg(feature = "cache")]
pub mod cache;
#[cfg(feature = "events")]
pub mod events;
#[cfg(feature = "http-client")]
pub mod http_client;
#[cfg(feature = "jobs")]
pub mod jobs;
#[cfg(feature = "mailer")]
pub mod mailer;
#[cfg(feature = "realtime")]
pub mod realtime;
#[cfg(feature = "scheduling")]
pub mod scheduling;
#[cfg(feature = "sse")]
pub mod sse;
#[cfg(feature = "storage")]
pub mod storage;
#[cfg(feature = "realtime")]
/// WebSocket gateway runtime: connections, rooms, and broadcasting.
pub mod ws;
