#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]
#![allow(non_snake_case)]

use doubao_voice_ui::run_settings;
use std::path::PathBuf;

fn main() -> Result<(), cpui::Error> {
    run_settings(PathBuf::from("config.json"))
}
