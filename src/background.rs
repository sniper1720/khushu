use crate::i18n::{tr, tr_with_args};
use crate::platform::is_sandboxed;
use gtk4::prelude::ApplicationExt;
use ksni::{MenuItem, ToolTip, Tray};
use std::sync::{Arc, OnceLock, RwLock};

struct KhushuTrayData {
    open_label: String,
    quit_label: String,
    status_text: String,
    panel_label_text: String,
    panel_label_hint: String,
}

struct KhushuTray {
    data: Arc<RwLock<KhushuTrayData>>,
}

static TRAY_DATA: OnceLock<Arc<RwLock<KhushuTrayData>>> = OnceLock::new();
static TRAY_HANDLE: OnceLock<ksni::Handle<KhushuTray>> = OnceLock::new();

fn get_tray_data() -> Arc<RwLock<KhushuTrayData>> {
    TRAY_DATA
        .get_or_init(|| {
            Arc::new(RwLock::new(KhushuTrayData {
                open_label: String::new(),
                quit_label: String::new(),
                status_text: String::new(),
                panel_label_text: String::new(),
                panel_label_hint: String::new(),
            }))
        })
        .clone()
}

/// ksni invokes tray callbacks from its worker thread; run GTK work on the
/// application's main context.
fn on_main_thread<F: FnOnce() + Send + 'static>(callback: F) {
    gtk4::glib::MainContext::default().invoke(callback);
}

fn open_khushu(_this: &mut KhushuTray) {
    on_main_thread(move || {
        if let Some(app) = gtk4::gio::Application::default() {
            app.activate();
        }
    });
}

fn build_panel_label_hint() -> String {
    let names = ["Fajr", "Sunrise", "Dhuhr", "Asr", "Maghrib", "Isha"];
    let mut widest_candidate = String::new();
    let duration_hint = format!(
        "23{} 59{}",
        // TRANSLATORS: Abbreviation for hours in the tray countdown, for example 8h 46m.
        tr("h"),
        // TRANSLATORS: Abbreviation for minutes in the tray countdown, for example 8h 46m.
        tr("m")
    );
    for name in names {
        // TRANSLATORS: First placeholder is the prayer name; second is the remaining time.
        let candidate_label = tr_with_args("{} in {}", &[&tr(name), &duration_hint]);
        if candidate_label.chars().count() > widest_candidate.chars().count() {
            widest_candidate = candidate_label;
        }
    }
    let prayer_arrival_status = format!("{} {}", tr("It's time for"), tr("Sunrise"));
    if prayer_arrival_status.chars().count() > widest_candidate.chars().count() {
        widest_candidate = prayer_arrival_status;
    }
    widest_candidate
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum HintUpdate {
    Keep,
    Clear,
    Rebuild,
}

struct TrayUpdate {
    status_text: String,
    panel_label_text: String,
    hint: HintUpdate,
}

/// Decide what a status tick changes from one snapshot. The tray text is
/// minute-precision, so almost every tick resolves to `None` and skips both the
/// write lock and the D-Bus update.
fn plan_tray_update(
    current: &KhushuTrayData,
    status_text: String,
    panel_label_text: String,
) -> Option<TrayUpdate> {
    let hint = if panel_label_text.is_empty() {
        if current.panel_label_hint.is_empty() {
            HintUpdate::Keep
        } else {
            HintUpdate::Clear
        }
    } else if current.panel_label_hint.is_empty() {
        HintUpdate::Rebuild
    } else {
        HintUpdate::Keep
    };

    if hint == HintUpdate::Keep
        && current.status_text == status_text
        && current.panel_label_text == panel_label_text
    {
        return None;
    }

    Some(TrayUpdate {
        status_text,
        panel_label_text,
        hint,
    })
}

impl Tray for KhushuTray {
    fn icon_name(&self) -> String {
        if let Ok(snap) = std::env::var("SNAP") {
            let svg_path = format!("{snap}/meta/gui/io.github.sniper1720.khushu-symbolic.svg");
            if std::path::Path::new(&svg_path).exists() {
                return svg_path;
            }
        }
        "io.github.sniper1720.khushu-symbolic".into()
    }

    fn icon_theme_path(&self) -> String {
        if let Ok(snap) = std::env::var("SNAP") {
            format!("{snap}/usr/share/icons")
        } else {
            String::new()
        }
    }

    fn title(&self) -> String {
        gtk4::glib::application_name()
            .unwrap_or_default()
            .to_string()
    }

    fn id(&self) -> String {
        "io.github.sniper1720.khushu".into()
    }

    fn tool_tip(&self) -> ToolTip {
        let tray_data = self.data.read().unwrap_or_else(|err| {
            log::warn!("KhushuTray data lock poisoned");
            err.into_inner()
        });
        ToolTip {
            title: self.title(),
            description: tray_data.status_text.clone(),
            ..Default::default()
        }
    }

    fn x_ayatana_label(&self) -> String {
        let tray_data = self.data.read().unwrap_or_else(|err| {
            log::warn!("KhushuTray data lock poisoned");
            err.into_inner()
        });
        tray_data.panel_label_text.clone()
    }

    fn x_ayatana_label_guide(&self) -> String {
        let tray_data = self.data.read().unwrap_or_else(|err| {
            log::warn!("KhushuTray data lock poisoned");
            err.into_inner()
        });
        tray_data.panel_label_hint.clone()
    }

    fn activate(&mut self, _x: i32, _y: i32) {
        on_main_thread(move || {
            if let Some(app) = gtk4::gio::Application::default() {
                app.activate();
            }
        });
    }

    fn menu(&self) -> Vec<MenuItem<Self>> {
        use ksni::menu::*;
        let tray_data = self.data.read().unwrap_or_else(|err| {
            log::warn!("KhushuTray data lock poisoned");
            err.into_inner()
        });
        let mut tray_menu_items = Vec::new();
        if !tray_data.status_text.is_empty() {
            // The status row doubles as an Open action so GNOME keeps it
            // focusable and at normal contrast instead of an insensitive header.
            tray_menu_items.push(
                StandardItem {
                    label: tray_data.status_text.clone(),
                    activate: Box::new(open_khushu),
                    ..Default::default()
                }
                .into(),
            );
            tray_menu_items.push(MenuItem::Separator);
        }
        tray_menu_items.push(
            StandardItem {
                label: tray_data.open_label.clone(),
                activate: Box::new(open_khushu),
                ..Default::default()
            }
            .into(),
        );
        tray_menu_items.push(
            StandardItem {
                label: tray_data.quit_label.clone(),
                activate: Box::new(|_this: &mut Self| {
                    on_main_thread(move || {
                        if let Some(app) = gtk4::gio::Application::default() {
                            app.quit();
                        }
                    });
                }),
                ..Default::default()
            }
            .into(),
        );
        tray_menu_items
    }
}

async fn setup_tray_icon() {
    use ksni::TrayMethods;
    use std::sync::atomic::{AtomicBool, Ordering};

    static TRAY_SPAWNED: AtomicBool = AtomicBool::new(false);
    if TRAY_SPAWNED
        .compare_exchange(false, true, Ordering::SeqCst, Ordering::SeqCst)
        .is_err()
    {
        return;
    }

    let tray_data = get_tray_data();
    {
        let mut tray_data = tray_data.write().unwrap_or_else(|err| {
            log::warn!("KhushuTray data lock poisoned");
            err.into_inner()
        });
        tray_data.open_label = tr("Open Khushu");
        tray_data.quit_label = tr("Quit");
    }

    let tray = KhushuTray { data: tray_data };

    let is_sandboxed = is_sandboxed();

    let tray_builder = tray
        .disable_dbus_name(is_sandboxed)
        .assume_sni_available(is_sandboxed);

    match tray_builder.spawn().await {
        Ok(handle) => {
            let _ = TRAY_HANDLE.set(handle);
        }
        Err(err) => {
            TRAY_SPAWNED.store(false, Ordering::SeqCst);
            log::warn!(
                "System tray unavailable: {} \
                 (requires org.kde.StatusNotifierWatcher on the session bus; \
                 this is expected in sandboxed or minimal desktop environments \
                 and does not affect functionality)",
                err
            );
        }
    }
}

pub fn update_tray_labels() {
    let tray_data = get_tray_data();
    let label_enabled = {
        let tray_data = tray_data.read().unwrap_or_else(|err| {
            log::warn!("KhushuTray data lock poisoned");
            err.into_inner()
        });
        !tray_data.panel_label_text.is_empty()
    };
    let panel_label_hint = if label_enabled {
        build_panel_label_hint()
    } else {
        String::new()
    };
    {
        let mut tray_data = tray_data.write().unwrap_or_else(|err| {
            log::warn!("KhushuTray data lock poisoned");
            err.into_inner()
        });
        tray_data.open_label = tr("Open Khushu");
        tray_data.quit_label = tr("Quit");
        tray_data.panel_label_hint = panel_label_hint;
    }

    if let Some(handle) = TRAY_HANDLE.get().cloned() {
        gtk4::glib::spawn_future_local(async move {
            let _ = handle.update(|_| {}).await;
        });
    }
}

pub fn update_tray_status(status_text: String, panel_label_text: String) {
    let tray_data = get_tray_data();

    // The prayer timer calls this every second, but the tray text changes once a
    // minute. Plan from one snapshot so a repeated tick takes no write lock and
    // does not wake the tray host.
    let tray_update = {
        let tray_data = tray_data.read().unwrap_or_else(|err| {
            log::warn!("KhushuTray data lock poisoned");
            err.into_inner()
        });
        plan_tray_update(&tray_data, status_text, panel_label_text)
    };
    let Some(tray_update) = tray_update else {
        return;
    };

    // gettext runs outside the write lock; the guide depends on the language.
    let panel_label_hint = match tray_update.hint {
        HintUpdate::Keep => None,
        HintUpdate::Clear => Some(String::new()),
        HintUpdate::Rebuild => Some(build_panel_label_hint()),
    };

    {
        let mut tray_data = tray_data.write().unwrap_or_else(|err| {
            log::warn!("KhushuTray data lock poisoned");
            err.into_inner()
        });
        tray_data.status_text = tray_update.status_text;
        tray_data.panel_label_text = tray_update.panel_label_text;
        if let Some(panel_label_hint) = panel_label_hint {
            tray_data.panel_label_hint = panel_label_hint;
        }
    }

    if let Some(handle) = TRAY_HANDLE.get().cloned() {
        gtk4::glib::spawn_future_local(async move {
            let _ = handle.update(|_| {}).await;
        });
    }
}

pub fn setup_background() {
    gtk4::glib::spawn_future_local(async move {
        setup_tray_icon().await;
    });
}

#[cfg(test)]
mod tests {
    use super::*;

    fn tray_data(
        status_text: &str,
        panel_label_text: &str,
        panel_label_hint: &str,
    ) -> KhushuTrayData {
        KhushuTrayData {
            open_label: String::new(),
            quit_label: String::new(),
            status_text: status_text.to_string(),
            panel_label_text: panel_label_text.to_string(),
            panel_label_hint: panel_label_hint.to_string(),
        }
    }

    #[test]
    fn tray_update_plan_ignores_repeated_ticks_and_tracks_the_hint() {
        let empty = tray_data("", "", "");

        // First tick with the panel label on writes the status and builds the guide.
        let first = plan_tray_update(&empty, "Fajr in 1h 29m".into(), "Fajr in 1h 29m".into())
            .expect("the first tick changes the tray");
        assert_eq!(first.hint, HintUpdate::Rebuild);

        // The same minute changes nothing, so the write lock and D-Bus stay idle.
        let settled = tray_data("Fajr in 1h 29m", "Fajr in 1h 29m", "guide");
        assert!(
            plan_tray_update(&settled, "Fajr in 1h 29m".into(), "Fajr in 1h 29m".into()).is_none()
        );

        // Turning the panel label off clears the guide.
        let cleared = plan_tray_update(&settled, "Fajr in 1h 29m".into(), String::new())
            .expect("turning the label off changes the tray");
        assert_eq!(cleared.hint, HintUpdate::Clear);

        // Turning it back on rebuilds the guide for the current language.
        let without_label = tray_data("Fajr in 1h 29m", "", "");
        let rebuilt = plan_tray_update(
            &without_label,
            "Fajr in 1h 29m".into(),
            "Fajr in 1h 29m".into(),
        )
        .expect("turning the label on changes the tray");
        assert_eq!(rebuilt.hint, HintUpdate::Rebuild);
    }
}
