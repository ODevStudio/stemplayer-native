use slint::platform::software_renderer::{MinimalSoftwareWindow, RepaintBufferType};
use slint::platform::{Platform, PlatformError, WindowAdapter};
use slint::{ComponentHandle, ModelRc, PhysicalSize, Rgb8Pixel, VecModel};
use std::cell::{Cell, RefCell};
use std::rc::Rc;

slint::slint! {
    import { Palette } from "std-widgets.slint";
    import { PlaylistAction, PlaylistPanel, PlaylistRow } from "../ui/chrome.slint";

    export component PlaylistScrollWindow inherits Window {
        preferred-width: 320px;
        preferred-height: 220px;
        in property <[PlaylistRow]> items;
        in-out property <int> selected-index: -1;
        in-out property <bool> expanded: true;
        in-out property <bool> finding: false;
        out property <color> selected-color: Palette.selection-background;
        callback selected(int, bool, bool);
        callback navigated(int, bool, bool);
        callback activated(int);
        callback remove-selected();
        callback command(PlaylistAction);
        callback context-selected(int);
        callback find-track(string, int) -> bool;

        if root.items.length > 0: PlaylistPanel {
            width: parent.width;
            height: parent.height;
            items: root.items;
            selected-index <=> root.selected-index;
            expanded <=> root.expanded;
            finding <=> root.finding;
            command(action) => { root.command(action); }
            context-selected(index) => { root.context-selected(index); }
            selected-paths => { "first.flac\nsecond.opus" }
            find-track(text, step) => { root.find-track(text, step) }
            selected(index, control, shift) => { root.selected(index, control, shift); }
            navigated(index, control, shift) => { root.navigated(index, control, shift); }
            activated(index) => { root.activated(index); }
            remove-selected => { root.remove-selected(); }
        }
    }
}

struct TestPlatform(Rc<MinimalSoftwareWindow>, Rc<RefCell<String>>);

impl Platform for TestPlatform {
    fn create_window_adapter(&self) -> Result<Rc<dyn WindowAdapter>, PlatformError> {
        Ok(self.0.clone())
    }

    fn set_clipboard_text(&self, text: &str, _: slint::platform::Clipboard) {
        *self.1.borrow_mut() = text.to_owned();
    }
}

type Clipboard = Rc<RefCell<String>>;

fn test_window() -> (Rc<MinimalSoftwareWindow>, PlaylistScrollWindow, Clipboard) {
    let window = MinimalSoftwareWindow::new(RepaintBufferType::NewBuffer);
    let clipboard = Rc::new(RefCell::new(String::new()));
    slint::platform::set_platform(Box::new(TestPlatform(
        Rc::clone(&window),
        clipboard.clone(),
    )))
    .unwrap();
    let app = PlaylistScrollWindow::new().unwrap();
    (window, app, clipboard)
}

#[test]
fn selected_row_is_visible_after_restore_import_resize_and_expansion() {
    let (window, app, _) = test_window();
    app.set_items(rows(100, 80));
    app.set_selected_index(80);
    app.show().unwrap();
    let restored_row_top = selected_row_top(&app, &window, 320, 220).unwrap();

    app.set_items(rows(100, 79));
    app.set_selected_index(79);
    assert_eq!(
        selected_row_top(&app, &window, 320, 220),
        Some(restored_row_top - 28)
    );

    app.set_items(rows(120, 100));
    app.set_selected_index(100);
    assert!(selected_row_top(&app, &window, 320, 220).is_some());
    assert!(selected_row_top(&app, &window, 180, 100).is_some());

    app.set_expanded(false);
    assert!(selected_row_top(&app, &window, 320, 220).is_none());
    app.set_expanded(true);
    assert!(selected_row_top(&app, &window, 320, 220).is_some());

    app.set_items(rows(120, 0));
    app.set_selected_index(0);
    assert!(selected_row_top(&app, &window, 320, 220).is_some());
    keyboard_navigation_uses_the_playlist_callbacks(&app);
}

#[test]
fn playlist_menu_and_search() {
    use slint::platform::{Key, PointerEventButton, WindowEvent};
    let (window, app, clipboard) = test_window();
    let commands = Rc::new(RefCell::new(Vec::new()));
    let recorded = commands.clone();
    app.on_command(move |command| recorded.borrow_mut().push(command));
    let weak = app.as_weak();
    app.on_context_selected(move |index| weak.unwrap().set_selected_index(index));
    app.set_items(rows(5, 1));
    app.set_selected_index(0);
    app.show().unwrap();
    let draw = || {
        render(&app, &window, 560, 400);
    };
    draw();
    let position = slint::LogicalPosition::new(38.0, 76.0);
    let button = PointerEventButton::Right;
    app.window()
        .dispatch_event(WindowEvent::PointerPressed { position, button });
    app.window()
        .dispatch_event(WindowEvent::PointerReleased { position, button });
    draw();
    assert_eq!(app.get_selected_index(), 1);
    press_key(app.window(), Key::DownArrow);
    press_key(app.window(), Key::DownArrow);
    press_key(app.window(), Key::Return);
    draw();
    assert_eq!(*commands.borrow(), [PlaylistAction::PlayNext]);
    press_key(app.window(), Key::Menu);
    draw();
    press_key(app.window(), Key::UpArrow);
    press_key(app.window(), Key::Return);
    draw();
    assert_eq!(commands.borrow().last(), Some(&PlaylistAction::Properties));
    app.window().dispatch_event(WindowEvent::KeyPressed {
        text: Key::Shift.into(),
    });
    press_key(app.window(), Key::F10);
    app.window().dispatch_event(WindowEvent::KeyReleased {
        text: Key::Shift.into(),
    });
    draw();
    for _ in 0..4 {
        press_key(app.window(), Key::DownArrow);
    }
    press_key(app.window(), Key::Return);
    draw();
    assert_eq!(commands.borrow().last(), Some(&PlaylistAction::Reveal));
    app.window().dispatch_event(WindowEvent::KeyPressed {
        text: Key::Control.into(),
    });
    app.window()
        .dispatch_event(WindowEvent::KeyPressed { text: "c".into() });
    app.window()
        .dispatch_event(WindowEvent::KeyReleased { text: "c".into() });
    app.window().dispatch_event(WindowEvent::KeyReleased {
        text: Key::Control.into(),
    });
    assert_eq!(*clipboard.borrow(), "first.flac\nsecond.opus");

    let searches = Rc::new(RefCell::new(Vec::new()));
    let recorded = searches.clone();
    app.on_find_track(move |query, step| {
        recorded.borrow_mut().push((query.to_string(), step));
        true
    });
    app.set_finding(true);
    draw();
    app.window()
        .dispatch_event(WindowEvent::KeyPressed { text: "p".into() });
    app.window()
        .dispatch_event(WindowEvent::KeyReleased { text: "p".into() });
    press_key(app.window(), Key::Return);
    assert_eq!(
        *searches.borrow(),
        [("p".to_owned(), 0), ("p".to_owned(), 1)]
    );
    press_key(app.window(), Key::Escape);
    draw();
    assert!(!app.get_finding());
}

fn keyboard_navigation_uses_the_playlist_callbacks(app: &PlaylistScrollWindow) {
    use slint::platform::{Key, PointerEventButton, WindowEvent};

    let navigation = Rc::new(RefCell::new(Vec::new()));
    let recorded = Rc::clone(&navigation);
    let weak = app.as_weak();
    app.on_navigated(move |index, control, shift| {
        recorded.borrow_mut().push((index, control, shift));
        weak.unwrap().set_selected_index(index);
    });
    let selection = Rc::new(RefCell::new(Vec::new()));
    let recorded = Rc::clone(&selection);
    app.on_selected(move |index, control, shift| {
        recorded.borrow_mut().push((index, control, shift));
    });
    let activated = Rc::new(Cell::new(-1));
    let recorded = Rc::clone(&activated);
    app.on_activated(move |index| recorded.set(index));
    let removals = Rc::new(Cell::new(0));
    let recorded = Rc::clone(&removals);
    app.on_remove_selected(move || recorded.set(recorded.get() + 1));

    let position = slint::LogicalPosition::new(12.0, 45.0);
    app.window().dispatch_event(WindowEvent::PointerPressed {
        position,
        button: PointerEventButton::Left,
    });
    app.window().dispatch_event(WindowEvent::PointerReleased {
        position,
        button: PointerEventButton::Left,
    });
    selection.borrow_mut().clear();
    press_key(app.window(), Key::DownArrow);
    app.window().dispatch_event(WindowEvent::KeyPressed {
        text: Key::Shift.into(),
    });
    press_key(app.window(), Key::DownArrow);
    app.window().dispatch_event(WindowEvent::KeyReleased {
        text: Key::Shift.into(),
    });
    app.window().dispatch_event(WindowEvent::KeyPressed {
        text: Key::Control.into(),
    });
    press_key(app.window(), Key::Home);
    press_key(app.window(), Key::Space);
    app.window().dispatch_event(WindowEvent::KeyReleased {
        text: Key::Control.into(),
    });
    press_key(app.window(), Key::End);
    press_key(app.window(), Key::Return);
    press_key(app.window(), Key::Delete);

    assert_eq!(
        *navigation.borrow(),
        [
            (1, false, false),
            (2, false, true),
            (0, true, false),
            (119, false, false)
        ]
    );
    assert_eq!(*selection.borrow(), [(0, true, false)]);
    assert_eq!(activated.get(), 119);
    assert_eq!(removals.get(), 1);
}

fn press_key(window: &slint::Window, key: slint::platform::Key) {
    let text: slint::SharedString = key.into();
    window.dispatch_event(slint::platform::WindowEvent::KeyPressed { text: text.clone() });
    window.dispatch_event(slint::platform::WindowEvent::KeyReleased { text });
}

fn rows(count: usize, selected: usize) -> ModelRc<PlaylistRow> {
    ModelRc::new(VecModel::from(
        (0..count)
            .map(|index| PlaylistRow {
                label: format!("Track {index}").into(),
                selected: index == selected,
                queue_position: 0,
            })
            .collect::<Vec<_>>(),
    ))
}

fn render(
    app: &PlaylistScrollWindow,
    window: &MinimalSoftwareWindow,
    width: u32,
    height: u32,
) -> Vec<Rgb8Pixel> {
    window.set_size(PhysicalSize::new(width, height));
    app.window().request_redraw();
    let mut pixels = vec![Rgb8Pixel::default(); (width * height) as usize];
    for _ in 0..2 {
        slint::platform::update_timers_and_animations();
        window.draw_if_needed(|renderer| {
            renderer.render(&mut pixels, width as usize);
        });
    }
    pixels
}

fn selected_row_top(
    app: &PlaylistScrollWindow,
    window: &MinimalSoftwareWindow,
    width: u32,
    height: u32,
) -> Option<usize> {
    let pixels = render(app, window, width, height);
    let color = app.get_selected_color().to_argb_u8();
    let selected = Rgb8Pixel::new(color.red, color.green, color.blue);
    let selected_rows = pixels
        .chunks_exact(width as usize)
        .enumerate()
        .skip(34)
        .filter(|(_, row)| row[5] == selected)
        .map(|(index, _)| index)
        .collect::<Vec<_>>();
    assert!(
        selected_rows.is_empty() || selected_rows.len() >= 27,
        "Selected row is clipped: {selected_rows:?}"
    );
    (selected_rows.len() >= 27).then(|| selected_rows[0])
}
