//! A visual tour of the editor: the main workflows played step by step in a
//! real, on-screen window, with a screenshot saved after every step.
//!
//! ```sh
//! cargo test --test visual
//! CSVDEV_TEST_DELAY_MS=1500 cargo test --test visual   # slower
//! CSVDEV_TEST_DELAY_MS=0 cargo test --test visual      # as fast as possible
//! CSVDEV_SCREENSHOTS=/tmp/shots cargo test --test visual
//! ```
//!
//! Screenshots go to `target/visual-tour/` unless `CSVDEV_SCREENSHOTS` names
//! another directory. The steps also assert the document, like `tests/ui.rs`,
//! so a broken workflow fails the run. macOS only: it needs a logged-in
//! screen and is not part of a plain `cargo test`.

#[cfg(not(target_os = "macos"))]
fn main() {
    println!("visual: skipped, the visual tour needs macOS");
}

#[cfg(target_os = "macos")]
fn main() {
    tour::run();
}

#[cfg(target_os = "macos")]
mod tour {
    use std::{
        ffi::{c_char, c_void},
        path::{Path, PathBuf},
        sync::Arc,
        time::{Duration, Instant},
    };

    use csvdev::{app::CsvEditor, csv_doc::CsvDoc};
    use gpui_kit::component::table::TableSelection;
    use gpui_kit::test::TestWindowExt;
    use gpui_kit::{
        AnyWindowHandle, App, AppContext, Bounds, ClipboardItem, Entity, Focusable,
        VisualTestAppContext, Window, WindowBounds, WindowOptions, px, size,
    };

    const PEOPLE: &str = "id;name;city;note\n\
                          1;Anna;Riga;\"likes ; semicolons\"\n\
                          2;Janis;Liepaja;\n\
                          3;Marta;Cesis;\"multi\nline\"\n";

    #[link(name = "AppKit", kind = "framework")]
    unsafe extern "C" {
        fn objc_getClass(name: *const c_char) -> *mut c_void;
        fn sel_registerName(name: *const c_char) -> *mut c_void;
        fn objc_msgSend();
    }

    /// Makes this test process a regular, frontmost macOS app. GPUI does that
    /// in `Application::run`, which a test never calls; without it the window
    /// opens behind everything else and never comes forward.
    fn become_foreground_app() {
        type Send0 = unsafe extern "C" fn(*mut c_void, *mut c_void) -> *mut c_void;
        type SendI64 = unsafe extern "C" fn(*mut c_void, *mut c_void, i64) -> u8;
        type SendBool = unsafe extern "C" fn(*mut c_void, *mut c_void, u8);
        unsafe {
            let send0: Send0 = std::mem::transmute(objc_msgSend as unsafe extern "C" fn());
            let send_i64: SendI64 = std::mem::transmute(objc_msgSend as unsafe extern "C" fn());
            let send_bool: SendBool = std::mem::transmute(objc_msgSend as unsafe extern "C" fn());
            let app = send0(
                objc_getClass(c"NSApplication".as_ptr()),
                sel_registerName(c"sharedApplication".as_ptr()),
            );
            // NSApplicationActivationPolicyRegular
            send_i64(app, sel_registerName(c"setActivationPolicy:".as_ptr()), 0);
            send0(app, sel_registerName(c"finishLaunching".as_ptr()));
            send_bool(
                app,
                sel_registerName(c"activateIgnoringOtherApps:".as_ptr()),
                1,
            );
        }
    }

    /// Runs AppKit's event loop for `duration`: the window server shows the
    /// window, and the display link asks GPUI to present its latest frame.
    fn pump_run_loop(duration: Duration) {
        type SendClass = unsafe extern "C" fn(*mut c_void, *mut c_void) -> *mut c_void;
        type SendF64 = unsafe extern "C" fn(*mut c_void, *mut c_void, f64) -> *mut c_void;
        type NextEvent = unsafe extern "C" fn(
            *mut c_void,
            *mut c_void,
            u64,
            *mut c_void,
            *mut c_void,
            u8,
        ) -> *mut c_void;
        type SendObj = unsafe extern "C" fn(*mut c_void, *mut c_void, *mut c_void);

        #[link(name = "Foundation", kind = "framework")]
        unsafe extern "C" {
            static NSDefaultRunLoopMode: *mut c_void;
        }

        let end = Instant::now() + duration;
        unsafe {
            let send: SendClass = std::mem::transmute(objc_msgSend as unsafe extern "C" fn());
            let send_f64: SendF64 = std::mem::transmute(objc_msgSend as unsafe extern "C" fn());
            let next_event: NextEvent = std::mem::transmute(objc_msgSend as unsafe extern "C" fn());
            let send_obj: SendObj = std::mem::transmute(objc_msgSend as unsafe extern "C" fn());
            let app = send(
                objc_getClass(c"NSApplication".as_ptr()),
                sel_registerName(c"sharedApplication".as_ptr()),
            );
            let date_class = objc_getClass(c"NSDate".as_ptr());
            while Instant::now() < end {
                let pool = send(
                    send(
                        objc_getClass(c"NSAutoreleasePool".as_ptr()),
                        sel_registerName(c"alloc".as_ptr()),
                    ),
                    sel_registerName(c"init".as_ptr()),
                );
                let until = send_f64(
                    date_class,
                    sel_registerName(c"dateWithTimeIntervalSinceNow:".as_ptr()),
                    0.01,
                );
                let event = next_event(
                    app,
                    sel_registerName(c"nextEventMatchingMask:untilDate:inMode:dequeue:".as_ptr()),
                    u64::MAX,
                    until,
                    NSDefaultRunLoopMode,
                    1,
                );
                if !event.is_null() {
                    send_obj(app, sel_registerName(c"sendEvent:".as_ptr()), event);
                }
                send(app, sel_registerName(c"updateWindows".as_ptr()));
                send(pool, sel_registerName(c"drain".as_ptr()));
            }
        }
    }

    fn cmd(key: &str) -> String {
        format!("cmd-{key}")
    }

    fn row(cells: &[&str]) -> Vec<String> {
        cells.iter().map(|s| s.to_string()).collect()
    }

    /// One window of the tour and the bookkeeping for its screenshots.
    struct Tour<'a> {
        cx: &'a mut VisualTestAppContext,
        handle: AnyWindowHandle,
        editor: Entity<CsvEditor>,
        scenario: &'static str,
        delay: Duration,
        shots: &'a Path,
        step: &'a mut usize,
    }

    impl Tour<'_> {
        /// Performs one step in the window, then shows and records the result.
        fn step(&mut self, label: &str, f: impl FnOnce(&mut Window, &mut App)) {
            self.cx
                .update_window(self.handle, |_, window, cx| {
                    window.render_frame(cx);
                    f(window, cx);
                })
                .expect("window is open");
            self.cx.run_until_parked();
            self.show(label);
        }

        /// Draws the current state, holds it on screen and saves a screenshot.
        fn show(&mut self, label: &str) {
            *self.step += 1;
            println!("  {:02} {}: {label}", self.step, self.scenario);
            self.cx
                .update_window(self.handle, |_, window, cx| window.render_frame(cx))
                .expect("window is open");
            pump_run_loop(self.delay.max(Duration::from_millis(30)));

            let name = format!(
                "{:02}-{}-{}.png",
                self.step,
                self.scenario,
                label.replace(|c: char| !c.is_ascii_alphanumeric(), "-")
            );
            match self.cx.capture_screenshot(self.handle) {
                Ok(image) => image
                    .save(self.shots.join(&name))
                    .unwrap_or_else(|err| panic!("saving {name}: {err}")),
                Err(err) => println!("     (no screenshot: {err})"),
            }
        }

        fn doc(&self) -> CsvDoc {
            self.cx.read(|cx| self.editor.read(cx).doc(cx).clone())
        }

        fn delimiter(&self) -> u8 {
            self.cx.read(|cx| self.editor.read(cx).format().delimiter)
        }

        fn has_header(&self) -> bool {
            self.cx.read(|cx| self.editor.read(cx).format().has_header)
        }

        /// Selects through the table's API, keeping keyboard focus on it.
        fn select(&mut self, label: &str, selection: TableSelection) {
            let table = self.cx.read(|cx| self.editor.read(cx).table().clone());
            self.step(label, |window, cx| {
                let focus = table.focus_handle(cx);
                window.focus(&focus, cx);
                table.update(cx, |table, cx| table.set_selection(selection, cx));
            });
        }

        /// Picks the delimiter `steps` entries below (positive) or above the
        /// current one in the status bar dropdown.
        fn pick_delimiter(&mut self, label: &str, steps: isize) {
            self.step("open delimiter menu", |window, cx| {
                window.within("delimiter").click("input", cx)
            });
            self.step(label, |window, cx| {
                let key = if steps > 0 { "down" } else { "up" };
                for _ in 0..steps.unsigned_abs() {
                    window.press(key, cx);
                }
                window.press("enter", cx);
            });
        }

        fn close(self) {
            self.cx
                .update_window(self.handle, |_, window, _| window.remove_window())
                .ok();
            self.cx.run_until_parked();
        }
    }

    fn open<'a>(
        cx: &'a mut VisualTestAppContext,
        scenario: &'static str,
        delay: Duration,
        shots: &'a Path,
        step: &'a mut usize,
    ) -> Tour<'a> {
        let path = std::env::temp_dir().join(format!(
            "csvdev-visual-{}-{scenario}.csv",
            std::process::id()
        ));
        std::fs::write(&path, PEOPLE).expect("write temp csv");

        let (handle, editor) = cx.update(|cx| {
            let bounds = Bounds::centered(None, size(px(1100.), px(560.)), cx);
            let options = WindowOptions {
                window_bounds: Some(WindowBounds::Windowed(bounds)),
                ..Default::default()
            };
            let opened = gpui_kit::open_window(options, cx, |window, cx| {
                cx.new(|cx| CsvEditor::new(Some(path), window, cx))
            })
            .expect("open window");
            opened
        });
        become_foreground_app();
        cx.run_until_parked();

        let mut tour = Tour {
            cx,
            handle,
            editor,
            scenario,
            delay,
            shots,
            step,
        };
        tour.show("opened people.csv");
        tour
    }

    fn delimiters(tour: &mut Tour) {
        let original = tour.doc();
        assert_eq!(tour.delimiter(), b';', "semicolon detected on open");

        tour.pick_delimiter("delimiter comma", -1);
        assert_eq!(tour.delimiter(), b',');
        assert_eq!(
            tour.doc().columns(),
            1,
            "a semicolon file has one comma column"
        );

        tour.pick_delimiter("delimiter tab", 2);
        assert_eq!(tour.delimiter(), b'\t');

        tour.pick_delimiter("delimiter semicolon again", -1);
        assert_eq!(tour.delimiter(), b';');
        assert_eq!(tour.doc(), original, "switching back restores the file");
    }

    fn editing(tour: &mut Tour) {
        tour.step("double-click Anna", |window, cx| {
            window.double_click("table-cell-0:1", cx)
        });
        tour.step("type Zed and press enter", |window, cx| {
            window.input("Zed", cx);
            window.press("enter", cx);
        });
        assert_eq!(tour.doc().cell(0, 1), "Zed");

        tour.step("double-click city header", |window, cx| {
            window.double_click(("col-header", 2usize), cx)
        });
        tour.step("rename city to town", |window, cx| {
            window.input("town", cx);
            window.press("enter", cx);
        });
        assert_eq!(tour.doc().headers[2], "town");
    }

    fn rows_and_columns(tour: &mut Tour) {
        tour.step("click Janis", |window, cx| {
            window.click("table-cell-1:1", cx)
        });
        tour.step("insert row above", |window, cx| {
            window.click("row-above", cx)
        });
        assert_eq!(tour.doc().rows.len(), 4);
        assert_eq!(tour.doc().rows[1], row(&["", "", "", ""]));

        tour.step("delete the new row", |window, cx| {
            window.click("del-rows", cx)
        });
        assert_eq!(tour.doc().rows.len(), 3);

        tour.select("select a name cell", TableSelection::Cell(0, 1));
        tour.step("insert column right", |window, cx| {
            window.click("col-right", cx)
        });
        assert_eq!(tour.doc().columns(), 5);
        tour.step("delete the new column", |window, cx| {
            window.click("del-col", cx)
        });
        assert_eq!(tour.doc().columns(), 4);
    }

    fn clipboard(tour: &mut Tour) {
        tour.select("select row 1", TableSelection::Row(0));
        tour.step("copy the row", |window, cx| window.press(&cmd("c"), cx));
        tour.select("select row 3", TableSelection::Row(2));
        tour.step("paste below row 3", |window, cx| {
            window.press(&cmd("v"), cx)
        });
        assert_eq!(tour.doc().rows.len(), 4);
        assert_eq!(tour.doc().rows[3], tour.doc().rows[0]);

        tour.cx
            .write_to_clipboard(ClipboardItem::new_string("a\tb\nc\td\n".into()));
        tour.select("select Cesis", TableSelection::Cell(2, 2));
        tour.step("paste a tab separated block", |window, cx| {
            window.press(&cmd("v"), cx)
        });
        assert_eq!(tour.doc().rows[2][2..], row(&["a", "b"]));
        assert_eq!(tour.doc().rows[3][2..], row(&["c", "d"]));
    }

    fn header_and_undo(tour: &mut Tour) {
        tour.step("turn header row off", |window, cx| {
            window.click("has-header", cx)
        });
        assert!(!tour.has_header());
        assert_eq!(tour.doc().rows[0], row(&["id", "name", "city", "note"]));

        tour.step("undo", |window, cx| window.click("undo", cx));
        assert!(tour.has_header());
        assert_eq!(tour.doc().headers, row(&["id", "name", "city", "note"]));

        tour.step("redo", |window, cx| window.click("redo", cx));
        assert!(!tour.has_header());
    }

    pub fn run() {
        let delay = Duration::from_millis(
            std::env::var("CSVDEV_TEST_DELAY_MS")
                .ok()
                .and_then(|ms| ms.parse().ok())
                .unwrap_or(700),
        );
        let shots = std::env::var_os("CSVDEV_SCREENSHOTS")
            .map(PathBuf::from)
            .unwrap_or_else(|| Path::new(env!("CARGO_MANIFEST_DIR")).join("target/visual-tour"));
        std::fs::create_dir_all(&shots).expect("create screenshot directory");

        let platform = gpui_kit::platform::current_platform(false);
        let mut cx =
            VisualTestAppContext::with_asset_source(platform, Arc::new(gpui_kit::assets::Assets));
        cx.update(|cx| {
            gpui_kit::init(cx);
            csvdev::app::init(cx);
        });
        become_foreground_app();

        let scenarios: [(&'static str, fn(&mut Tour)); 5] = [
            ("delimiters", delimiters),
            ("editing", editing),
            ("rows-columns", rows_and_columns),
            ("clipboard", clipboard),
            ("header-undo", header_and_undo),
        ];
        let mut step = 0;
        for (name, scenario) in scenarios {
            println!("{name}");
            let mut tour = open(&mut cx, name, delay, &shots, &mut step);
            scenario(&mut tour);
            tour.close();
        }
        println!(
            "visual tour passed: {step} steps, screenshots in {}",
            shots.display()
        );
    }
}
