// Copyright (c) 2026 Artithera and Agenthera contributors.
// Licensed under AGPL-3.0-only with additional terms under Section 7; see LICENSE and LICENSE-TERMS.md.

#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

mod agent;
mod runtime;
mod review;
mod review_agent;
mod stream;
mod ui;
mod composer;
mod workspace_tree;
mod semantic;
mod history;
mod sandbox;
#[cfg(any(windows, test))]
mod dependencies;
mod profile;
mod context;
mod agent_memory;
mod editing;
mod live_edit;
mod live_draft;
mod live_commit;
mod source;
mod screenshot;
mod computer;
mod window;
mod web_browse;
mod utilities;

fn main() -> eframe::Result<()> {
    if !computer::initialize() {
        eprintln!("Agenthera desktop control is unavailable on this platform.");
    }
    let options = eframe::NativeOptions {
        viewport: eframe::egui::ViewportBuilder::default()
            .with_inner_size([1520.0, 880.0])
            .with_min_inner_size([900.0, 600.0])
            .with_decorations(false)
            .with_title("Agenthera"),
        centered: true,
        ..Default::default()
    };
    eframe::run_native(
        "Agenthera",
        options,
        Box::new(|cc| Ok(Box::new(ui::Agenthera::new(cc)))),
    )
}
