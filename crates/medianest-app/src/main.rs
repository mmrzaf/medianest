//! MediaNest: a photo and video library for Linux and Windows.

// No console window behind the application on Windows.
#![cfg_attr(all(windows, not(debug_assertions)), windows_subsystem = "windows")]

mod accent;
mod actions;
mod activity;
mod app;
mod capture;
mod card;
mod config;
mod dialogs;
mod escape;
mod format;
mod grid;
mod icons;
mod inert;
mod land;
mod library;
mod map;
mod menu;
mod model;
mod moment_text;
mod net;
mod pages;
mod shortcuts;
mod shot;
mod system;
mod theme;
mod thumbnails;
mod tiles;
mod viewer;
mod welcome;
mod widgets;
mod work;

use std::process::ExitCode;

/// The application's identifier, as its desktop file and Wayland know it.
pub const APP_ID: &str = "medianest";

fn main() -> ExitCode {
    // Risky decoders run in copies of this executable.
    medianest_service::media::run_helper_if_requested();

    tracing_subscriber::fmt()
        .with_env_filter(
            tracing_subscriber::EnvFilter::try_from_env("MEDIANEST_LOG")
                .unwrap_or_else(|_| tracing_subscriber::EnvFilter::new("warn,medianest=info")),
        )
        .with_writer(std::io::stderr)
        .init();

    match app::run() {
        Ok(()) => ExitCode::SUCCESS,
        Err(error) => {
            tracing::error!(%error, "MediaNest stopped");
            ExitCode::FAILURE
        }
    }
}
