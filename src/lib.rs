pub mod controller;
pub mod diagnostics;
pub mod lifecycle;
pub mod media;
pub mod recording;
pub mod settings;

pub const APP_VERSION: &str = env!("CARGO_PKG_VERSION");

pub const APP_ICON_PNG: &[u8] = include_bytes!("../assets/icons/512x512/apps/capra.png");

pub mod audio;
pub mod platform;

pub mod studio;
