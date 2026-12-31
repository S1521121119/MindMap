//! MindMap：以 GPUI 製作的心智圖工具。規格見 `docs/mindmap-gpui-migration.md`。

#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

mod app;
mod docs;
mod document;
mod formats;
mod history;
mod interaction;
mod layout;
mod search;
mod tree;

fn main() {
    app::run();
}
