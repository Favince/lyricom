//! Lyricom: turn song lyrics into cinematic typing videos.

pub mod ai;
pub mod audio;
pub mod autosync;
pub mod convert;
pub mod cover;
pub mod export;
pub mod mcp;
#[cfg(target_os = "android")]
mod media_android;
pub mod overlay;
pub mod project;
pub mod render;
pub mod timeline;
