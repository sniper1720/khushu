use std::cell::RefCell;
use std::rc::Rc;

use adw::ActionRow;
use adw::prelude::*;
use gtk::{Box, ListBox, Orientation, SelectionMode};
use gtk4 as gtk;
use libadwaita as adw;

use crate::i18n::tr;

pub fn build_sidebar(split_view: &adw::OverlaySplitView) -> ListBox {
    let sidebar_box = Box::new(Orientation::Vertical, 0);
    sidebar_box.set_vexpand(true);

    let sidebar_list = ListBox::builder()
        .selection_mode(SelectionMode::Single)
        .css_classes(["navigation-sidebar"])
        .margin_top(12)
        .margin_bottom(12)
        .margin_start(12)
        .margin_end(12)
        .build();

    let navigation_items = vec![
        ("home", tr("Home"), "user-home-symbolic"),
        ("calendar", tr("Calendar"), "x-office-calendar-symbolic"),
        ("qibla", tr("Qibla"), "qibla-symbolic"),
        ("adkar", tr("Adkar"), "emblem-documents-symbolic"),
        ("quran", tr("Noble Quran"), "noble-quran-symbolic"),
        ("settings", tr("Settings"), "emblem-system-symbolic"),
        ("about", tr("About"), "help-about-symbolic"),
    ];

    for (page_id, title, icon) in navigation_items {
        let action_row = ActionRow::builder().title(&title).build();
        action_row.set_widget_name(page_id);
        action_row.set_activatable(true);

        let image = if icon.starts_with('/') {
            gtk::Image::from_resource(icon)
        } else {
            gtk::Image::from_icon_name(icon)
        };
        action_row.add_prefix(&image);

        sidebar_list.append(&action_row);
    }

    sidebar_list.select_row(sidebar_list.row_at_index(0).as_ref());

    let sidebar_scroll = gtk::ScrolledWindow::builder()
        .hscrollbar_policy(gtk::PolicyType::Never)
        .vexpand(true)
        .child(&sidebar_list)
        .build();

    sidebar_box.append(&sidebar_scroll);
    split_view.set_sidebar(Some(&sidebar_box));

    sidebar_list
}

pub fn page_title(page_id: &str) -> String {
    match page_id {
        "home" => tr("Prayer Times"),
        "calendar" => tr("Calendar"),
        "qibla" => tr("Qibla"),
        "adkar" => tr("Adkar"),
        "quran" => tr("Noble Quran"),
        "settings" => tr("Settings"),
        _ => "Khushu".to_string(),
    }
}

pub fn navigate_to(
    page_id: &str,
    sidebar_list: &ListBox,
    view_stack: &adw::ViewStack,
    window_title: &adw::WindowTitle,
    current_language: &str,
    split_view: &adw::OverlaySplitView,
    config: &crate::config::AppConfig,
) {
    if page_id == "quran" {
        crate::quran::open_last_read_or_list(view_stack, current_language, config.clone());
    } else {
        view_stack.set_visible_child_name(page_id);
    }

    if split_view.is_collapsed() {
        split_view.set_show_sidebar(false);
    }

    window_title.set_title(&page_title(page_id));
    let mut index = 0;
    while let Some(sidebar_row) = sidebar_list.row_at_index(index) {
        if sidebar_row.widget_name() == page_id {
            sidebar_list.select_row(Some(&sidebar_row));
            break;
        }
        index += 1;
    }
}

pub fn connect_sidebar_navigation(
    sidebar_list: &ListBox,
    view_stack: Rc<adw::ViewStack>,
    window_title: &adw::WindowTitle,
    current_language: Rc<RefCell<String>>,
    split_view: &adw::OverlaySplitView,
    window: &adw::ApplicationWindow,
    config: crate::config::AppConfig,
) {
    let view_stack_clone = view_stack.clone();
    let last_valid_row = Rc::new(RefCell::new(sidebar_list.row_at_index(0)));

    let split_view_hide = split_view.clone();
    let last_valid_row_for_activation = last_valid_row.clone();
    let current_language_sidebar = current_language.clone();
    let window_sidebar = window.clone();
    let window_title_sidebar = window_title.clone();

    sidebar_list.connect_row_activated(move |list_box, activated_row| {
        let page_id = activated_row.widget_name();
        if page_id == "about" {
            crate::show_about_window(&window_sidebar);
            if let Some(previous_row) = last_valid_row_for_activation.borrow().as_ref().cloned() {
                list_box.select_row(Some(&previous_row));
            }
        } else if !page_id.is_empty() {
            *last_valid_row_for_activation.borrow_mut() = Some(activated_row.clone());
            navigate_to(
                &page_id,
                list_box,
                &view_stack_clone,
                &window_title_sidebar,
                &current_language_sidebar.borrow(),
                &split_view_hide,
                &config,
            );
        }
    });

    let last_valid_row_for_selection = last_valid_row.clone();
    sidebar_list.connect_selected_rows_changed(move |list_box| {
        if let Some(selected_row) = list_box.selected_row()
            && selected_row.widget_name() != "about"
        {
            *last_valid_row_for_selection.borrow_mut() = Some(selected_row);
        }
    });
}
