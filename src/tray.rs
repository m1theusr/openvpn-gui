//! System tray icon (StatusNotifierItem) with quick connect/disconnect.

use ksni::blocking::TrayMethods;

use crate::config;

#[derive(Debug, Clone)]
pub enum TrayCommand {
    Show,
    Toggle(String),
    Quit,
}

#[derive(Debug, Clone)]
pub struct TrayEntry {
    pub id: String,
    pub name: String,
    pub active: bool,
    pub connected: bool,
    pub detail: String,
}

#[derive(Debug)]
struct VpnTray {
    entries: Vec<TrayEntry>,
    tx: async_channel::Sender<TrayCommand>,
}

impl VpnTray {
    fn connected(&self) -> Vec<&TrayEntry> {
        self.entries.iter().filter(|e| e.connected).collect()
    }

    fn send(&self, cmd: TrayCommand) {
        let _ = self.tx.send_blocking(cmd);
    }
}

impl ksni::Tray for VpnTray {
    fn id(&self) -> String {
        config::ICON_NAME.into()
    }

    fn title(&self) -> String {
        config::APP_NAME.into()
    }

    fn icon_name(&self) -> String {
        if !self.connected().is_empty() {
            "network-vpn-symbolic".into()
        } else if self.entries.iter().any(|e| e.active) {
            "network-vpn-acquiring-symbolic".into()
        } else {
            config::ICON_NAME.into()
        }
    }

    fn tool_tip(&self) -> ksni::ToolTip {
        let connected = self.connected();
        let description = if connected.is_empty() {
            "Not connected".to_string()
        } else {
            format!(
                "Connected: {}",
                connected
                    .iter()
                    .map(|e| e.name.as_str())
                    .collect::<Vec<_>>()
                    .join(", ")
            )
        };
        ksni::ToolTip {
            title: config::APP_NAME.into(),
            description,
            ..Default::default()
        }
    }

    fn activate(&mut self, _x: i32, _y: i32) {
        self.send(TrayCommand::Show);
    }

    fn menu(&self) -> Vec<ksni::MenuItem<Self>> {
        use ksni::menu::{CheckmarkItem, StandardItem};

        let connected = self.connected();
        let header = match connected.len() {
            0 => "Not connected".to_string(),
            1 => format!("Connected to {}", connected[0].name),
            n => format!("{n} VPNs connected"),
        };
        let mut items: Vec<ksni::MenuItem<Self>> = vec![
            StandardItem {
                label: header,
                enabled: false,
                ..Default::default()
            }
            .into(),
            ksni::MenuItem::Separator,
        ];

        for e in &self.entries {
            let id = e.id.clone();
            let label = if e.active && !e.connected {
                format!("{} — {}", e.name, e.detail)
            } else {
                e.name.clone()
            };
            items.push(
                CheckmarkItem {
                    // Underscores are mnemonics in DBusMenu; escape them.
                    label: label.replace('_', "__"),
                    checked: e.active,
                    activate: Box::new(move |t: &mut Self| t.send(TrayCommand::Toggle(id.clone()))),
                    ..Default::default()
                }
                .into(),
            );
        }
        if !self.entries.is_empty() {
            items.push(ksni::MenuItem::Separator);
        }
        items.push(
            StandardItem {
                label: "Open OpenVPN GUI".into(),
                activate: Box::new(|t: &mut Self| t.send(TrayCommand::Show)),
                ..Default::default()
            }
            .into(),
        );
        items.push(
            StandardItem {
                label: "Quit".into(),
                icon_name: "application-exit-symbolic".into(),
                activate: Box::new(|t: &mut Self| t.send(TrayCommand::Quit)),
                ..Default::default()
            }
            .into(),
        );
        items
    }
}

pub struct Tray {
    handle: ksni::blocking::Handle<VpnTray>,
}

impl Tray {
    pub fn spawn() -> Option<(Self, async_channel::Receiver<TrayCommand>)> {
        let (tx, rx) = async_channel::unbounded();
        let tray = VpnTray {
            entries: Vec::new(),
            tx,
        };
        match tray.spawn() {
            Ok(handle) => Some((Self { handle }, rx)),
            Err(e) => {
                log::warn!(
                    "System tray unavailable (on GNOME install the AppIndicator extension): {e}"
                );
                None
            }
        }
    }

    pub fn set_entries(&self, entries: Vec<TrayEntry>) {
        self.handle.update(move |t| t.entries = entries);
    }
}
