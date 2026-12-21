//! What the Management and Display apps share (docs/PROTOCOL.md 15.9, docs/SECURITY.md step 8):
//! the certificate pin, the local proxy that reaches the hub only over TLS pinned to that
//! certificate, mDNS discovery of hubs, and the stored hub choice. No Tauri code lives here, so
//! the tests need no window system.

pub mod config;
pub mod discover;
pub mod pin;
pub mod proxy;
pub mod refresh;
pub mod rewrite;
