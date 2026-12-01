//! The editor window: toolbar, format controls, table and status bar.

use std::path::{Path, PathBuf};

use gpui_kit::component::{
    ActiveTheme as _, IconName, IndexPath, Sizable as _,
    button::{Button, ButtonVariants as _},
    checkbox::Checkbox,
    h_flex,
    input::{self, InputEvent, TextareaState},
    select::{Select, SelectEvent, SelectState},
    table::{DataTable, TableEvent, TableSelection, TableState},
    v_flex,
};
use gpui_kit::{
    Action, App, ClipboardItem, Entity, Focusable as _, KeyBinding, PathPromptOptions, PromptLevel,
    SharedString, Subscription, Window, actions, div, prelude::*, px,
};

use crate::{
    csv_doc::{CsvDoc, CsvFormat, DELIMITERS, parse_records, sniff_delimiter, write_records},
    table::{COLUMN_WIDTH, CsvTableDelegate, EditTarget},
};

actions!(
    csvdev,
    [
        NewFile,
        OpenFile,
        SaveFile,
        SaveFileAs,
        Undo,
        Redo,
        CopySelection,
        PasteClipboard,
        EditCell,
        ClearCells,
        InsertRowAbove,
        InsertRowBelow,
        DeleteRows,
        InsertColumnLeft,
        InsertColumnRight,
        DeleteColumn,
        Quit,
    ]
);

const CONTEXT: &str = "CsvEditor";
const TABLE_CONTEXT: &str = "CsvTable";
const UNDO_LIMIT: usize = 100;

/// Spells a binding with the platform's primary modifier.
macro_rules! key {
    ($keys:literal) => {
        if cfg!(target_os = "macos") {
            concat!("cmd-", $keys)
        } else {
            concat!("ctrl-", $keys)
        }
    };
}

pub fn init(cx: &mut App) {
    cx.bind_keys([
        KeyBinding::new(key!("n"), NewFile, Some(CONTEXT)),
        KeyBinding::new(key!("o"), OpenFile, Some(CONTEXT)),
        KeyBinding::new(key!("s"), SaveFile, Some(CONTEXT)),
        KeyBinding::new(key!("shift-s"), SaveFileAs, Some(CONTEXT)),
        KeyBinding::new(key!("z"), Undo, Some(TABLE_CONTEXT)),
        KeyBinding::new(key!("shift-z"), Redo, Some(TABLE_CONTEXT)),
        KeyBinding::new(key!("c"), CopySelection, Some(TABLE_CONTEXT)),
        KeyBinding::new(key!("v"), PasteClipboard, Some(TABLE_CONTEXT)),
        KeyBinding::new("enter", EditCell, Some(TABLE_CONTEXT)),
        KeyBinding::new("f2", EditCell, Some(TABLE_CONTEXT)),
        KeyBinding::new("backspace", ClearCells, Some(TABLE_CONTEXT)),
        KeyBinding::new("delete", ClearCells, Some(TABLE_CONTEXT)),
        KeyBinding::new(key!("shift-enter"), InsertRowAbove, Some(TABLE_CONTEXT)),
        KeyBinding::new(key!("enter"), InsertRowBelow, Some(TABLE_CONTEXT)),
        KeyBinding::new(key!("backspace"), DeleteRows, Some(TABLE_CONTEXT)),
        KeyBinding::new(key!("q"), Quit, None),
    ]);
    cx.on_action(|_: &Quit, cx| cx.quit());
}

pub struct CsvEditor {
    table: Entity<TableState<CsvTableDelegate>>,
    cell_input: Entity<TextareaState>,
    delimiter_select: Entity<SelectState<Vec<SharedString>>>,
    format: CsvFormat,
    path: Option<PathBuf>,
    dirty: bool,
    /// The text as loaded, while the data still matches it. Changing the
    /// delimiter re-splits this rather than the current cells, because cells
    /// split with the wrong delimiter no longer hold the original quoting.
    source: Option<String>,
    /// Earlier states with the format they were read in, so undoing a
    /// header or delimiter change restores both together.
    undo_stack: Vec<(CsvDoc, CsvFormat)>,
    redo_stack: Vec<(CsvDoc, CsvFormat)>,
    status: SharedString,
    _subscriptions: Vec<Subscription>,
}

impl CsvEditor {
    pub fn new(path: Option<PathBuf>, window: &mut Window, cx: &mut Context<Self>) -> Self {
        // Enter saves the cell; Shift+Enter starts a new line within it.
        let cell_input = cx.new(|cx| TextareaState::new(window, cx).submit_on_enter(true));
        let delegate = CsvTableDelegate::new(CsvDoc::blank(), cell_input.clone(), cx.weak_entity());
        let table = cx.new(|cx| {
            TableState::new(delegate, window, cx)
                .cell_selectable(true)
                .row_selectable(true)
                .col_selectable(true)
                .col_movable(false)
                .sortable(false)
        });
        let delimiter_select = cx.new(|cx| {
            let labels = DELIMITERS
                .iter()
                .map(|(_, l)| SharedString::from(*l))
                .collect();
            SelectState::new(labels, Some(IndexPath::new(0)), window, cx)
        });

        let subscriptions = vec![
            cx.subscribe_in(&table, window, Self::on_table_event),
            cx.subscribe_in(&cell_input, window, Self::on_input_event),
            cx.subscribe_in(&delimiter_select, window, Self::on_delimiter_event),
        ];

        let mut this = Self {
            table,
            cell_input,
            delimiter_select,
            format: CsvFormat::default(),
            path: None,
            dirty: false,
            source: None,
            undo_stack: Vec::new(),
            redo_stack: Vec::new(),
            status: "New file".into(),
            _subscriptions: subscriptions,
        };
        if let Some(path) = path {
            this.load(path, window, cx);
        }
        this.focus_table(window, cx);
        this
    }

    // MARK: Events

    fn on_table_event(
        &mut self,
        _: &Entity<TableState<CsvTableDelegate>>,
        event: &TableEvent,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        match event {
            TableEvent::SelectRow(row_ix) => {
                let modifiers = window.modifiers();
                self.table.update(cx, |table, cx| {
                    table.delegate_mut().select_row(*row_ix, modifiers, cx);
                    cx.notify();
                });
            }
            TableEvent::SelectCell(..)
            | TableEvent::SelectColumn(_)
            | TableEvent::ClearSelection => {
                self.table.update(cx, |table, cx| {
                    table.delegate_mut().clear_row_selection();
                    cx.notify();
                });
            }
            TableEvent::ColumnWidthsChanged(widths) => {
                // Kept so a column rebuild after an edit does not undo resizing.
                self.table.update(cx, |table, _| {
                    table.delegate_mut().widths.clone_from(widths);
                });
            }
            TableEvent::DoubleClickedCell(row_ix, col_ix) => {
                self.start_edit(EditTarget::Cell(*row_ix, *col_ix), window, cx);
            }
            TableEvent::RightClickedRow(Some(row_ix)) => {
                // Right-clicking outside the current selection acts on that row.
                let selected = self
                    .table
                    .read(cx)
                    .delegate()
                    .selected_rows
                    .contains(row_ix);
                if !selected {
                    self.table
                        .update(cx, |table, cx| table.set_selected_row(*row_ix, cx));
                }
            }
            _ => {}
        }
    }

    fn on_input_event(
        &mut self,
        _: &Entity<TextareaState>,
        event: &InputEvent,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        match event {
            InputEvent::PressEnter { .. } => {
                let target = self.editing(cx);
                self.commit_edit(window, cx);
                // Like a spreadsheet, Enter moves on to the cell below.
                if let Some(EditTarget::Cell(row_ix, col_ix)) = target {
                    let rows = self.doc(cx).rows.len();
                    if row_ix + 1 < rows {
                        self.table.update(cx, |table, cx| {
                            table.set_selected_cell(row_ix + 1, col_ix, cx);
                        });
                    }
                }
            }
            InputEvent::Blur => self.commit_edit(window, cx),
            _ => {}
        }
    }

    fn on_delimiter_event(
        &mut self,
        _: &Entity<SelectState<Vec<SharedString>>>,
        event: &SelectEvent<Vec<SharedString>>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let SelectEvent::Confirm(Some(label)) = event else {
            return;
        };
        if let Some(&(delimiter, _)) = DELIMITERS.iter().find(|(_, l)| *l == label.as_ref()) {
            self.set_delimiter(delimiter, window, cx);
        }
    }

    // MARK: Document access

    pub fn doc<'a>(&self, cx: &'a App) -> &'a CsvDoc {
        &self.table.read(cx).delegate().doc
    }

    #[must_use]
    pub fn format(&self) -> CsvFormat {
        self.format
    }

    #[must_use]
    pub fn is_dirty(&self) -> bool {
        self.dirty
    }

    #[must_use]
    pub fn table(&self) -> &Entity<TableState<CsvTableDelegate>> {
        &self.table
    }

    pub fn editing(&self, cx: &App) -> Option<EditTarget> {
        self.table.read(cx).delegate().editing
    }

    /// Applies an edit to the document, recording it for undo.
    ///
    /// `structural` edits change the columns, so the table rebuilds its
    /// column layout.
    fn edit_doc(
        &mut self,
        structural: bool,
        cx: &mut Context<Self>,
        f: impl FnOnce(&mut CsvTableDelegate),
    ) {
        let before = self.doc(cx).clone();
        self.table.update(cx, |table, cx| {
            f(table.delegate_mut());
            if structural {
                table.refresh(cx);
            }
            cx.notify();
        });
        if *self.doc(cx) == before {
            return;
        }
        self.undo_stack.push((before, self.format));
        if self.undo_stack.len() > UNDO_LIMIT {
            self.undo_stack.remove(0);
        }
        self.redo_stack.clear();
        self.source = None;
        self.dirty = true;
        cx.notify();
    }

    /// Replaces the whole document without recording undo, e.g. on load.
    fn replace_doc(&mut self, doc: CsvDoc, cx: &mut Context<Self>) {
        self.table.update(cx, |table, cx| {
            let delegate = table.delegate_mut();
            delegate.doc = doc;
            delegate.editing = None;
            delegate.widths.clear();
            delegate.clear_row_selection();
            table.clear_selection(cx);
            table.refresh(cx);
            cx.notify();
        });
        cx.notify();
    }

    fn set_status(&mut self, status: impl Into<SharedString>, cx: &mut Context<Self>) {
        self.status = status.into();
        cx.notify();
    }

    // MARK: Selection helpers

    /// Rows the row-level commands act on: the picked rows, or the row of
    /// the selected cell.
    fn target_rows(&self, cx: &App) -> Vec<usize> {
        let table = self.table.read(cx);
        match table.selection() {
            TableSelection::Row(row_ix) => {
                let rows = &table.delegate().selected_rows;
                if rows.is_empty() {
                    vec![row_ix]
                } else {
                    rows.iter().copied().collect()
                }
            }
            TableSelection::Cell(row_ix, _) => vec![row_ix],
            _ => Vec::new(),
        }
    }

    fn target_column(&self, cx: &App) -> Option<usize> {
        match self.table.read(cx).selection() {
            TableSelection::Column(col_ix) | TableSelection::Cell(_, col_ix) => Some(col_ix),
            _ => None,
        }
    }

    fn select_rows(&mut self, rows: std::ops::Range<usize>, cx: &mut Context<Self>) {
        if rows.is_empty() {
            return;
        }
        self.table.update(cx, |table, cx| {
            table.set_selected_row(rows.start, cx);
            let delegate = table.delegate_mut();
            delegate.selected_rows = rows.clone().collect();
            delegate.anchor_row = Some(rows.start);
            table.scroll_to_row(rows.start, cx);
        });
    }

    // MARK: Cell editing

    pub fn start_edit(&mut self, target: EditTarget, window: &mut Window, cx: &mut Context<Self>) {
        if matches!(target, EditTarget::Header(_)) && !self.format.has_header {
            self.set_status("Turn on \"Header row\" to rename columns", cx);
            return;
        }
        self.commit_edit(window, cx);
        let value = match target {
            EditTarget::Cell(row_ix, col_ix) => self.doc(cx).cell(row_ix, col_ix).to_string(),
            EditTarget::Header(col_ix) => self.doc(cx).headers[col_ix].clone(),
        };
        self.cell_input.update(cx, |input, cx| {
            input.set_value(value, window, cx);
            input.focus(window, cx);
            input.select_all(window, cx);
        });
        self.table.update(cx, |table, cx| {
            table.delegate_mut().editing = Some(target);
            cx.notify();
        });
    }

    fn commit_edit(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(target) = self.editing(cx) else {
            return;
        };
        let value = self.cell_input.read(cx).value().to_string();
        let structural = matches!(target, EditTarget::Header(_));
        self.edit_doc(structural, cx, |delegate| {
            delegate.editing = None;
            match target {
                EditTarget::Cell(row_ix, col_ix) => delegate.doc.set_cell(row_ix, col_ix, value),
                EditTarget::Header(col_ix) => delegate.doc.headers[col_ix] = value,
            }
        });
        self.focus_table(window, cx);
    }

    pub fn cancel_edit(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.editing(cx).is_none() {
            return;
        }
        self.table.update(cx, |table, cx| {
            table.delegate_mut().editing = None;
            cx.notify();
        });
        self.focus_table(window, cx);
    }

    fn focus_table(&self, window: &mut Window, cx: &mut Context<Self>) {
        let handle = self.table.focus_handle(cx);
        window.focus(&handle, cx);
    }

    // MARK: Format

    fn set_delimiter(&mut self, delimiter: u8, window: &mut Window, cx: &mut Context<Self>) {
        if delimiter == self.format.delimiter {
            return;
        }
        self.commit_edit(window, cx);
        let new_format = CsvFormat {
            delimiter,
            ..self.format
        };
        // Re-read the loaded text with the new delimiter so a file opened with
        // the wrong one splits correctly. Once the data has been edited, the
        // best available is the cells as they would be written now.
        let source = self.source.take();
        let reparsed = match &source {
            Some(text) => CsvDoc::parse(text, new_format),
            None => self
                .doc(cx)
                .serialize(self.format)
                .and_then(|text| CsvDoc::parse(&text, new_format)),
        };
        match reparsed {
            Ok(doc) => {
                self.edit_doc(true, cx, |delegate| {
                    delegate.doc = doc;
                    delegate.clear_row_selection();
                });
                self.format = new_format;
                self.source = source;
            }
            Err(err) => self.set_status(format!("Could not re-split: {err}"), cx),
        }
    }

    fn set_has_header(&mut self, has_header: bool, window: &mut Window, cx: &mut Context<Self>) {
        if has_header == self.format.has_header {
            return;
        }
        self.commit_edit(window, cx);
        // Moving the header row in or out keeps the data matching the source.
        let source = self.source.take();
        self.edit_doc(true, cx, |delegate| {
            delegate.doc.set_has_header(has_header);
            delegate.clear_row_selection();
        });
        self.format.has_header = has_header;
        self.source = source;
        self.table.update(cx, TableState::clear_selection);
    }

    fn sync_delimiter_select(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let ix = DELIMITERS
            .iter()
            .position(|(d, _)| *d == self.format.delimiter)
            .unwrap_or(0);
        self.delimiter_select.update(cx, |select, cx| {
            select.set_selected_index(Some(IndexPath::new(ix)), window, cx);
        });
    }

    // MARK: Files

    fn load(&mut self, path: PathBuf, window: &mut Window, cx: &mut Context<Self>) {
        let bytes = match std::fs::read(&path) {
            Ok(bytes) => bytes,
            Err(err) => {
                self.set_status(format!("Could not open {}: {err}", path.display()), cx);
                return;
            }
        };
        let text = String::from_utf8_lossy(&bytes);
        self.format.delimiter = sniff_delimiter(&text);
        match CsvDoc::parse(&text, self.format) {
            Ok(doc) => {
                let status = format!("Opened {}", path.display());
                self.replace_doc(doc, cx);
                self.path = Some(path);
                self.dirty = false;
                self.undo_stack.clear();
                self.redo_stack.clear();
                self.source = Some(text.into_owned());
                self.sync_delimiter_select(window, cx);
                self.set_status(status, cx);
            }
            Err(err) => self.set_status(format!("Could not parse {}: {err}", path.display()), cx),
        }
    }

    fn write_to(&mut self, path: PathBuf, cx: &mut Context<Self>) {
        let result = self
            .doc(cx)
            .serialize(self.format)
            .and_then(|text| Ok(std::fs::write(&path, text)?));
        match result {
            Ok(()) => {
                self.set_status(format!("Saved {}", path.display()), cx);
                self.path = Some(path);
                self.dirty = false;
            }
            Err(err) => self.set_status(format!("Could not save {}: {err}", path.display()), cx),
        }
    }

    /// Runs `then` right away when there is nothing unsaved, otherwise after
    /// the user agrees to drop the changes.
    fn confirm_discard(
        &mut self,
        window: &mut Window,
        cx: &mut Context<Self>,
        then: impl FnOnce(&mut Self, &mut Window, &mut Context<Self>) + 'static,
    ) {
        if !self.dirty {
            then(self, window, cx);
            return;
        }
        let answer = window.prompt(
            PromptLevel::Warning,
            "Discard unsaved changes?",
            None,
            &["Discard", "Cancel"],
            cx,
        );
        cx.spawn_in(window, async move |this, cx| {
            if answer.await.ok() == Some(0) {
                this.update_in(cx, |this, window, cx| then(this, window, cx))
                    .ok();
            }
        })
        .detach();
    }

    fn new_file(&mut self, _: &NewFile, window: &mut Window, cx: &mut Context<Self>) {
        self.confirm_discard(window, cx, |this, _, cx| {
            this.replace_doc(CsvDoc::blank(), cx);
            this.path = None;
            this.source = None;
            this.dirty = false;
            this.undo_stack.clear();
            this.redo_stack.clear();
            this.set_status("New file", cx);
        });
    }

    fn open_file(&mut self, _: &OpenFile, window: &mut Window, cx: &mut Context<Self>) {
        self.confirm_discard(window, cx, |_, window, cx| {
            let paths = cx.prompt_for_paths(PathPromptOptions {
                files: true,
                directories: false,
                multiple: false,
                prompt: Some("Open CSV".into()),
            });
            cx.spawn_in(window, async move |this, cx| {
                let Ok(Ok(Some(mut paths))) = paths.await else {
                    return;
                };
                let Some(path) = paths.pop() else {
                    return;
                };
                this.update_in(cx, |this, window, cx| this.load(path, window, cx))
                    .ok();
            })
            .detach();
        });
    }

    fn save_file(&mut self, _: &SaveFile, window: &mut Window, cx: &mut Context<Self>) {
        self.commit_edit(window, cx);
        match self.path.clone() {
            Some(path) => self.write_to(path, cx),
            None => self.save_file_as(&SaveFileAs, window, cx),
        }
    }

    fn save_file_as(&mut self, _: &SaveFileAs, window: &mut Window, cx: &mut Context<Self>) {
        self.commit_edit(window, cx);
        let (dir, name) = match &self.path {
            Some(path) => (
                path.parent().map(Path::to_path_buf).unwrap_or_default(),
                path.file_name().map(|n| n.to_string_lossy().into_owned()),
            ),
            None => (
                std::env::current_dir().unwrap_or_default(),
                Some("untitled.csv".to_string()),
            ),
        };
        let path = cx.prompt_for_new_path(&dir, name.as_deref());
        cx.spawn_in(window, async move |this, cx| {
            let Ok(Ok(Some(path))) = path.await else {
                return;
            };
            this.update(cx, |this, cx| this.write_to(path, cx)).ok();
        })
        .detach();
    }

    // MARK: Undo

    fn undo(&mut self, _: &Undo, window: &mut Window, cx: &mut Context<Self>) {
        if let Some(state) = self.undo_stack.pop() {
            let current = (self.doc(cx).clone(), self.format);
            self.redo_stack.push(current);
            self.restore(state, window, cx);
        }
    }

    fn redo(&mut self, _: &Redo, window: &mut Window, cx: &mut Context<Self>) {
        if let Some(state) = self.redo_stack.pop() {
            let current = (self.doc(cx).clone(), self.format);
            self.undo_stack.push(current);
            self.restore(state, window, cx);
        }
    }

    fn restore(
        &mut self,
        (doc, format): (CsvDoc, CsvFormat),
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.replace_doc(doc, cx);
        self.format = format;
        self.sync_delimiter_select(window, cx);
        self.source = None;
        self.dirty = true;
    }

    // MARK: Clipboard

    fn copy_selection(&mut self, _: &CopySelection, _: &mut Window, cx: &mut Context<Self>) {
        let doc = self.doc(cx);
        let text = match self.table.read(cx).selection() {
            TableSelection::Row(_) => {
                let rows: Vec<&Vec<String>> = self
                    .target_rows(cx)
                    .into_iter()
                    .filter_map(|ix| doc.rows.get(ix))
                    .collect();
                write_records(rows, self.format.delimiter, false).ok()
            }
            TableSelection::Cell(row_ix, col_ix) => Some(doc.cell(row_ix, col_ix).to_string()),
            TableSelection::Column(col_ix) => {
                let column: Vec<Vec<String>> = doc
                    .rows
                    .iter()
                    .map(|row| vec![row[col_ix].clone()])
                    .collect();
                write_records(&column, self.format.delimiter, false).ok()
            }
            TableSelection::None => None,
        };
        let Some(text) = text else {
            return;
        };
        let status = match self.table.read(cx).selection() {
            TableSelection::Row(_) => format!("Copied {} row(s)", self.target_rows(cx).len()),
            _ => "Copied".to_string(),
        };
        cx.write_to_clipboard(ClipboardItem::new_string(text));
        self.set_status(status, cx);
    }

    fn paste_clipboard(&mut self, _: &PasteClipboard, _: &mut Window, cx: &mut Context<Self>) {
        let Some(text) = cx.read_from_clipboard().and_then(|item| item.text()) else {
            return;
        };
        let text = text.trim_end_matches(['\r', '\n']).to_string();
        // Spreadsheets copy tab separated text; anything else is taken to be
        // in this file's own format.
        let delimiter = if text.contains('\t') {
            b'\t'
        } else {
            self.format.delimiter
        };
        let block = match parse_records(&text, delimiter) {
            Ok(block) if !block.is_empty() => block,
            Ok(_) => return,
            Err(err) => {
                self.set_status(format!("Could not paste: {err}"), cx);
                return;
            }
        };
        let single_value = block.len() == 1 && block[0].len() == 1;

        match self.table.read(cx).selection() {
            TableSelection::Cell(row_ix, col_ix) => {
                // A lone value goes in verbatim, quotes and all.
                if single_value {
                    self.edit_doc(false, cx, |d| d.doc.set_cell(row_ix, col_ix, text));
                } else {
                    let count = block.len();
                    self.edit_doc(true, cx, |d| d.doc.paste_block(row_ix, col_ix, block));
                    self.set_status(format!("Pasted {count} row(s) at the cell"), cx);
                }
            }
            selection => {
                // Rows go in below the selected rows, or at the end.
                let at = match selection {
                    TableSelection::Row(_) => self
                        .target_rows(cx)
                        .last()
                        .map(|ix| ix + 1)
                        .unwrap_or_default(),
                    _ => self.doc(cx).rows.len(),
                };
                let count = block.len();
                self.edit_doc(true, cx, |d| d.doc.insert_rows(at, block));
                self.select_rows(at..at + count, cx);
                self.set_status(format!("Inserted {count} pasted row(s)"), cx);
            }
        }
    }

    // MARK: Rows & columns

    fn edit_cell(&mut self, _: &EditCell, window: &mut Window, cx: &mut Context<Self>) {
        if let TableSelection::Cell(row_ix, col_ix) = self.table.read(cx).selection() {
            self.start_edit(EditTarget::Cell(row_ix, col_ix), window, cx);
        }
    }

    fn clear_cells(&mut self, _: &ClearCells, _: &mut Window, cx: &mut Context<Self>) {
        match self.table.read(cx).selection() {
            TableSelection::Cell(row_ix, col_ix) => {
                self.edit_doc(false, cx, |d| d.doc.set_cell(row_ix, col_ix, String::new()));
            }
            TableSelection::Row(_) => {
                let rows = self.target_rows(cx);
                self.edit_doc(false, cx, |d| {
                    for ix in rows {
                        if let Some(row) = d.doc.rows.get_mut(ix) {
                            row.iter_mut().for_each(String::clear);
                        }
                    }
                });
            }
            _ => {}
        }
    }

    fn insert_row(&mut self, below: bool, cx: &mut Context<Self>) {
        let rows = self.target_rows(cx);
        let at = match (below, rows.first(), rows.last()) {
            (false, Some(first), _) => *first,
            (true, _, Some(last)) => last + 1,
            (false, None, _) => 0,
            (true, _, None) => self.doc(cx).rows.len(),
        };
        let col_ix = self.target_column(cx);
        self.edit_doc(false, cx, |d| d.doc.insert_blank_row(at));
        match col_ix {
            Some(col_ix) if !matches!(self.table.read(cx).selection(), TableSelection::Row(_)) => {
                self.table.update(cx, |table, cx| {
                    table.set_selected_cell(at, col_ix, cx);
                    table.scroll_to_row(at, cx);
                });
            }
            _ => self.select_rows(at..at + 1, cx),
        }
    }

    fn insert_row_above(&mut self, _: &InsertRowAbove, _: &mut Window, cx: &mut Context<Self>) {
        self.insert_row(false, cx);
    }

    fn insert_row_below(&mut self, _: &InsertRowBelow, _: &mut Window, cx: &mut Context<Self>) {
        self.insert_row(true, cx);
    }

    fn delete_rows(&mut self, _: &DeleteRows, _: &mut Window, cx: &mut Context<Self>) {
        let rows = self.target_rows(cx);
        let Some(&first) = rows.first() else {
            self.set_status("Select rows to delete", cx);
            return;
        };
        let count = rows.len();
        self.edit_doc(false, cx, |d| {
            d.doc.delete_rows(rows);
            d.clear_row_selection();
        });
        let remaining = self.doc(cx).rows.len();
        self.table.update(cx, TableState::clear_selection);
        if remaining > 0 {
            self.select_rows(first.min(remaining - 1)..first.min(remaining - 1) + 1, cx);
        }
        self.set_status(format!("Deleted {count} row(s)"), cx);
    }

    fn insert_column(&mut self, right: bool, cx: &mut Context<Self>) {
        let at = match self.target_column(cx) {
            Some(col_ix) if right => col_ix + 1,
            Some(col_ix) => col_ix,
            None => self.doc(cx).columns(),
        };
        self.edit_doc(true, cx, |d| {
            d.doc.insert_column(at, None);
            if at <= d.widths.len() {
                d.widths.insert(at, px(COLUMN_WIDTH));
            }
        });
        self.table.update(cx, |table, cx| {
            table.set_selected_col(at, cx);
            table.scroll_to_col(at, cx);
        });
    }

    fn insert_column_left(&mut self, _: &InsertColumnLeft, _: &mut Window, cx: &mut Context<Self>) {
        self.insert_column(false, cx);
    }

    fn insert_column_right(
        &mut self,
        _: &InsertColumnRight,
        _: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.insert_column(true, cx);
    }

    fn delete_column(&mut self, _: &DeleteColumn, _: &mut Window, cx: &mut Context<Self>) {
        let Some(col_ix) = self.target_column(cx) else {
            self.set_status("Select a column to delete", cx);
            return;
        };
        self.edit_doc(true, cx, |d| {
            d.doc.delete_column(col_ix);
            if col_ix < d.widths.len() {
                d.widths.remove(col_ix);
            }
        });
        self.table.update(cx, TableState::clear_selection);
    }

    // MARK: Render

    fn render_toolbar(&self, cx: &mut Context<Self>) -> impl IntoElement {
        // Actions are handled on the editor and act on the table's selection,
        // so the table takes focus first; with nothing focused the action
        // would not reach the editor at all.
        let table_focus = self.table.focus_handle(cx);
        let button = |id: &'static str, label: &'static str, action: Box<dyn Action>| {
            let table_focus = table_focus.clone();
            Button::new(id)
                .small()
                .label(label)
                .tooltip(label)
                .on_click(move |_, window, cx| {
                    window.focus(&table_focus, cx);
                    window.dispatch_action(action.boxed_clone(), cx);
                })
        };
        let separator = || div().w_px().h_5().bg(cx.theme().border);

        h_flex()
            .flex_wrap()
            .gap_1()
            .px_2()
            .py_1p5()
            .border_b_1()
            .border_color(cx.theme().border)
            .child(button("new", "New", Box::new(NewFile)))
            .child(button("open", "Open", Box::new(OpenFile)).icon(IconName::FolderOpen))
            .child(button("save", "Save", Box::new(SaveFile)).primary())
            .child(button("save-as", "Save As", Box::new(SaveFileAs)))
            .child(separator())
            .child(button("undo", "Undo", Box::new(Undo)).icon(IconName::Undo))
            .child(button("redo", "Redo", Box::new(Redo)).icon(IconName::Redo))
            .child(separator())
            .child(button("copy", "Copy", Box::new(CopySelection)).icon(IconName::Copy))
            .child(button("paste", "Paste", Box::new(PasteClipboard)))
            .child(separator())
            .child(button("row-above", "Row Above", Box::new(InsertRowAbove)).icon(IconName::Plus))
            .child(button("row-below", "Row Below", Box::new(InsertRowBelow)).icon(IconName::Plus))
            .child(button("del-rows", "Delete Rows", Box::new(DeleteRows)).icon(IconName::Minus))
            .child(separator())
            .child(button("col-left", "Col Left", Box::new(InsertColumnLeft)).icon(IconName::Plus))
            .child(
                button("col-right", "Col Right", Box::new(InsertColumnRight)).icon(IconName::Plus),
            )
            .child(button("del-col", "Delete Col", Box::new(DeleteColumn)).icon(IconName::Minus))
    }

    fn render_status_bar(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let doc = self.doc(cx);
        let counts = format!("{} rows × {} columns", doc.rows.len(), doc.columns());
        let separator = || div().w_px().h_4().bg(cx.theme().border);
        h_flex()
            .justify_between()
            .gap_4()
            .px_2()
            .py_0p5()
            .text_xs()
            .text_color(cx.theme().muted_foreground)
            .border_t_1()
            .border_color(cx.theme().border)
            .child(div().min_w_0().truncate().child(self.status.clone()))
            .child(
                h_flex()
                    .flex_none()
                    .gap_3()
                    .child(counts)
                    .child(separator())
                    .child(
                        h_flex().gap_1().child("Delimiter").child(
                            div().w_32().child(
                                Select::new(&self.delimiter_select)
                                    .id("delimiter")
                                    .xsmall()
                                    .menu_width(px(160.)),
                            ),
                        ),
                    )
                    .child(separator())
                    .child(
                        Checkbox::new("has-header")
                            .xsmall()
                            .label("Header row")
                            .checked(self.format.has_header)
                            .on_click(cx.listener(|this, checked: &bool, window, cx| {
                                this.set_has_header(*checked, window, cx);
                            })),
                    ),
            )
    }

    fn title(&self) -> String {
        let name = self.path.as_ref().and_then(|p| p.file_name()).map_or_else(
            || "Untitled".to_string(),
            |n| n.to_string_lossy().into_owned(),
        );
        format!("{}{} — csvdev", name, if self.dirty { " •" } else { "" })
    }
}

impl Render for CsvEditor {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        window.set_window_title(&self.title());
        let editor = cx.weak_entity();

        v_flex()
            .key_context(CONTEXT)
            .size_full()
            .bg(cx.theme().background)
            .text_color(cx.theme().foreground)
            .on_action(cx.listener(Self::new_file))
            .on_action(cx.listener(Self::open_file))
            .on_action(cx.listener(Self::save_file))
            .on_action(cx.listener(Self::save_file_as))
            .on_action(cx.listener(Self::undo))
            .on_action(cx.listener(Self::redo))
            .on_action(cx.listener(Self::copy_selection))
            .on_action(cx.listener(Self::paste_clipboard))
            .on_action(cx.listener(Self::edit_cell))
            .on_action(cx.listener(Self::clear_cells))
            .on_action(cx.listener(Self::insert_row_above))
            .on_action(cx.listener(Self::insert_row_below))
            .on_action(cx.listener(Self::delete_rows))
            .on_action(cx.listener(Self::insert_column_left))
            .on_action(cx.listener(Self::insert_column_right))
            .on_action(cx.listener(Self::delete_column))
            .child(self.render_toolbar(cx))
            .child(
                div()
                    .key_context(TABLE_CONTEXT)
                    .flex_1()
                    .min_h_0()
                    .on_action(move |_: &input::Escape, window, cx| {
                        editor
                            .update(cx, |this, cx| this.cancel_edit(window, cx))
                            .ok();
                    })
                    .child(DataTable::new(&self.table).stripe(true).bordered(false)),
            )
            .child(self.render_status_bar(cx))
    }
}
