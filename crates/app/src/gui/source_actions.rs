use super::overlay::Overlay;
use super::pages::source_model::{SourceLists, SourceRow, apply_row, selected_row};
use super::state::WindowState;
use super::sources_popover::SourcesPopover;
use super::ui::{Field, Id};

impl WindowState {
    pub fn reload_sources(&mut self) {
        self.source_lists = SourceLists { screens: self.sources.screens(), apps: self.sources.apps() };
        self.gfx.forget_icons();
        self.invalidate();
    }

    fn current_row(&self) -> Option<SourceRow> {
        selected_row(&self.config.capture, &self.source_lists)
    }

    pub fn open_sources(&mut self) {
        let Some(anchor) = self.input.rect_of(Id::Source) else {
            return;
        };
        self.reload_sources();
        let popover = SourcesPopover::new(anchor, self.source_lists.clone(), self.current_row());
        self.overlay = Some(Overlay::Sources(popover));
        self.invalidate();
    }

    pub fn refresh_sources(&mut self) {
        self.reload_sources();
        let selected = self.current_row();
        if let Some(Overlay::Sources(popover)) = self.overlay.as_ref() {
            let next = popover.with_lists(self.source_lists.clone(), selected);
            self.overlay = Some(Overlay::Sources(next));
        }
    }

    pub fn pick_source(&mut self, row: SourceRow) {
        let next = match self.overlay.as_ref() {
            Some(Overlay::Sources(popover)) => apply_row(&self.config, row, &popover.lists),
            _ => None,
        };
        self.close_overlay();
        if let Some(next) = next {
            self.change_config(next, Some(Field::Source));
        }
    }
}
