// SPDX-License-Identifier: MPL-2.0
// Adapted from Hermes Browser / Talaria, Copyright Kayk Caputo and contributors.
#[path = "quick_commands.rs"]
mod quick_commands;
use std::cell::{Cell, RefCell};
use std::collections::HashSet;
use std::rc::Rc;
use crate::{AddressSuggestion, BrowserTab, ChromeTheme, MainWindow, WebViewPointerButton};
use slint::winit_030::{EventResult, WinitWindowAccessor, winit};
use slint::{ComponentHandle, Image, Model, ModelRc, Rgba8Pixel, SharedPixelBuffer, VecModel};
use talaria_core::{BrowserCommand, BrowserController, BrowserEvent, CompositionState, ImeInput,
    KeyLocation, KeyState, KeyboardInput, KeyboardModifiers, LoadState, PageIcon, PointerButton,
    PointerButtonAction, TabId};
use winit::event::{ElementState, Ime, WindowEvent};
use winit::keyboard::{Key, KeyLocation as WinitKeyLocation, ModifiersState, PhysicalKey};

fn sync_bookmark_state(window: &MainWindow) {
    window.set_is_bookmarked(window.get_bookmarks().iter()
        .any(|bookmark| bookmark.address == window.get_committed_address()));
}

pub fn sync_ui(window: &MainWindow, controller: &BrowserController) {
    let state = controller.active_state();
    if window.get_page_fullscreen() != state.fullscreen() {
        window.set_page_fullscreen(state.fullscreen());
        window
            .window()
            .set_fullscreen(state.fullscreen() || window.get_user_fullscreen());
    }
    window.set_page_title(super::safe_title(state.page_title()).into());
    // The controller may expose the requested address before load completion.
    // Present its URL scheme and host only; never infer TLS or isolation status.
    let address = super::fixture_address(state.url()).ok();
    window.set_site_host(address.as_ref().and_then(|url| url.host_str()).unwrap_or("").into());
    window.set_site_https(address.as_ref().is_some_and(|url| url.scheme() == "https"));
    if window.get_committed_address() != state.url()
        || window.get_displayed_tab() != controller.active_tab_id().value().to_string()
    {
        window.invoke_address_edited("".into());
        window.set_web_view_visible(false);
        window.set_web_view_texture(Image::default());
        window.set_address(state.url().into());
        window.set_committed_address(state.url().into());
        window.set_displayed_tab(controller.active_tab_id().value().to_string().into());
        sync_bookmark_state(window);
    }
    window.set_is_new_tab(state.url().is_empty());
    window.set_blocked_requests(i32::try_from(state.blocked_requests()).unwrap_or(i32::MAX));
    window.set_can_go_back(state.can_go_back());
    window.set_can_go_forward(state.can_go_forward());
    window.set_is_loading(matches!(state.load_state(), LoadState::Loading));
    if state.url().is_empty() || matches!(state.load_state(), LoadState::Failed { .. }) {
        window.set_web_view_visible(false);
        window.set_web_view_texture(Image::default());
    }

    let active_tab_id = controller.active_tab_id();
    let mut active_tab_index = 0;
    let tabs = controller
        .tabs()
        .enumerate()
        .map(|(index, tab)| {
            let state = tab.state();
            if tab.id() == active_tab_id {
                active_tab_index = index;
            }
            let (icon, has_icon) = match state.page_icon() {
                Some(icon) => (slint_image_from_page_icon(icon), true),
                None => (Image::default(), false),
            };

            BrowserTab {
                title: super::safe_title(state.page_title()).into(),
                pinned: tab.pinned(),
                media_playing: state.media_playing(),
                media_muted: state.media_muted(),
                icon,
                has_icon,
                active: tab.id() == active_tab_id,
                loading: matches!(state.load_state(), LoadState::Loading),
            }
        })
        .collect::<Vec<_>>();
    window.set_pinned_tabs(i32::try_from(controller.pinned_tabs()).unwrap_or(i32::MAX));
    window.set_tabs(ModelRc::new(VecModel::from(tabs)));
    window.set_active_tab_index(i32::try_from(active_tab_index).unwrap_or(i32::MAX));
    window.invoke_reveal_active_tab();

    let content_message = match state.load_state() {
        LoadState::Failed { message } => message.as_str(),
        _ if state.url().is_empty() => "",
        LoadState::Idle => "",
        LoadState::Loading => "The page is loading.",
        LoadState::Loaded => "",
    };
    window.set_content_message(content_message.into());
}

fn slint_image_from_page_icon(icon: &PageIcon) -> Image {
    let mut pixel_buffer = SharedPixelBuffer::<Rgba8Pixel>::new(icon.width(), icon.height());
    pixel_buffer.make_mut_bytes().copy_from_slice(icon.rgba());
    Image::from_rgba8(pixel_buffer)
}

fn pointer_button_from_ui(button: WebViewPointerButton) -> PointerButton {
    match button {
        WebViewPointerButton::Left => PointerButton::Left,
        WebViewPointerButton::Middle => PointerButton::Middle,
        WebViewPointerButton::Right => PointerButton::Right,
        WebViewPointerButton::Other => PointerButton::Other,
    }
}

pub fn connect_ui_callbacks(
    window: &MainWindow,
    controller: Rc<RefCell<BrowserController>>,
    web_view_focused: Rc<Cell<bool>>,
) {
    let navigate_controller = Rc::clone(&controller);
    let navigate_window = window.as_weak();
    window.on_navigate(move |address| {
        let result = super::fixture_address(address.as_str())
            .and_then(|url| navigate_controller.borrow_mut().queue_navigation(url.as_str()).map_err(|e| e.to_string()));
        let Some(window) = navigate_window.upgrade() else {
            return;
        };

        let navigated = result.is_ok();
        if let Err(error) = result {
            let tab_id = navigate_controller.borrow().active_tab_id();
            navigate_controller.borrow_mut().handle_event(
                tab_id,
                BrowserEvent::LoadStateChanged {
                    state: LoadState::Failed {
                        message: error.to_string(),
                    },
                },
            );
        }
        sync_ui(&window, &navigate_controller.borrow());
        if navigated {
            window.invoke_focus_web_content();
        }
        window.window().request_redraw();
    });

    let suggestion_controller = Rc::clone(&controller);
    let suggestion_window = window.as_weak();
    window.on_address_edited(move |input| {
        let Some(window) = suggestion_window.upgrade() else {
            return;
        };
        let query: String = input.trim().chars().take(4096).collect::<String>().to_lowercase();
        let mut results = Vec::new();
        let commands = input.starts_with('>');
        window.set_command_mode(commands);
        if commands {
            for (action, label, hint) in quick_commands::matches(&query, window.get_vertical_tabs()) {
                results.push(AddressSuggestion {
                    label: label.into(), address: hint.into(), tab_index: -1, command: action.into(),
                });
            }
        } else if !query.is_empty() {
            let browser = suggestion_controller.borrow();
            let mut seen = HashSet::new();
            for (index, tab) in browser.tabs().enumerate() {
                let state = tab.state();
                if tab.id() != browser.active_tab_id()
                    && !state.url().is_empty()
                    && (state.url().to_lowercase().contains(&query)
                        || state.page_title().to_lowercase().contains(&query))
                    && seen.insert(state.url().to_owned())
                {
                    results.push(AddressSuggestion {
                        label: format!("Switch to tab · {}", state.page_title()).into(),
                        address: state.url().into(),
                        command: Default::default(),
                        tab_index: i32::try_from(index).unwrap_or(i32::MAX),
                    });
                }
                if results.len() == 6 {
                    break;
                }
            }
            for bookmark in window.get_bookmarks().iter() {
                if results.len() == 6 {
                    break;
                }
                if bookmark.address.to_lowercase().contains(&query)
                    && seen.insert(bookmark.address.to_string())
                {
                    results.push(AddressSuggestion {
                        label: bookmark.label,
                        address: bookmark.address,
                        tab_index: -1, command: Default::default(),
                    });
                }
            }
            for entry in window.get_recent_pages().iter() {
                if results.len() == 6 { break; }
                if (entry.address.to_lowercase().contains(&query) || entry.label.to_lowercase().contains(&query))
                    && seen.insert(entry.address.to_string()) {
                    results.push(AddressSuggestion { label: entry.label, address: entry.address, tab_index: -1, command: Default::default() });
                }
            }
        }
        window.set_selected_suggestion(if commands && !results.is_empty() { 0 } else { -1 });
        window.set_suggestions(ModelRc::new(VecModel::from(results)));
    });

    let menu_controller = Rc::clone(&controller);
    let menu_window = window.as_weak();
    window.on_browser_action(move |action| {
        use talaria_core::ZoomAction;

        let Some(window) = menu_window.upgrade() else {
            return;
        };
        match action.as_str() {
            "reopen" => {
                if menu_controller.borrow().tabs().len() >= super::MAX_TABS { return; }
                if menu_controller.borrow_mut().reopen_closed_tab() {
                    sync_ui(&window, &menu_controller.borrow());
                }
            }
            "fullscreen" => toggle_fullscreen(&window),
            action => {
                let zoom = match action {
                    "zoom-in" => ZoomAction::In,
                    "zoom-out" => ZoomAction::Out,
                    "zoom-reset" => ZoomAction::Reset,
                    _ => return,
                };
                menu_controller
                    .borrow_mut()
                    .queue_command(BrowserCommand::Zoom(zoom));
            }
        }
        window.window().request_redraw();
    });

    let back_controller = Rc::clone(&controller);
    let back_window = window.as_weak();
    window.on_go_back(move || {
        back_controller
            .borrow_mut()
            .queue_command(BrowserCommand::GoBack);
        if let Some(window) = back_window.upgrade() {
            window.window().request_redraw();
        }
    });

    let forward_controller = Rc::clone(&controller);
    let forward_window = window.as_weak();
    window.on_go_forward(move || {
        forward_controller
            .borrow_mut()
            .queue_command(BrowserCommand::GoForward);
        if let Some(window) = forward_window.upgrade() {
            window.window().request_redraw();
        }
    });

    let reload_controller = Rc::clone(&controller);
    let reload_window = window.as_weak();
    window.on_reload(move || {
        reload_controller
            .borrow_mut()
            .queue_command(BrowserCommand::Reload);
        if let Some(window) = reload_window.upgrade() {
            window.window().request_redraw();
        }
    });

    let new_tab_controller = Rc::clone(&controller);
    let new_tab_window = window.as_weak();
    window.on_new_tab(move || {
        if new_tab_controller.borrow().tabs().len() >= super::MAX_TABS { return; }
        new_tab_controller.borrow_mut().open_tab();
        if let Some(window) = new_tab_window.upgrade() {
            sync_ui(&window, &new_tab_controller.borrow());
            window.window().request_redraw();
        }
    });

    let select_tab_controller = Rc::clone(&controller);
    let select_tab_window = window.as_weak();
    window.on_select_tab(move |index| {
        let Ok(index) = usize::try_from(index) else {
            return;
        };
        if select_tab_controller.borrow_mut().select_tab_at(index)
            && let Some(window) = select_tab_window.upgrade()
        {
            sync_ui(&window, &select_tab_controller.borrow());
            window.window().request_redraw();
        }
    });

    let pin_controller = Rc::clone(&controller);
    let pin_window = window.as_weak();
    window.on_toggle_tab_pin(move |index| {
        let Ok(index) = usize::try_from(index) else {
            return;
        };
        if pin_controller.borrow_mut().toggle_tab_pin(index)
            && let Some(window) = pin_window.upgrade()
        {
            sync_ui(&window, &pin_controller.borrow());
            window.window().request_redraw();
        }
    });

    let move_tab_controller = Rc::clone(&controller);
    let move_tab_window = window.as_weak();
    window.on_move_tab(move |from, to| {
        let (Ok(from), Ok(to)) = (usize::try_from(from), usize::try_from(to)) else {
            return;
        };
        if move_tab_controller.borrow_mut().move_tab(from, to)
            && let Some(window) = move_tab_window.upgrade()
        {
            sync_ui(&window, &move_tab_controller.borrow());
            window.window().request_redraw();
        }
    });

    let close_tab_controller = Rc::clone(&controller);
    let close_tab_window = window.as_weak();
    window.on_close_tab(move |index| {
        let Ok(index) = usize::try_from(index) else {
            return;
        };
        if close_tab_controller.borrow_mut().close_tab_at(index)
            && let Some(window) = close_tab_window.upgrade()
        {
            sync_ui(&window, &close_tab_controller.borrow());
            window.window().request_redraw();
        }
    });

    let pointer_moved_controller = Rc::clone(&controller);
    let pointer_moved_window = window.as_weak();
    window.on_web_view_pointer_moved(move |x, y| {
        pointer_moved_controller
            .borrow_mut()
            .queue_command(BrowserCommand::PointerMoved { x, y });
        if let Some(window) = pointer_moved_window.upgrade() {
            window.window().request_redraw();
        }
    });

    let pointer_button_controller = Rc::clone(&controller);
    let pointer_button_window = window.as_weak();
    window.on_web_view_pointer_button(move |button, pressed, x, y| {
        let action = if pressed {
            PointerButtonAction::Down
        } else {
            PointerButtonAction::Up
        };
        pointer_button_controller
            .borrow_mut()
            .queue_command(BrowserCommand::PointerButton {
                action,
                button: pointer_button_from_ui(button),
                x,
                y,
            });
        if let Some(window) = pointer_button_window.upgrade() {
            window.window().request_redraw();
        }
    });

    let scroll_controller = Rc::clone(&controller);
    let scroll_window = window.as_weak();
    window.on_web_view_scrolled(move |delta_x, delta_y, x, y| {
        scroll_controller
            .borrow_mut()
            .queue_command(BrowserCommand::Scrolled {
                delta_x,
                delta_y,
                x,
                y,
            });
        if let Some(window) = scroll_window.upgrade() {
            window.window().request_redraw();
        }
    });

    let focus_controller = controller;
    let focus_window = window.as_weak();
    window.on_web_view_focus_changed(move |focused| {
        web_view_focused.set(focused);
        focus_controller
            .borrow_mut()
            .queue_command(BrowserCommand::FocusChanged { focused });
        if let Some(window) = focus_window.upgrade() {
            let _native_window = window
                .window()
                .with_winit_window(|native_window| native_window.set_ime_allowed(focused));
            window.window().request_redraw();
        }
    });
}

pub fn connect_native_keyboard_input(
    window: &MainWindow,
    controller: Rc<RefCell<BrowserController>>,
    web_view_focused: Rc<Cell<bool>>,
) {
    let weak_window = window.as_weak();
    let mut modifiers = ModifiersState::empty();
    let mut composition_tab_id: Option<TabId> = None;

    window
        .window()
        .on_winit_window_event(move |_slint_window, event| {
            let Some(window) = weak_window.upgrade() else {
                return EventResult::Propagate;
            };

            match event {
                WindowEvent::ThemeChanged(theme) => {
                    window
                        .global::<ChromeTheme>()
                        .set_system_light(*theme == winit::window::Theme::Light);
                }
                WindowEvent::ModifiersChanged(changed) => {
                    modifiers = changed.state();
                }
                WindowEvent::KeyboardInput { event, .. } => {
                    let suggestion_count =
                        i32::try_from(window.get_suggestions().row_count()).unwrap_or(i32::MAX);
                    if window.get_address_focused() && modifiers.is_empty()
                        && (suggestion_count > 0 || (window.get_address().starts_with('>')
                            && event.logical_key == Key::Named(winit::keyboard::NamedKey::Escape)))
                    {
                        use winit::keyboard::NamedKey;
                        let selected = window.get_selected_suggestion();
                        let handled = match event.logical_key {
                            Key::Named(NamedKey::ArrowDown) => {
                                if event.state == ElementState::Pressed {
                                    window
                                        .set_selected_suggestion((selected + 1) % suggestion_count);
                                }
                                true
                            }
                            Key::Named(NamedKey::ArrowUp) => {
                                if event.state == ElementState::Pressed {
                                    window.set_selected_suggestion(if selected <= 0 {
                                        suggestion_count - 1
                                    } else {
                                        selected - 1
                                    });
                                }
                                true
                            }
                            Key::Named(NamedKey::Escape) => {
                                if event.state == ElementState::Pressed {
                                    if window.get_address().starts_with('>') {
                                        window.set_address(window.get_committed_address());
                                        window.invoke_focus_web_content();
                                    }
                                    window.invoke_address_edited("".into());
                                }
                                true
                            }
                            _ => false,
                        };
                        if handled {
                            return EventResult::PreventDefault;
                        }
                    }
                    if handle_browser_shortcut(
                        &window,
                        &controller,
                        &web_view_focused,
                        event,
                        modifiers,
                    ) {
                        return EventResult::PreventDefault;
                    }

                    if web_view_focused.get() {
                        let active_tab_id = controller.borrow().active_tab_id();
                        let keyboard_input = keyboard_input_from_winit(
                            event,
                            modifiers,
                            composition_tab_id == Some(active_tab_id),
                        );
                        controller
                            .borrow_mut()
                            .queue_command(BrowserCommand::KeyboardInput(keyboard_input));
                        window.window().request_redraw();
                    }
                }
                WindowEvent::Ime(ime) if web_view_focused.get() || composition_tab_id.is_some() => {
                    queue_ime_input(&controller, &mut composition_tab_id, ime);
                    window.window().request_redraw();
                }
                WindowEvent::Focused(false) => {
                    modifiers = ModifiersState::empty();
                    dismiss_composition(&controller, &mut composition_tab_id);
                }
                _ => {}
            }

            EventResult::Propagate
        });
}

#[derive(Debug, PartialEq)]
enum Shortcut {
    Command(BrowserCommand),
    QuickCommands,
    Downloads,
    History,
    AddressBar,
    NewTab,
    CloseTab,
    ReopenTab,
    CycleTabs { backwards: bool },
    SelectTab(usize),
    Bookmark,
    Fullscreen,
    Quit,
}

fn browser_shortcut(
    key: &Key,
    modifiers: ModifiersState,
    page_fullscreen: bool,
) -> Option<Shortcut> {
    use talaria_core::ZoomAction;
    use winit::keyboard::NamedKey;

    let primary = (modifiers.control_key() || modifiers.super_key()) && !modifiers.alt_key();
    Some(match key {
        Key::Character(key) if primary => match key.to_ascii_lowercase().as_str() {
            "k" if !modifiers.shift_key() => Shortcut::QuickCommands,
            "j" if !modifiers.shift_key() && !page_fullscreen => Shortcut::Downloads,
            "h" if !modifiers.shift_key() && !page_fullscreen => Shortcut::History,
            "l" => Shortcut::AddressBar,
            "t" if modifiers.shift_key() => Shortcut::ReopenTab,
            "t" => Shortcut::NewTab,
            "w" => Shortcut::CloseTab,
            "q" => Shortcut::Quit,
            "d" => Shortcut::Bookmark,
            "r" => Shortcut::Command(BrowserCommand::Reload),
            "+" | "=" => Shortcut::Command(BrowserCommand::Zoom(ZoomAction::In)),
            "-" => Shortcut::Command(BrowserCommand::Zoom(ZoomAction::Out)),
            "0" => Shortcut::Command(BrowserCommand::Zoom(ZoomAction::Reset)),
            number if !modifiers.shift_key() => {
                let digit = number
                    .parse::<usize>()
                    .ok()
                    .filter(|digit| (1..=9).contains(digit))?;
                Shortcut::SelectTab(digit)
            }
            _ => return None,
        },
        Key::Named(NamedKey::Tab) if primary => Shortcut::CycleTabs {
            backwards: modifiers.shift_key(),
        },
        Key::Named(NamedKey::F5) => Shortcut::Command(BrowserCommand::Reload),
        Key::Named(NamedKey::F11 | NamedKey::Escape) if page_fullscreen => {
            Shortcut::Command(BrowserCommand::ExitFullscreen)
        }
        Key::Named(NamedKey::F11) => Shortcut::Fullscreen,
        Key::Named(NamedKey::ArrowLeft) if modifiers == ModifiersState::ALT => {
            Shortcut::Command(BrowserCommand::GoBack)
        }
        Key::Named(NamedKey::ArrowRight) if modifiers == ModifiersState::ALT => {
            Shortcut::Command(BrowserCommand::GoForward)
        }
        _ => return None,
    })
}

fn handle_browser_shortcut(
    window: &MainWindow,
    controller: &RefCell<BrowserController>,
    web_view_focused: &Cell<bool>,
    event: &winit::event::KeyEvent,
    modifiers: ModifiersState,
) -> bool {
    let Some(shortcut) =
        browser_shortcut(&event.logical_key, modifiers, window.get_page_fullscreen())
    else {
        return false;
    };
    if event.state != ElementState::Pressed || event.repeat {
        return true;
    }

    match shortcut {
        Shortcut::Command(command) => controller.borrow_mut().queue_command(command),
        Shortcut::Downloads => window.invoke_show_downloads(),
        Shortcut::History => window.invoke_show_history(),
        Shortcut::QuickCommands | Shortcut::AddressBar | Shortcut::NewTab => {
            if web_view_focused.replace(false) {
                controller
                    .borrow_mut()
                    .queue_command(BrowserCommand::FocusChanged { focused: false });
            }
            if window.get_page_fullscreen() {
                controller
                    .borrow_mut()
                    .queue_command(BrowserCommand::ExitFullscreen);
            }
            if shortcut == Shortcut::NewTab && controller.borrow().tabs().len() < super::MAX_TABS {
                controller.borrow_mut().open_tab();
                sync_ui(window, &controller.borrow());
            }
            if shortcut == Shortcut::QuickCommands {
                window.invoke_quick_commands();
            } else {
                window.invoke_focus_address_bar();
            }
        }
        Shortcut::ReopenTab => {
            if controller.borrow().tabs().len() >= super::MAX_TABS { return true; }
            if controller.borrow_mut().reopen_closed_tab() {
                sync_ui(window, &controller.borrow());
            }
        }
        Shortcut::CloseTab => {
            let active = controller.borrow().active_tab_id();
            controller.borrow_mut().close_tab(active);
            sync_ui(window, &controller.borrow());
        }
        Shortcut::CycleTabs { backwards } => {
            controller.borrow_mut().select_next_tab(backwards);
            sync_ui(window, &controller.borrow());
        }
        Shortcut::SelectTab(digit) => {
            let index = if digit == 9 {
                controller.borrow().tabs().len() - 1
            } else {
                digit - 1
            };
            controller.borrow_mut().select_tab_at(index);
            sync_ui(window, &controller.borrow());
        }
        Shortcut::Bookmark => window.invoke_toggle_bookmark(),
        Shortcut::Fullscreen => toggle_fullscreen(window),
        Shortcut::Quit => {
            let _ = slint::quit_event_loop();
        }
    }
    window.window().request_redraw();
    true
}

fn toggle_fullscreen(window: &MainWindow) {
    let fullscreen = !window.window().is_fullscreen();
    window.set_user_fullscreen(fullscreen);
    window.window().set_fullscreen(fullscreen);
}

fn keyboard_input_from_winit(
    event: &winit::event::KeyEvent,
    modifiers: ModifiersState,
    is_composing: bool,
) -> KeyboardInput {
    KeyboardInput {
        state: match event.state {
            ElementState::Pressed => KeyState::Down,
            ElementState::Released => KeyState::Up,
        },
        key: logical_key_string(&event.logical_key),
        code: physical_key_string(event.physical_key),
        location: match event.location {
            WinitKeyLocation::Standard => KeyLocation::Standard,
            WinitKeyLocation::Left => KeyLocation::Left,
            WinitKeyLocation::Right => KeyLocation::Right,
            WinitKeyLocation::Numpad => KeyLocation::Numpad,
        },
        modifiers: KeyboardModifiers {
            alt: modifiers.alt_key(),
            control: modifiers.control_key(),
            meta: modifiers.super_key(),
            shift: modifiers.shift_key(),
        },
        repeat: event.repeat,
        is_composing,
    }
}

fn physical_key_string(key: PhysicalKey) -> String {
    match key {
        PhysicalKey::Code(winit::keyboard::KeyCode::SuperLeft) => "MetaLeft".to_owned(),
        PhysicalKey::Code(winit::keyboard::KeyCode::SuperRight) => "MetaRight".to_owned(),
        PhysicalKey::Code(winit::keyboard::KeyCode::Meta) => "Super".to_owned(),
        PhysicalKey::Code(code) => format!("{code:?}"),
        PhysicalKey::Unidentified(_) => "Unidentified".to_owned(),
    }
}

fn logical_key_string(key: &Key) -> String {
    match key {
        Key::Character(character) => character.to_string(),
        Key::Named(winit::keyboard::NamedKey::Space) => " ".to_owned(),
        Key::Named(named) => format!("{named:?}"),
        Key::Dead(_) => "Dead".to_owned(),
        Key::Unidentified(_) => "Unidentified".to_owned(),
    }
}

fn queue_ime_input(
    controller: &RefCell<BrowserController>,
    composition_tab_id: &mut Option<TabId>,
    ime: &Ime,
) {
    match ime {
        Ime::Enabled => {}
        Ime::Preedit(data, _) => {
            let tab_id = *composition_tab_id.get_or_insert_with(|| {
                let tab_id = controller.borrow().active_tab_id();
                controller.borrow_mut().queue_command_for(
                    tab_id,
                    BrowserCommand::ImeInput(ImeInput::Composition {
                        state: CompositionState::Start,
                        data: String::new(),
                    }),
                );
                tab_id
            });
            controller.borrow_mut().queue_command_for(
                tab_id,
                BrowserCommand::ImeInput(ImeInput::Composition {
                    state: CompositionState::Update,
                    data: data.clone(),
                }),
            );
        }
        Ime::Commit(data) => {
            let (tab_id, needs_start) = match composition_tab_id.take() {
                Some(tab_id) => (tab_id, false),
                None => (controller.borrow().active_tab_id(), true),
            };
            if needs_start {
                controller.borrow_mut().queue_command_for(
                    tab_id,
                    BrowserCommand::ImeInput(ImeInput::Composition {
                        state: CompositionState::Start,
                        data: String::new(),
                    }),
                );
            }
            controller.borrow_mut().queue_command_for(
                tab_id,
                BrowserCommand::ImeInput(ImeInput::Composition {
                    state: CompositionState::End,
                    data: data.clone(),
                }),
            );
        }
        Ime::Disabled => {
            dismiss_composition(controller, composition_tab_id);
        }
    }
}

fn dismiss_composition(
    controller: &RefCell<BrowserController>,
    composition_tab_id: &mut Option<TabId>,
) {
    if let Some(tab_id) = composition_tab_id.take() {
        controller
            .borrow_mut()
            .queue_command_for(tab_id, BrowserCommand::ImeInput(ImeInput::Dismissed));
    }
}

