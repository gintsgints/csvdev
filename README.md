# csvdev

A desktop CSV editor built with [GPUI Kit](https://gpui-kit.com). Open a CSV
file, set how it is delimited, and edit it as a table: change cells and column
names, insert and delete rows and columns, copy and paste rows.

## Requirements

- Rust 1.99. `rust-toolchain.toml` pins it, so rustup installs it on the first
  build.
- macOS, Windows or Linux, the platforms GPUI Kit supports. csvdev has been
  built and tested on macOS only.

## Running

```sh
cargo run                              # start with an empty table
cargo run -- samples/people.csv        # open a file
cargo build --release                  # optimized build in target/release/csvdev
```

## Using it

### File format

- **Delimiter:** comma, semicolon, tab or pipe. The delimiter is detected
  when a file is opened and can be changed in the status bar. Changing it re-splits
  the file's original text, so a file opened with the wrong delimiter can be
  fixed without damaging quoted fields.
- **Header row:** whether the first line holds the column names. Turning it
  off moves the names into the first data row; turning it on moves the first
  row back up.
- Saving writes the current delimiter and header setting and keeps the file's
  line endings (LF or CRLF). Files are read as UTF-8; a byte order mark is
  ignored.

### Editing

- Double-click a cell, or select it and press Enter or F2, to edit it. Enter
  saves and moves to the cell below; Shift+Enter starts a new line inside the
  cell; Esc cancels.
- A cell with line breaks shows them as `⏎` in the table; the line breaks are
  kept when the cell is edited and saved.
- Double-click a column header to rename the column (only while the header
  row is on).
- Backspace or Delete clears the selected cell, or every cell of the selected
  rows.
- Every change, including delimiter and header changes, can be undone and
  redone.

### Rows and columns

- Click the narrow strip at the left of a row to select it. Shift-click
  extends the selection; Cmd-click (Ctrl-click) adds or removes a row.
- The toolbar inserts rows above or below the selection, deletes the selected
  rows, inserts columns left or right of the selected cell or column, and
  deletes a column. Right-clicking the row strip offers the same commands.

### Copy and paste

- **Copy** with rows selected puts them on the clipboard in the file's
  delimiter; with a cell selected, its text; with a column selected, its
  values one per line.
- **Paste** with rows selected inserts the clipboard rows below them; with
  nothing selected, at the end of the table.
- **Paste** onto a cell writes the clipboard block starting at that cell,
  adding rows and columns as needed. A single value is pasted exactly as
  copied.
- Text containing tabs, as spreadsheets copy it, is split on tabs; other text
  is split with the file's delimiter.

### Keyboard shortcuts

On macOS use Cmd; on Windows and Linux use Ctrl.

| Shortcut | Action |
| --- | --- |
| Cmd+N | New file |
| Cmd+O | Open |
| Cmd+S / Cmd+Shift+S | Save / Save As |
| Cmd+Z / Cmd+Shift+Z | Undo / Redo |
| Cmd+C / Cmd+V | Copy / Paste |
| Enter, F2 | Edit the selected cell |
| Shift+Enter | New line inside the cell being edited |
| Backspace, Delete | Clear the selected cells |
| Cmd+Enter | Insert a row below |
| Cmd+Shift+Enter | Insert a row above |
| Cmd+Backspace | Delete the selected rows |
| Arrow keys, Home, End, Page Up/Down | Move the selection |
| Cmd+Q | Quit |

## Tests

```sh
cargo test
```

Runs the unit tests for parsing and editing (`src/csv_doc.rs`) and the UI
tests in `tests/ui.rs`. The UI tests drive the editor in a hidden window with
real clicks, keys and the clipboard, then check the table's data. They need no
display and are safe to run in CI.

### Visual tour

```sh
cargo test --test visual
```

Plays the main workflows step by step in a real window on screen and saves a
screenshot after every step. The steps check the data like the UI tests, so a
broken workflow fails the run. It is macOS only and is not part of a plain
`cargo test`.

| Variable | Effect | Default |
| --- | --- | --- |
| `CSVDEV_TEST_DELAY_MS` | Pause after each step, in milliseconds; `0` runs as fast as possible | `700` |
| `CSVDEV_SCREENSHOTS` | Directory for the screenshots | `target/visual-tour` |

```sh
CSVDEV_TEST_DELAY_MS=1500 cargo test --test visual
CSVDEV_SCREENSHOTS=/tmp/shots cargo test --test visual
```

Keep the mouse and keyboard away from the window while the tour runs: real
input reaches it and can disturb a step. Clicks and keys in the tour go
through GPUI's test input, not the operating system's.

## Known limitations

- The right-click menu appears only on the row strip, not on cells.
- The cell editor is one row tall, so editing a multi-line cell shows one of
  its lines at a time.
- Once cells have been edited, changing the delimiter re-splits the edited
  data rather than the original file text.
- Only UTF-8 files are supported; other encodings are read with replacement
  characters.

## Project layout

| Path | Contents |
| --- | --- |
| `src/csv_doc.rs` | The document model: parsing, writing, row and column edits |
| `src/table.rs` | The table delegate and in-place cell editor |
| `src/app.rs` | The editor window: toolbar, actions, clipboard, files, undo |
| `src/main.rs` | Application entry point |
| `tests/ui.rs` | Headless UI tests |
| `tests/visual.rs` | The on-screen visual tour |
| `samples/people.csv` | A sample file |
