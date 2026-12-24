//! Turns songs into beat-matched instrumental mixes.
//!
//! `song` splits and analyses, `plan` decides what plays when, `warp` bends
//! stems onto a steady beat, and `mix` puts it all together.

pub mod audio;
pub mod blend;
pub mod grid;
pub mod key;
pub mod live;
pub mod make;
pub mod mix;
pub mod piece;
pub mod plan;
pub mod routine;
pub mod song;
pub mod warp;
