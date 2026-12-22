//! The one window of pingtray: a page per tray graph (connection, CPU,
//! memory, disk...) and an overview with all of them, switched by tabs.

use std::path::PathBuf;

use eframe::egui::{self, Color32, RichText};

use crate::config::Config;
use crate::system::Metric;
use crate::system_view::SystemView;
use crate::viewer::ViewerApp;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Page {
    Overview,
    Connection,
    System(Metric),
}

impl Page {
    fn all() -> impl Iterator<Item = Page> {
        [Page::Overview, Page::Connection].into_iter().chain(Metric::ALL.into_iter().map(Page::System))
    }

    pub fn key(self) -> &'static str {
        match self {
            Page::Overview => "overview",
            Page::Connection => "connection",
            Page::System(m) => m.key(),
        }
    }

    pub fn from_key(key: &str) -> Option<Page> {
        Page::all().find(|p| p.key() == key)
    }

    fn title(self) -> &'static str {
        match self {
            Page::Overview => "Overview",
            Page::Connection => "Connection",
            Page::System(m) => m.title(),
        }
    }

    fn description(self) -> &'static str {
        match self {
            Page::Overview => "All the graphs side by side",
            Page::Connection => "Reply times and losses of the pinged destinations, with the map",
            Page::System(m) => m.description(),
        }
    }
}

struct Window {
    page: Page,
    cfg: Config,
    config_path: PathBuf,
    /// Built when first shown: it starts threads and may load map tiles.
    connection: Option<Result<ViewerApp, String>>,
    system: SystemView,
    /// Debug aid: save a screenshot of the window to this path, then quit.
    snapshot: Option<(PathBuf, u32)>,
}

impl Window {
    fn tabs(&mut self, ui: &mut egui::Ui) {
        ui.horizontal_wrapped(|ui| {
            for p in Page::all() {
                let mut text = RichText::new(p.title()).size(14.0);
                if let Page::System(m) = p {
                    let [r, g, b] = m.rgb();
                    text = text.color(Color32::from_rgb(r, g, b));
                }
                if ui.selectable_label(self.page == p, text).on_hover_text(p.description()).clicked() {
                    self.page = p;
                }
            }
        });
    }
}

impl eframe::App for Window {
    fn ui(&mut self, ui: &mut egui::Ui, _frame: &mut eframe::Frame) {
        egui::Panel::top("pages").show(ui, |ui| {
            ui.add_space(4.0);
            self.tabs(ui);
            ui.add_space(2.0);
        });
        let ready = match self.page {
            Page::Connection => {
                let (cfg, path) = (&self.cfg, &self.config_path);
                let view = self.connection.get_or_insert_with(|| {
                    ViewerApp::new(ui.ctx(), cfg.clone(), path.clone(), crate::config::db_path()).map_err(|e| format!("{e:#}"))
                });
                match view {
                    Ok(v) => {
                        v.show(ui);
                        v.ready()
                    }
                    Err(e) => {
                        egui::CentralPanel::default().show(ui, |ui| ui.label(format!("No history to show: {e}")));
                        true
                    }
                }
            }
            Page::Overview => {
                if let Some(p) = self.system.overview(ui) {
                    self.page = p;
                    ui.ctx().request_repaint();
                }
                self.system.ready()
            }
            Page::System(m) => {
                self.system.page(ui, m);
                self.system.ready()
            }
        };
        crate::viewer::snapshot_step(ui, &mut self.snapshot, ready);
    }
}

pub fn run(cfg: Config, config_path: PathBuf, page: Page) -> anyhow::Result<()> {
    let options = eframe::NativeOptions {
        viewport: egui::ViewportBuilder::default().with_title("pingtray").with_app_id("pingtray").with_inner_size([1100.0, 700.0]),
        ..Default::default()
    };
    eframe::run_native(
        "pingtray",
        options,
        Box::new(move |_| {
            Ok(Box::new(Window {
                page,
                system: SystemView::new(&cfg),
                cfg,
                config_path,
                connection: None,
                snapshot: std::env::var_os("PINGTRAY_SNAPSHOT").map(|p| (PathBuf::from(p), 0)),
            }))
        }),
    )
    .map_err(|e| anyhow::anyhow!("{e}"))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_page_has_its_own_key() {
        for p in Page::all() {
            assert_eq!(Page::from_key(p.key()), Some(p));
        }
        assert_eq!(Page::from_key("nothing"), None);
    }
}
