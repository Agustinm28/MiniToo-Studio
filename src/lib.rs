//! MiniToo Studio core library.

// first: the `tr!` / `trn!` macros are used by every module below
#[macro_use]
pub mod i18n;
pub mod canvas;
pub mod color;
pub mod community;
pub mod watchfaces;
pub mod ownface;
pub mod fonts;
pub mod frame;
pub mod gif;
pub mod icons;
pub mod pixelfont;
pub mod protocol;
pub mod claude;
pub mod sound;
pub mod live;
pub mod settings;
pub mod api;
pub mod faces;
pub mod notify_card;
pub mod platform;
pub mod transport;
pub mod worker;
pub mod media;
pub mod layers;
pub mod gallery;
pub mod http;
pub mod rotation;
pub mod app;
pub mod ui;
