//! The [`TableDelegate`] that draws a [`CsvDoc`] and its in-place cell editor.

use std::collections::BTreeSet;

use gpui_kit::component::{
    ActiveTheme as _, Sizable as _,
    input::{Textarea, TextareaState},
    menu::PopupMenu,
    table::{Column, TableDelegate, TableState},
};
use gpui_kit::{
    AnyElement, App, Div, Entity, Modifiers, Pixels, SharedString, Stateful, WeakEntity, Window,
    div, prelude::*, px,
};

use crate::{
    app::{
        CopySelection, CsvEditor, DeleteColumn, DeleteRows, InsertColumnLeft, InsertColumnRight,
        InsertRowAbove, InsertRowBelow, PasteClipboard,
    },
    csv_doc::CsvDoc,
};

pub const COLUMN_WIDTH: f32 = 150.;

/// What the shared cell input is currently editing.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum EditTarget {
    Cell(usize, usize),
    Header(usize),
}

pub struct CsvTableDelegate {
    pub doc: CsvDoc,
    /// Rows picked through the row header; shift extends, cmd/ctrl toggles.
    pub selected_rows: BTreeSet<usize>,
    pub anchor_row: Option<usize>,
    pub editing: Option<EditTarget>,
    /// Column widths as the user last resized them, by column index.
    pub widths: Vec<Pixels>,
    /// Multi-line, so a cell's line breaks survive editing.
    pub cell_input: Entity<TextareaState>,
    editor: WeakEntity<CsvEditor>,
}

impl CsvTableDelegate {
    #[must_use]
    pub fn new(
        doc: CsvDoc,
        cell_input: Entity<TextareaState>,
        editor: WeakEntity<CsvEditor>,
    ) -> Self {
        Self {
            doc,
            selected_rows: BTreeSet::new(),
            anchor_row: None,
            editing: None,
            widths: Vec::new(),
            cell_input,
            editor,
        }
    }

    /// Updates the multi-row selection for a row the table just selected,
    /// following the modifiers held at the time.
    pub fn select_row(&mut self, row_ix: usize, modifiers: Modifiers, cx: &App) {
        if modifiers.shift
            && let Some(anchor) = self.anchor_row
        {
            self.selected_rows = (anchor.min(row_ix)..=anchor.max(row_ix)).collect();
            return;
        }
        if modifiers.secondary(cx) {
            if !self.selected_rows.remove(&row_ix) {
                self.selected_rows.insert(row_ix);
            }
        } else {
            self.selected_rows = BTreeSet::from([row_ix]);
        }
        self.anchor_row = Some(row_ix);
    }

    pub fn clear_row_selection(&mut self) {
        self.selected_rows.clear();
        self.anchor_row = None;
    }

    fn render_editor(&self) -> AnyElement {
        div()
            .size_full()
            .child(
                Textarea::new(&self.cell_input)
                    .xsmall()
                    .appearance(false)
                    .h_full(),
            )
            .into_any_element()
    }
}

impl TableDelegate for CsvTableDelegate {
    fn columns_count(&self, _: &App) -> usize {
        self.doc.columns()
    }

    fn rows_count(&self, _: &App) -> usize {
        self.doc.rows.len()
    }

    fn column(&self, col_ix: usize, _: &App) -> Column {
        Column::new(format!("col-{col_ix}"), self.doc.headers[col_ix].clone())
            .width(self.widths.get(col_ix).copied().unwrap_or(px(COLUMN_WIDTH)))
    }

    fn render_th(
        &mut self,
        col_ix: usize,
        _: &mut Window,
        _: &mut Context<TableState<Self>>,
    ) -> impl IntoElement {
        if self.editing == Some(EditTarget::Header(col_ix)) {
            return self.render_editor();
        }
        let editor = self.editor.clone();
        div()
            .id(("th", col_ix))
            .w_full()
            .overflow_hidden()
            .whitespace_nowrap()
            .text_ellipsis()
            .child(self.doc.headers[col_ix].clone())
            .on_click(move |e, window, cx| {
                if e.click_count() != 2 {
                    return;
                }
                // The table selects the column on this same click, taking
                // focus; open the editor once that has happened.
                editor
                    .update(cx, |_, cx| {
                        cx.defer_in(window, move |editor, window, cx| {
                            editor.start_edit(EditTarget::Header(col_ix), window, cx);
                        });
                    })
                    .ok();
            })
            .into_any_element()
    }

    fn render_tr(
        &mut self,
        row_ix: usize,
        _: &mut Window,
        cx: &mut Context<TableState<Self>>,
    ) -> Stateful<Div> {
        div()
            .id(("row", row_ix))
            .when(self.selected_rows.contains(&row_ix), |row| {
                row.bg(cx.theme().tokens.table_active)
            })
    }

    fn render_td(
        &mut self,
        row_ix: usize,
        col_ix: usize,
        _: &mut Window,
        _: &mut Context<TableState<Self>>,
    ) -> impl IntoElement {
        if self.editing == Some(EditTarget::Cell(row_ix, col_ix)) {
            return self.render_editor();
        }
        div()
            .w_full()
            .overflow_hidden()
            .whitespace_nowrap()
            .text_ellipsis()
            .child(display_text(self.doc.cell(row_ix, col_ix)))
            .into_any_element()
    }

    fn cell_label(&self, row_ix: usize, col_ix: usize, _: &App) -> Option<SharedString> {
        Some(self.doc.cell(row_ix, col_ix).to_string().into())
    }

    fn cell_text(&self, row_ix: usize, col_ix: usize, _: &App) -> String {
        self.doc.cell(row_ix, col_ix).to_string()
    }

    fn context_menu(
        &mut self,
        _: usize,
        menu: PopupMenu,
        _: &mut Window,
        _: &mut Context<TableState<Self>>,
    ) -> PopupMenu {
        menu.menu("Copy", Box::new(CopySelection))
            .menu("Paste", Box::new(PasteClipboard))
            .separator()
            .menu("Insert Row Above", Box::new(InsertRowAbove))
            .menu("Insert Row Below", Box::new(InsertRowBelow))
            .menu("Delete Rows", Box::new(DeleteRows))
            .separator()
            .menu("Insert Column Left", Box::new(InsertColumnLeft))
            .menu("Insert Column Right", Box::new(InsertColumnRight))
            .menu("Delete Column", Box::new(DeleteColumn))
    }
}

/// A cell's text on one line, its line breaks shown as `⏎` so a multi-line
/// value does not look like it ends at its first line.
fn display_text(value: &str) -> SharedString {
    if value.contains('\n') {
        value.replace("\r\n", "\n").replace('\n', " ⏎ ").into()
    } else {
        value.to_string().into()
    }
}
