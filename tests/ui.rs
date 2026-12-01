//! UI workflows driven through the real window: clicks, keys and the clipboard.
//!
//! Run with `cargo test`. Each test opens the editor on a temporary file in a
//! headless window and checks the document the editor ends up holding.

use std::{path::PathBuf, time::Duration};

use csvdev::{
    app::CsvEditor,
    csv_doc::{CsvDoc, CsvFormat},
};
use gpui_kit::component::table::TableSelection;
use gpui_kit::test::{TestAppContextExt, TestWindowExt};
use gpui_kit::{
    AnyWindowHandle, App, AppContext, Bounds, ClipboardItem, Entity, Focusable, Point,
    TestAppContext, Window, WindowBounds, WindowOptions, px, size,
};

const PEOPLE: &str = "id;name;city;note\n\
                      1;Anna;Riga;\"likes ; semicolons\"\n\
                      2;Janis;Liepaja;\n\
                      3;Marta;Cesis;\"multi\nline\"\n";

/// A key chord with the platform's primary modifier.
fn cmd(key: &str) -> String {
    let modifier = if cfg!(target_os = "macos") {
        "cmd"
    } else {
        "ctrl"
    };
    format!("{modifier}-{key}")
}

fn temp_csv(name: &str, text: &str) -> PathBuf {
    let path = std::env::temp_dir().join(format!("csvdev-{}-{name}.csv", std::process::id()));
    std::fs::write(&path, text).expect("write temp csv");
    path
}

fn open(cx: &mut TestAppContext, name: &str, text: &str) -> (AnyWindowHandle, Entity<CsvEditor>) {
    let path = temp_csv(name, text);
    cx.update(|cx| {
        gpui_kit::init(cx);
        csvdev::app::init(cx);
        let options = WindowOptions {
            window_bounds: Some(WindowBounds::Windowed(Bounds {
                origin: Point::default(),
                size: size(px(1200.), px(700.)),
            })),
            ..Default::default()
        };
        gpui_kit::open_window(options, cx, |window, cx| {
            cx.new(|cx| CsvEditor::new(Some(path), window, cx))
        })
        .expect("open test window")
    })
}

/// Runs `f` against the window, with a fresh frame drawn first.
fn in_window<R>(
    cx: &mut TestAppContext,
    handle: AnyWindowHandle,
    f: impl FnOnce(&mut Window, &mut App) -> R,
) -> R {
    cx.update_window(handle, |_, window, cx| {
        window.render_frame(cx);
        f(window, cx)
    })
    .expect("window is open")
}

fn doc(cx: &mut TestAppContext, editor: &Entity<CsvEditor>) -> CsvDoc {
    cx.update(|cx| editor.read(cx).doc(cx).clone())
}

fn format(cx: &mut TestAppContext, editor: &Entity<CsvEditor>) -> CsvFormat {
    cx.update(|cx| editor.read(cx).format())
}

fn selection(cx: &mut TestAppContext, editor: &Entity<CsvEditor>) -> TableSelection {
    cx.update(|cx| editor.read(cx).table().read(cx).selection())
}

/// Selects through the table's own API, as clicking a row header or an
/// offscreen cell would, and keeps keyboard focus on the table.
fn select(
    cx: &mut TestAppContext,
    handle: AnyWindowHandle,
    editor: &Entity<CsvEditor>,
    selection: TableSelection,
) {
    let table = cx.update(|cx| editor.read(cx).table().clone());
    in_window(cx, handle, |window, cx| {
        let focus = table.focus_handle(cx);
        window.focus(&focus, cx);
        table.update(cx, |table, cx| table.set_selection(selection, cx));
    });
}

fn row(cells: &[&str]) -> Vec<String> {
    cells.iter().map(std::string::ToString::to_string).collect()
}

#[gpui_kit::test]
fn opening_a_file_detects_its_delimiter_and_header(cx: &mut TestAppContext) {
    let (_, editor) = open(cx, "open", PEOPLE);

    assert_eq!(format(cx, &editor).delimiter, b';');
    let doc = doc(cx, &editor);
    assert_eq!(doc.headers, row(&["id", "name", "city", "note"]));
    assert_eq!(doc.rows.len(), 3);
    assert_eq!(doc.cell(0, 3), "likes ; semicolons");
    assert_eq!(doc.cell(2, 3), "multi\nline");
}

#[gpui_kit::test]
fn double_click_edits_a_cell_and_enter_moves_down(cx: &mut TestAppContext) {
    let (handle, editor) = open(cx, "edit", PEOPLE);

    in_window(cx, handle, |window, cx| {
        window.double_click("table-cell-0:1", cx);
    });
    in_window(cx, handle, |window, cx| {
        window.input("Zed", cx);
        window.press("enter", cx);
    });

    assert_eq!(doc(cx, &editor).cell(0, 1), "Zed");
    assert!(cx.update(|cx| editor.read(cx).is_dirty()));
    assert_eq!(selection(cx, &editor), TableSelection::Cell(1, 1));
}

#[gpui_kit::test]
fn escape_cancels_a_cell_edit(cx: &mut TestAppContext) {
    let (handle, editor) = open(cx, "cancel", PEOPLE);

    in_window(cx, handle, |window, cx| {
        window.double_click("table-cell-0:1", cx);
    });
    in_window(cx, handle, |window, cx| {
        window.input("Zed", cx);
        window.press("escape", cx);
    });

    assert_eq!(doc(cx, &editor).cell(0, 1), "Anna");
    assert_eq!(cx.update(|cx| editor.read(cx).editing(cx)), None);
}

#[gpui_kit::test]
fn enter_on_a_selected_cell_starts_editing(cx: &mut TestAppContext) {
    let (handle, editor) = open(cx, "enter-edit", PEOPLE);

    in_window(cx, handle, |window, cx| window.click("table-cell-1:2", cx));
    in_window(cx, handle, |window, cx| {
        window.press("enter", cx);
        window.input("Ventspils", cx);
        window.press("enter", cx);
    });

    assert_eq!(doc(cx, &editor).cell(1, 2), "Ventspils");
}

#[gpui_kit::test]
fn double_clicking_a_header_renames_the_column(cx: &mut TestAppContext) {
    let (handle, editor) = open(cx, "rename", PEOPLE);

    in_window(cx, handle, |window, cx| {
        window.double_click(("col-header", 2usize), cx);
    });
    // The editor opens after the table's own column click has taken focus.
    cx.run_until_parked();
    in_window(cx, handle, |window, cx| {
        window.input("town", cx);
        window.press("enter", cx);
    });

    assert_eq!(doc(cx, &editor).headers[2], "town");
}

#[gpui_kit::test]
fn toolbar_inserts_and_deletes_rows_and_columns(cx: &mut TestAppContext) {
    let (handle, editor) = open(cx, "structure", PEOPLE);

    in_window(cx, handle, |window, cx| window.click("table-cell-1:1", cx));
    in_window(cx, handle, |window, cx| window.click("row-above", cx));
    let doc_now = doc(cx, &editor);
    assert_eq!(doc_now.rows.len(), 4);
    assert_eq!(doc_now.rows[1], row(&["", "", "", ""]));
    assert_eq!(doc_now.cell(2, 1), "Janis");

    in_window(cx, handle, |window, cx| window.click("del-rows", cx));
    assert_eq!(doc(cx, &editor).rows.len(), 3);
    assert_eq!(doc(cx, &editor).cell(1, 1), "Janis");

    select(cx, handle, &editor, TableSelection::Cell(0, 1));
    in_window(cx, handle, |window, cx| window.click("col-right", cx));
    let doc_now = doc(cx, &editor);
    assert_eq!(
        doc_now.headers,
        row(&["id", "name", "Column 5", "city", "note"])
    );
    assert_eq!(doc_now.cell(0, 3), "Riga");
    assert_eq!(selection(cx, &editor), TableSelection::Column(2));

    in_window(cx, handle, |window, cx| window.click("del-col", cx));
    assert_eq!(
        doc(cx, &editor).headers,
        row(&["id", "name", "city", "note"])
    );
}

#[gpui_kit::test]
fn keyboard_shortcuts_insert_delete_and_clear(cx: &mut TestAppContext) {
    let (handle, editor) = open(cx, "shortcuts", PEOPLE);

    in_window(cx, handle, |window, cx| window.click("table-cell-0:0", cx));
    in_window(cx, handle, |window, cx| window.press(&cmd("enter"), cx));
    assert_eq!(doc(cx, &editor).rows.len(), 4);
    assert_eq!(doc(cx, &editor).rows[1], row(&["", "", "", ""]));

    in_window(cx, handle, |window, cx| window.press(&cmd("backspace"), cx));
    assert_eq!(doc(cx, &editor).rows.len(), 3);

    select(cx, handle, &editor, TableSelection::Cell(1, 1));
    in_window(cx, handle, |window, cx| window.press("backspace", cx));
    assert_eq!(doc(cx, &editor).cell(1, 1), "");

    in_window(cx, handle, |window, cx| window.press(&cmd("z"), cx));
    assert_eq!(doc(cx, &editor).cell(1, 1), "Janis");
}

#[gpui_kit::test]
fn copied_rows_paste_below_the_selected_row(cx: &mut TestAppContext) {
    let (handle, editor) = open(cx, "copy-rows", PEOPLE);

    select(cx, handle, &editor, TableSelection::Row(0));
    in_window(cx, handle, |window, cx| window.press(&cmd("c"), cx));
    let copied = cx.update(|cx| cx.read_from_clipboard().and_then(|item| item.text()));
    assert_eq!(
        copied.as_deref(),
        Some("1;Anna;Riga;\"likes ; semicolons\"\n")
    );

    select(cx, handle, &editor, TableSelection::Row(2));
    in_window(cx, handle, |window, cx| window.press(&cmd("v"), cx));

    let doc = doc(cx, &editor);
    assert_eq!(doc.rows.len(), 4);
    assert_eq!(
        doc.rows[3],
        row(&["1", "Anna", "Riga", "likes ; semicolons"])
    );
}

#[gpui_kit::test]
fn tab_separated_text_pastes_as_a_block_at_the_cell(cx: &mut TestAppContext) {
    let (handle, editor) = open(cx, "paste-block", PEOPLE);

    cx.update(|cx| cx.write_to_clipboard(ClipboardItem::new_string("a\tb\nc\td\n".into())));
    select(cx, handle, &editor, TableSelection::Cell(2, 2));
    in_window(cx, handle, |window, cx| window.press(&cmd("v"), cx));

    let doc = doc(cx, &editor);
    assert_eq!(doc.rows.len(), 4);
    assert_eq!(doc.rows[2], row(&["3", "Marta", "a", "b"]));
    assert_eq!(doc.rows[3], row(&["", "", "c", "d"]));
}

#[gpui_kit::test]
fn a_single_pasted_value_goes_into_the_cell_verbatim(cx: &mut TestAppContext) {
    let (handle, editor) = open(cx, "paste-value", PEOPLE);

    cx.update(|cx| cx.write_to_clipboard(ClipboardItem::new_string("\"quoted\"".into())));
    select(cx, handle, &editor, TableSelection::Cell(0, 1));
    in_window(cx, handle, |window, cx| window.press(&cmd("v"), cx));

    assert_eq!(doc(cx, &editor).cell(0, 1), "\"quoted\"");
}

/// Picks the delimiter `steps` entries below (positive) or above the current
/// one in the toolbar's dropdown.
async fn pick_delimiter(cx: &mut TestAppContext, handle: AnyWindowHandle, steps: isize) {
    in_window(cx, handle, |window, cx| {
        window.within("delimiter").click("input", cx);
        let key = if steps > 0 { "down" } else { "up" };
        for _ in 0..steps.unsigned_abs() {
            window.press(key, cx);
        }
        window.press("enter", cx);
    });
    // Select commits through `defer_in` after the key dispatch returns.
    cx.wait_for(handle, Duration::from_millis(500), |window, _| {
        window.find("delimiter").expanded() == Some(false)
    })
    .await;
    cx.run_until_parked();
}

#[gpui_kit::test]
async fn switching_delimiters_resplits_the_original_text(cx: &mut TestAppContext) {
    let (handle, editor) = open(cx, "delimiters", PEOPLE);
    let original = doc(cx, &editor);

    // Semicolon -> Comma: the file no longer splits into columns.
    pick_delimiter(cx, handle, -1).await;
    assert_eq!(format(cx, &editor).delimiter, b',');
    assert_eq!(doc(cx, &editor).columns(), 1);

    // Comma -> Tab -> Semicolon: back to the file as it was opened, quoted
    // fields and the multi-line cell included.
    pick_delimiter(cx, handle, 2).await;
    assert_eq!(format(cx, &editor).delimiter, b'\t');
    pick_delimiter(cx, handle, -1).await;
    assert_eq!(format(cx, &editor).delimiter, b';');
    assert_eq!(doc(cx, &editor), original);
}

#[gpui_kit::test]
fn header_toggle_moves_the_header_row_and_undo_restores_it(cx: &mut TestAppContext) {
    let (handle, editor) = open(cx, "header", PEOPLE);

    in_window(cx, handle, |window, cx| window.click("has-header", cx));
    assert!(!format(cx, &editor).has_header);
    let doc_now = doc(cx, &editor);
    assert_eq!(doc_now.rows[0], row(&["id", "name", "city", "note"]));
    assert_eq!(doc_now.headers[0], "Column 1");

    in_window(cx, handle, |window, cx| window.click("undo", cx));
    assert!(format(cx, &editor).has_header);
    assert_eq!(
        doc(cx, &editor).headers,
        row(&["id", "name", "city", "note"])
    );
    assert_eq!(doc(cx, &editor).rows.len(), 3);

    in_window(cx, handle, |window, cx| window.click("redo", cx));
    assert!(!format(cx, &editor).has_header);
    assert_eq!(doc(cx, &editor).rows.len(), 4);
}

#[gpui_kit::test]
fn renaming_needs_a_header_row(cx: &mut TestAppContext) {
    let (handle, editor) = open(cx, "rename-no-header", PEOPLE);

    in_window(cx, handle, |window, cx| window.click("has-header", cx));
    in_window(cx, handle, |window, cx| {
        window.double_click(("col-header", 0usize), cx);
    });
    cx.run_until_parked();

    assert_eq!(cx.update(|cx| editor.read(cx).editing(cx)), None);
}

#[gpui_kit::test]
fn editing_a_multi_line_cell_keeps_its_line_breaks(cx: &mut TestAppContext) {
    let (handle, editor) = open(cx, "multiline-keep", PEOPLE);

    in_window(cx, handle, |window, cx| {
        window.double_click("table-cell-2:3", cx);
    });
    in_window(cx, handle, |window, cx| window.press("enter", cx));

    assert_eq!(doc(cx, &editor).cell(2, 3), "multi\nline");
    assert_eq!(cx.update(|cx| editor.read(cx).editing(cx)), None);
}

#[gpui_kit::test]
fn shift_enter_adds_a_line_break_to_a_cell(cx: &mut TestAppContext) {
    let (handle, editor) = open(cx, "multiline-add", PEOPLE);

    in_window(cx, handle, |window, cx| {
        window.double_click("table-cell-1:3", cx);
    });
    in_window(cx, handle, |window, cx| {
        window.input("first", cx);
        window.press("shift-enter", cx);
        window.input("second", cx);
        window.press("enter", cx);
    });

    assert_eq!(doc(cx, &editor).cell(1, 3), "first\nsecond");
    let saved = doc(cx, &editor)
        .serialize(format(cx, &editor))
        .expect("serialize");
    assert!(
        saved.contains("2;Janis;Liepaja;\"first\nsecond\"\n"),
        "{saved}"
    );
}
