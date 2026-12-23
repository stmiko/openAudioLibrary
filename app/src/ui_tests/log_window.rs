//! Log window: following, scrolling, filters, copying and window level.

use super::*;

#[test]
fn mouse_wheel_scrolls_the_log_and_stops_following() {
    let ctx = log_context();
    let mut book = long_logbook();
    assert!(book.follow);
    scroll_log(&ctx, &mut book, 0.0, true);
    assert!(!book.follow);
    assert!(book.follow_paused_at.is_some());
}

#[test]
fn log_keeps_following_without_scrolling() {
    let ctx = log_context();
    let mut book = long_logbook();
    scroll_log(&ctx, &mut book, 0.0, false);
    assert!(book.follow);
}

#[test]
fn follow_returns_after_ten_idle_seconds() {
    let ctx = log_context();
    let mut book = long_logbook();
    scroll_log(&ctx, &mut book, 0.0, true);
    let last = book.follow_paused_at.unwrap();
    log_frame(&ctx, &mut book, last + 9.9, Vec::new());
    assert!(!book.follow);
    log_frame(&ctx, &mut book, last + 10.0, Vec::new());
    assert!(book.follow);
    assert_eq!(book.follow_paused_at, None);
}

#[test]
fn operating_the_log_restarts_the_idle_time() {
    let ctx = log_context();
    let mut book = long_logbook();
    scroll_log(&ctx, &mut book, 0.0, true);
    let last = book.follow_paused_at.unwrap();
    log_frame(&ctx, &mut book, last + 5.0, vec![wheel_down()]);
    log_frame(&ctx, &mut book, last + 12.0, Vec::new());
    assert!(!book.follow);
    let press = |pressed| egui::Event::PointerButton {
        pos: LOG_CENTER,
        button: egui::PointerButton::Primary,
        pressed,
        modifiers: egui::Modifiers::NONE,
    };
    log_frame(&ctx, &mut book, last + 13.0, vec![press(true)]);
    log_frame(&ctx, &mut book, last + 13.1, vec![press(false)]);
    log_frame(&ctx, &mut book, last + 22.9, Vec::new());
    assert!(!book.follow);
    log_frame(&ctx, &mut book, last + 23.1, Vec::new());
    assert!(book.follow);
}

#[test]
fn follow_switched_off_by_hand_stays_off() {
    let ctx = log_context();
    let mut book = long_logbook();
    book.follow = false;
    log_frame(&ctx, &mut book, 0.0, Vec::new());
    log_frame(&ctx, &mut book, 60.0, Vec::new());
    assert!(!book.follow);
    assert_eq!(book.follow_paused_at, None);
}

#[test]
fn log_view_shows_newest_first_and_follows_filters() {
    let ctx = egui::Context::default();
    AudioLibraryApp::configure_style(&ctx);
    let mut book = app_log::Logbook::new();
    book.push(log_entry(
        app_log::Level::Info,
        app_log::Area::Recording,
        "Recording finished",
    ));
    book.push(log_entry(
        app_log::Level::Debug,
        app_log::Area::Recognition,
        "Track boundary start",
    ));
    let render = |book: &mut app_log::Logbook| {
        let input = egui::RawInput {
            screen_rect: Some(egui::Rect::from_min_size(
                egui::Pos2::ZERO,
                egui::vec2(900.0, 400.0),
            )),
            ..Default::default()
        };
        let output = ctx.run_ui(input, |ui| {
            egui::CentralPanel::default().show(ui, |ui| AudioLibraryApp::render_log(ui, book));
        });
        let texts = shown_texts(&output);
        discard_output(output);
        let row = |needle: &str| {
            texts
                .iter()
                .flat_map(|text| text.lines())
                .position(|text| text.contains(needle))
        };
        (row("Recording finished"), row("Track boundary start"))
    };
    let (older, newer) = render(&mut book);
    // The last added message is at the top.
    assert!(newer.zip(older).is_some_and(|(newer, older)| newer < older));
    book.show_debug = false;
    let (older, newer) = render(&mut book);
    assert!(older.is_some() && newer.is_none());
    book.show_debug = true;
    book.area = Some(app_log::Area::Recognition);
    let (older, newer) = render(&mut book);
    assert!(older.is_none() && newer.is_some());
    book.area = None;
    book.clear();
    assert_eq!(render(&mut book), (None, None));
}

#[test]
fn long_log_messages_wrap_at_the_window_width() {
    let ctx = egui::Context::default();
    AudioLibraryApp::configure_style(&ctx);
    let mut book = app_log::Logbook::new();
    let path = "C:\\Music\\".to_owned() + &"Folder".repeat(40) + "\\Track.wav";
    book.push(log_entry(
        app_log::Level::Info,
        app_log::Area::Output,
        &format!("Converted: {path} and a few more words after it"),
    ));
    let width = 420.0;
    let output = ctx.run_ui(
        egui::RawInput {
            screen_rect: Some(egui::Rect::from_min_size(
                egui::Pos2::ZERO,
                egui::vec2(width, 400.0),
            )),
            ..Default::default()
        },
        |ui| {
            egui::CentralPanel::default().show(ui, |ui| AudioLibraryApp::render_log(ui, &mut book));
        },
    );
    fn find(shape: &egui::Shape, found: &mut Vec<std::sync::Arc<egui::Galley>>) {
        match shape {
            egui::Shape::Text(text) if text.galley.text().contains("Converted") => {
                found.push(text.galley.clone());
            }
            egui::Shape::Vec(shapes) => shapes.iter().for_each(|shape| find(shape, found)),
            _ => {}
        }
    }
    let mut galleys = Vec::new();
    for clipped in &output.shapes {
        find(&clipped.shape, &mut galleys);
    }
    discard_output(output);
    let galley = galleys.first().expect("the message is shown");
    // The path without spaces also breaks over; nothing reaches over the edge.
    assert!(galley.rows.len() >= 3, "{} rows", galley.rows.len());
    assert!(galley.size().x <= width, "width {}", galley.size().x);
}

#[test]
fn log_pin_switches_window_level_in_both_directions() {
    let ctx = egui::Context::default();
    AudioLibraryApp::configure_style(&ctx);
    let mut pinned = false;
    let render = |pinned: &mut bool, events| {
        let mut output = ctx.run_ui(
            egui::RawInput {
                screen_rect: Some(egui::Rect::from_min_size(
                    egui::Pos2::ZERO,
                    egui::vec2(900.0, 400.0),
                )),
                events,
                ..Default::default()
            },
            |ui| {
                AudioLibraryApp::render_log_title_bar(ui, pinned, |pinned| {
                    if pinned {
                        egui::WindowLevel::AlwaysOnTop
                    } else {
                        egui::WindowLevel::Normal
                    }
                });
            },
        );
        output.textures_delta.clear();
        output
    };
    let first = render(&mut pinned, Vec::new());
    let position = first
        .shapes
        .iter()
        .find_map(|shape| match &shape.shape {
            egui::Shape::Text(text) if [crate::icon::PIN, "•"].contains(&text.galley.text()) => {
                Some(text.pos + text.galley.size() / 2.0)
            }
            _ => None,
        })
        .unwrap();
    for expected in [egui::WindowLevel::AlwaysOnTop, egui::WindowLevel::Normal] {
        let mut events = vec![egui::Event::PointerMoved(position)];
        events.extend([true, false].map(|pressed| egui::Event::PointerButton {
            pos: position,
            button: egui::PointerButton::Primary,
            pressed,
            modifiers: egui::Modifiers::NONE,
        }));
        let output = render(&mut pinned, events);
        assert_eq!(pinned, expected == egui::WindowLevel::AlwaysOnTop);
        assert!(output.viewport_output.values().any(|viewport| {
                viewport.commands.iter().any(|command| {
                    matches!(command, egui::ViewportCommand::WindowLevel(level) if *level == expected)
                })
            }));
    }
}

#[test]
fn log_secondary_click_copies_selection_once() {
    let ctx = egui::Context::default();
    AudioLibraryApp::configure_style(&ctx);
    let mut book = app_log::Logbook::new();
    book.push(log_entry(
        app_log::Level::Info,
        app_log::Area::App,
        "Check entries",
    ));
    let render = |book: &mut app_log::Logbook, events| {
        let mut output = ctx.run_ui(
            egui::RawInput {
                screen_rect: Some(egui::Rect::from_min_size(
                    egui::Pos2::ZERO,
                    egui::vec2(900.0, 400.0),
                )),
                events,
                ..Default::default()
            },
            |ui| {
                egui::CentralPanel::default().show(ui, |ui| AudioLibraryApp::render_log(ui, book));
            },
        );
        output.textures_delta.clear();
        output
    };
    let first = render(&mut book, Vec::new());
    let position = first
        .shapes
        .iter()
        .find_map(|shape| match &shape.shape {
            egui::Shape::Text(text) if text.galley.text().contains("Check entries") => {
                Some(text.pos + egui::vec2(5.0, text.galley.size().y / 2.0))
            }
            _ => None,
        })
        .unwrap();
    let click = |button| {
        let mut events = vec![egui::Event::PointerMoved(position)];
        events.extend([true, false].map(|pressed| egui::Event::PointerButton {
            pos: position,
            button,
            pressed,
            modifiers: egui::Modifiers::NONE,
        }));
        events
    };
    let _ = render(&mut book, click(egui::PointerButton::Primary));
    let _ = render(
        &mut book,
        vec![egui::Event::Key {
            key: egui::Key::A,
            physical_key: None,
            pressed: true,
            repeat: false,
            modifiers: egui::Modifiers::COMMAND,
        }],
    );
    let expected = book.visible_text(app_log::local_clock);
    book.push(log_entry(
        app_log::Level::Info,
        app_log::Area::App,
        "Newly arrived message",
    ));
    // With a real mouse, pressing and letting go arrive in separate frames; egui resets
    // the selection when pressing.
    let [press, release] = click(egui::PointerButton::Secondary)
        .into_iter()
        .partition::<Vec<_>, _>(|event| {
            !matches!(event, egui::Event::PointerButton { pressed: false, .. })
        })
        .into();
    let pressed = render(&mut book, press);
    let copy = render(&mut book, release);
    assert!([pressed, copy].iter().any(|output| output
        .platform_output
        .commands
        .contains(&egui::OutputCommand::CopyText(expected.clone()))));
    let repeat = render(&mut book, click(egui::PointerButton::Secondary));
    assert!(!repeat
        .platform_output
        .commands
        .iter()
        .any(|command| matches!(command, egui::OutputCommand::CopyText(_))));
    assert!(shown_texts(&repeat)
        .iter()
        .any(|text| text.contains("Newly arrived message")));
}

#[test]
fn open_log_window_shows_messages_from_other_threads() {
    let ctx = egui::Context::default();
    AudioLibraryApp::configure_style(&ctx);
    let mut app = AudioLibraryApp::new(Some(PathBuf::from("unused.png")));
    let (sender, receiver) = std::sync::mpsc::channel();
    app.logbook.attach(receiver);
    app.logbook.open = true;
    std::thread::spawn(move || {
        sender
            .send(log_entry(
                app_log::Level::Info,
                app_log::Area::Output,
                "Message from a worker thread",
            ))
            .unwrap();
    })
    .join()
    .unwrap();
    let input = egui::RawInput {
        screen_rect: Some(egui::Rect::from_min_size(
            egui::Pos2::ZERO,
            egui::vec2(1400.0, 900.0),
        )),
        ..Default::default()
    };
    let mut frame = eframe::Frame::_new_kittest();
    // Without renderers for more windows, egui embeds the log as a window; a new window
    // remains invisible in the first image as long as egui measures its size.
    let mut texts = Vec::new();
    for _ in 0..2 {
        let output = ctx.run_ui(input.clone(), |ui| {
            // Same order as eframe: the logic runs right before every ui pass.
            eframe::App::logic(&mut app, &ui.ctx().clone(), &mut frame);
            eframe::App::ui(&mut app, ui, &mut frame);
        });
        texts = shown_texts(&output);
        discard_output(output);
    }
    assert_eq!(app.logbook.len(), 1);
    assert!(app.logbook.open);
    assert!(
        texts
            .iter()
            .any(|text| text.contains("Message from a worker thread")),
        "{texts:?}"
    );
}
