use gtk::prelude::*;
use gtk4 as gtk;

use crate::audio::{AdhanOrigin, PlaybackState};

const GENERAL_NOTIFICATION_ID: &str = "khushu-notification";
const PRAYER_ADHAN_NOTIFICATION_ID: &str = "khushu-prayer-adhan";
const TEST_ADHAN_NOTIFICATION_ID: &str = "khushu-test-adhan";
pub(crate) const STOP_PRAYER_ADHAN_ACTION: &str = "stop-prayer-adhan";
pub(crate) const STOP_TEST_ADHAN_ACTION: &str = "stop-test-adhan";

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum NotificationKind {
    General,
    PrayerAdhan,
    TestAdhan,
}

impl NotificationKind {
    fn id(self) -> &'static str {
        match self {
            Self::General => GENERAL_NOTIFICATION_ID,
            Self::PrayerAdhan => PRAYER_ADHAN_NOTIFICATION_ID,
            Self::TestAdhan => TEST_ADHAN_NOTIFICATION_ID,
        }
    }

    fn uses_adhan_lifecycle(self) -> bool {
        !matches!(self, Self::General)
    }

    fn stop_action_name(self) -> Option<&'static str> {
        match self {
            Self::General => None,
            Self::PrayerAdhan => Some(STOP_PRAYER_ADHAN_ACTION),
            Self::TestAdhan => Some(STOP_TEST_ADHAN_ACTION),
        }
    }

    fn detailed_stop_action(self) -> Option<String> {
        self.stop_action_name()
            .map(|action_name| format!("app.{action_name}"))
    }
}

pub fn withdrawn_notification_for_transition(
    previous: PlaybackState,
    current: PlaybackState,
) -> Option<NotificationKind> {
    match previous {
        PlaybackState::Adhan(AdhanOrigin::PrayerTime)
            if current != PlaybackState::Adhan(AdhanOrigin::PrayerTime) =>
        {
            Some(NotificationKind::PrayerAdhan)
        }
        PlaybackState::Adhan(AdhanOrigin::TestNotification)
            if current != PlaybackState::Adhan(AdhanOrigin::TestNotification) =>
        {
            Some(NotificationKind::TestAdhan)
        }
        _ => None,
    }
}

pub fn withdraw_adhan_notification(kind: NotificationKind) {
    debug_assert!(
        gtk::glib::MainContext::default().is_owner(),
        "notification withdrawal must run on the main thread"
    );
    if !kind.uses_adhan_lifecycle() {
        return;
    }
    if let Some(app) = gtk::gio::Application::default() {
        app.withdraw_notification(kind.id());
    }
}

pub fn withdraw_adhan_notifications() {
    debug_assert!(
        gtk::glib::MainContext::default().is_owner(),
        "notification withdrawal must run on the main thread"
    );
    if let Some(app) = gtk::gio::Application::default() {
        app.withdraw_notification(PRAYER_ADHAN_NOTIFICATION_ID);
        app.withdraw_notification(TEST_ADHAN_NOTIFICATION_ID);
    }
}

fn get_notification_icon() -> gtk::gio::Icon {
    if let Ok(snap) = std::env::var("SNAP") {
        let icon_path = format!(
            "{}/usr/share/icons/hicolor/scalable/apps/io.github.sniper1720.khushu.svg",
            snap
        );
        if std::path::Path::new(&icon_path).exists() {
            let file = gtk::gio::File::for_path(&icon_path);
            let icon = gtk::gio::FileIcon::new(&file);
            return icon.upcast();
        }
    }
    gtk::gio::ThemedIcon::new("io.github.sniper1720.khushu").upcast()
}

pub fn show_notification(
    title: &str,
    body: &str,
    kind: NotificationKind,
    open_lbl: &str,
    stop_lbl: Option<&str>,
) {
    debug_assert!(
        gtk::glib::MainContext::default().is_owner(),
        "show_notification must run on the main thread"
    );
    if let Some(app) = gtk::gio::Application::default() {
        log::debug!("Sending notification via GApplication (Portal-compatible)");
        let notification = gtk::gio::Notification::new(title);
        notification.set_body(Some(body));
        let icon = get_notification_icon();
        notification.set_icon(&icon);
        notification.set_priority(if kind.uses_adhan_lifecycle() {
            gtk::gio::NotificationPriority::Urgent
        } else {
            gtk::gio::NotificationPriority::Normal
        });
        notification.set_default_action("app.open-main");
        notification.add_button(open_lbl, "app.open-main");
        if let (Some(stop_action), Some(stop_lbl)) = (kind.detailed_stop_action(), stop_lbl) {
            notification.add_button(stop_lbl, &stop_action);
        }
        app.send_notification(Some(kind.id()), &notification);
        log::info!("Notification sent via GApplication: {}", title);
    } else {
        log::debug!("Sending notification via notify-rust (Legacy/Non-GApp fallback)");
        let title = title.to_string();
        let body = body.to_string();
        let open_lbl = open_lbl.to_string();
        let stop_lbl = stop_lbl.map(str::to_string);
        let uses_adhan_lifecycle = kind.uses_adhan_lifecycle();
        let stop_action_name = kind.stop_action_name().map(str::to_string);
        std::thread::spawn(move || {
            let mut builder = notify_rust::Notification::new();
            builder.summary(&title).body(&body).appname("Khushu");

            if let Ok(snap) = std::env::var("SNAP") {
                let icon_path = format!(
                    "{}/usr/share/icons/hicolor/scalable/apps/io.github.sniper1720.khushu.svg",
                    snap
                );
                if std::path::Path::new(&icon_path).exists() {
                    builder.icon(&icon_path);
                } else {
                    builder.icon("io.github.sniper1720.khushu");
                }
            } else {
                builder.icon("io.github.sniper1720.khushu");
            }

            builder
                .hint(notify_rust::Hint::DesktopEntry(
                    "io.github.sniper1720.khushu".to_string(),
                ))
                .action("open", &open_lbl);

            if uses_adhan_lifecycle && let Some(stop_lbl) = stop_lbl.as_deref() {
                builder
                    .urgency(notify_rust::Urgency::Critical)
                    .timeout(notify_rust::Timeout::Never)
                    .hint(notify_rust::Hint::Resident(true))
                    .action("stop", stop_lbl);
            }

            match builder.show() {
                Ok(handle) => {
                    log::info!("Notification sent via notify-rust: {}", title);
                    let ctx = gtk::glib::MainContext::default();
                    handle.wait_for_action(move |action| {
                        if action == "open" {
                            ctx.invoke(|| {
                                if let Some(app) = gtk::gio::Application::default() {
                                    app.activate();
                                }
                            });
                        } else if action == "stop"
                            && let Some(stop_action_name) = stop_action_name.as_deref()
                        {
                            let stop_action_name = stop_action_name.to_string();
                            ctx.invoke(move || {
                                if let Some(app) = gtk::gio::Application::default() {
                                    app.activate_action(&stop_action_name, None);
                                }
                            });
                        }
                    });
                }
                Err(err) => log::error!("Failed to send notification: {}", err),
            }
        });
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn notification_kinds_keep_prayer_and_test_lifecycles_separate() {
        assert_eq!(NotificationKind::General.id(), GENERAL_NOTIFICATION_ID);
        assert_eq!(
            NotificationKind::PrayerAdhan.id(),
            PRAYER_ADHAN_NOTIFICATION_ID
        );
        assert_eq!(NotificationKind::TestAdhan.id(), TEST_ADHAN_NOTIFICATION_ID);
        assert!(!NotificationKind::General.uses_adhan_lifecycle());
        assert!(NotificationKind::PrayerAdhan.uses_adhan_lifecycle());
        assert!(NotificationKind::TestAdhan.uses_adhan_lifecycle());
        assert_eq!(NotificationKind::General.stop_action_name(), None);
        assert_eq!(NotificationKind::General.detailed_stop_action(), None);
        assert_eq!(
            NotificationKind::PrayerAdhan
                .detailed_stop_action()
                .as_deref(),
            Some("app.stop-prayer-adhan")
        );
        assert_eq!(
            NotificationKind::TestAdhan
                .detailed_stop_action()
                .as_deref(),
            Some("app.stop-test-adhan")
        );
    }

    #[test]
    fn withdrawal_follows_the_previous_adhan_origin() {
        let prayer = PlaybackState::Adhan(AdhanOrigin::PrayerTime);
        let test_adhan = PlaybackState::Adhan(AdhanOrigin::TestNotification);
        let preview = PlaybackState::Adhan(AdhanOrigin::Preview);
        let idle = PlaybackState::Idle;
        let recitation = PlaybackState::Recitation;

        assert_eq!(
            withdrawn_notification_for_transition(prayer, idle),
            Some(NotificationKind::PrayerAdhan)
        );
        assert_eq!(
            withdrawn_notification_for_transition(prayer, recitation),
            Some(NotificationKind::PrayerAdhan)
        );
        assert_eq!(
            withdrawn_notification_for_transition(test_adhan, idle),
            Some(NotificationKind::TestAdhan)
        );
        assert_eq!(
            withdrawn_notification_for_transition(test_adhan, prayer),
            Some(NotificationKind::TestAdhan)
        );
        assert_eq!(withdrawn_notification_for_transition(prayer, prayer), None);
        assert_eq!(withdrawn_notification_for_transition(preview, idle), None);
    }
}
