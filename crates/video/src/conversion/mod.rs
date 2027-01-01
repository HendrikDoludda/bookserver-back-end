//! Videos converted while they play, for a device or a connection that can't take the file as it is.

pub mod command;
pub mod decision;
pub mod encoders;
pub mod fragments;
pub mod parts;
pub mod sessions;

#[cfg(test)]
mod real_ffmpeg;
