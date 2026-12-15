//! Application state shared by every window, the tray and the actions.

use anyhow::Result;
use gtk::{gio, glib};
use std::cell::RefCell;
use std::collections::HashMap;
use std::rc::Rc;

use crate::config;
use crate::format;
use crate::profile::{ImportOptions, ImportPreview, Profile, ProfileStore};
use crate::secrets;
use crate::settings::Settings;
use crate::vpn::{
    CredentialAnswer, CredentialKind, CredentialRequest, Credentials, LaunchSpec, VpnEvent,
    VpnService,
};

#[derive(Debug, Clone)]
pub enum CoreEvent {
    ProfilesChanged,
    SettingsChanged,
    Error(String),
    Info(String),
}

type Listener = Box<dyn Fn(&CoreEvent) -> glib::ControlFlow>;

pub struct Core {
    pub store: RefCell<ProfileStore>,
    pub vpn: VpnService,
    pub settings: RefCell<Settings>,
    listeners: RefCell<Vec<Listener>>,
    /// Credentials typed with "remember" on, saved once the tunnel comes up.
    pending_save: RefCell<HashMap<String, Credentials>>,
}

impl Core {
    pub fn new() -> Rc<Self> {
        let core = Rc::new(Self {
            store: RefCell::new(ProfileStore::load()),
            vpn: VpnService::new(),
            settings: RefCell::new(Settings::load()),
            listeners: RefCell::default(),
            pending_save: RefCell::default(),
        });

        let weak = Rc::downgrade(&core);
        core.vpn.subscribe(move |ev| {
            let Some(core) = weak.upgrade() else {
                return glib::ControlFlow::Break;
            };
            core.on_vpn_event(ev);
            glib::ControlFlow::Continue
        });

        core.migrate_legacy_passwords();
        let ids: Vec<String> = core
            .store
            .borrow()
            .all()
            .iter()
            .map(|p| p.id.clone())
            .collect();
        core.vpn.restore(&ids);
        core
    }

    pub fn subscribe(&self, f: impl Fn(&CoreEvent) -> glib::ControlFlow + 'static) {
        self.listeners.borrow_mut().push(Box::new(f));
    }

    pub fn emit(&self, ev: CoreEvent) {
        let listeners = std::mem::take(&mut *self.listeners.borrow_mut());
        let mut kept: Vec<Listener> = listeners
            .into_iter()
            .filter(|l| l(&ev) == glib::ControlFlow::Continue)
            .collect();
        let mut current = self.listeners.borrow_mut();
        kept.append(&mut current);
        *current = kept;
    }

    pub fn profile(&self, id: &str) -> Option<Profile> {
        self.store.borrow().get(id).cloned()
    }

    pub fn profiles(&self) -> Vec<Profile> {
        self.store.borrow().all().to_vec()
    }

    /// The profile used most recently (for the dashboard's quick connect).
    pub fn last_used(&self) -> Option<Profile> {
        let store = self.store.borrow();
        store
            .all()
            .iter()
            .max_by_key(|p| (p.last_connected.unwrap_or(0), p.imported))
            .cloned()
    }

    pub fn toggle(self: &Rc<Self>, id: &str) {
        if self.vpn.status(id).is_active() {
            self.vpn.disconnect(id);
        } else {
            self.connect(id, None);
        }
    }

    pub fn connect(self: &Rc<Self>, id: &str, creds: Option<Credentials>) {
        let Some(profile) = self.profile(id) else {
            return;
        };
        if profile.info.config_missing {
            self.emit(CoreEvent::Error(format!(
                "The configuration file of “{}” is missing. Remove the profile and import it again.",
                profile.name
            )));
            return;
        }
        let Some(openvpn) = config::openvpn_binary() else {
            self.emit(CoreEvent::Error(
                "OpenVPN is not installed. Install the “openvpn” package and try again.".into(),
            ));
            return;
        };
        let spec = LaunchSpec {
            openvpn,
            config: profile.config_file().to_path_buf(),
            working_dir: profile.working_dir(),
            add_auth_user_pass: profile.needs_auth_flag(),
        };

        let username = profile.username.clone().unwrap_or_default();
        if creds.is_some() || !profile.requires_credentials() || username.is_empty() {
            self.vpn.connect(id, spec, creds);
            return;
        }
        if let Some(password) = profile.password.clone() {
            // Legacy plaintext password not yet migrated to the keyring.
            self.vpn
                .connect(id, spec, Some(Credentials { username, password }));
            return;
        }
        if !profile.save_password {
            self.vpn.connect(id, spec, None);
            return;
        }

        let core = Rc::downgrade(self);
        let id = id.to_string();
        glib::spawn_future_local(async move {
            let lookup_id = id.clone();
            let saved = gio::spawn_blocking(move || secrets::lookup_password(&lookup_id)).await;
            let Some(core) = core.upgrade() else { return };
            let creds = match saved {
                Ok(Ok(Some(password))) => Some(Credentials { username, password }),
                Ok(Err(e)) => {
                    log::warn!("Keyring lookup failed: {e:#}");
                    None
                }
                _ => None,
            };
            core.vpn.connect(&id, spec, creds);
        });
    }

    pub fn disconnect(&self, id: &str) {
        self.vpn.disconnect(id);
    }

    pub fn answer_credentials(
        &self,
        req: &CredentialRequest,
        answer: CredentialAnswer,
        remember: bool,
    ) {
        if let (
            CredentialKind::UserPass { realm, .. },
            CredentialAnswer::UserPass {
                username, password, ..
            },
        ) = (&req.kind, &answer)
            && realm == "Auth"
        {
            let id = req.profile_id.clone();
            self.store.borrow_mut().update(&id, |p| {
                p.username = Some(username.clone());
                if p.use_auth.is_none() && !p.info.config_requires_auth {
                    p.use_auth = Some(true);
                }
            });
            if remember {
                self.pending_save.borrow_mut().insert(
                    id,
                    Credentials {
                        username: username.clone(),
                        password: password.clone(),
                    },
                );
            } else {
                self.pending_save.borrow_mut().remove(&id);
                self.set_remember_password(&id, false);
            }
        }
        self.vpn.answer(req, answer);
    }

    pub fn cancel_credentials(&self, req: &CredentialRequest) {
        self.pending_save.borrow_mut().remove(&req.profile_id);
        self.vpn.disconnect(&req.profile_id);
    }

    pub fn preview_import(&self, path: &std::path::Path) -> Result<ImportPreview> {
        self.store.borrow().preview(path)
    }

    /// Import a profile; `password` (if any) is stored in the keyring when
    /// `remember` is set, and used right away when `connect` is set.
    pub fn import(
        self: &Rc<Self>,
        preview: &ImportPreview,
        opts: ImportOptions,
        password: Option<String>,
        remember: bool,
        connect: bool,
    ) -> Result<Profile> {
        let profile = self.store.borrow_mut().import(preview, opts)?;
        self.emit(CoreEvent::ProfilesChanged);

        let username = profile.username.clone();
        let creds = match (username, password) {
            (Some(u), Some(p)) if !p.is_empty() && profile.requires_credentials() => {
                Some(Credentials {
                    username: u,
                    password: p,
                })
            }
            _ => None,
        };
        if let (Some(c), true) = (&creds, remember) {
            self.save_password(&profile.id, &profile.name, c.password.clone());
        }
        if connect {
            self.connect(&profile.id, creds);
        }
        Ok(profile)
    }

    pub fn rename(&self, id: &str, name: &str) {
        if self.store.borrow_mut().rename(id, name).is_some() {
            self.emit(CoreEvent::ProfilesChanged);
        }
    }

    pub fn set_use_auth(&self, id: &str, enabled: bool) {
        self.store
            .borrow_mut()
            .update(id, |p| p.use_auth = Some(enabled));
        self.emit(CoreEvent::ProfilesChanged);
    }

    pub fn set_username(&self, id: &str, username: &str) {
        let username = username.trim().to_string();
        self.store.borrow_mut().update(id, |p| {
            p.username = (!username.is_empty()).then_some(username)
        });
        self.emit(CoreEvent::ProfilesChanged);
    }

    pub fn set_remember_password(&self, id: &str, remember: bool) {
        self.store
            .borrow_mut()
            .update(id, |p| p.save_password = remember);
        if !remember {
            self.forget_password(id);
        }
        self.emit(CoreEvent::ProfilesChanged);
    }

    fn forget_password(&self, id: &str) {
        self.store.borrow_mut().update(id, |p| p.password = None);
        let id = id.to_string();
        gio::spawn_blocking(move || {
            if let Err(e) = secrets::delete_password(&id) {
                log::debug!("Keyring delete failed: {e:#}");
            }
        });
    }

    fn save_password(self: &Rc<Self>, id: &str, name: &str, password: String) {
        let weak = Rc::downgrade(self);
        let id = id.to_string();
        let name = name.to_string();
        glib::spawn_future_local(async move {
            let sid = id.clone();
            let result =
                gio::spawn_blocking(move || secrets::store_password(&sid, &name, &password)).await;
            let Some(core) = weak.upgrade() else { return };
            match result {
                Ok(Ok(())) => {
                    core.store.borrow_mut().update(&id, |p| {
                        p.save_password = true;
                        p.password = None;
                    });
                    core.emit(CoreEvent::ProfilesChanged);
                }
                Ok(Err(e)) => {
                    log::warn!("Keyring store failed: {e:#}");
                    core.emit(CoreEvent::Error(
                        "Could not save the password in the system keyring".into(),
                    ));
                }
                Err(_) => {}
            }
        });
    }

    pub fn remove(&self, id: &str) {
        if self.vpn.status(id).is_active() {
            self.vpn.disconnect(id);
        }
        self.pending_save.borrow_mut().remove(id);
        self.forget_password(id);
        if let Some(p) = self.store.borrow_mut().remove(id) {
            log::info!("Removed profile {}", p.name);
        }
        self.emit(CoreEvent::ProfilesChanged);
    }

    pub fn update_settings(&self, f: impl FnOnce(&mut Settings)) {
        {
            let mut s = self.settings.borrow_mut();
            f(&mut s);
            s.save();
        }
        self.emit(CoreEvent::SettingsChanged);
    }

    pub fn shutdown(&self) {
        let disconnect = self.settings.borrow().disconnect_on_quit;
        self.vpn.shutdown(disconnect);
    }

    fn on_vpn_event(self: &Rc<Self>, ev: &VpnEvent) {
        match ev {
            VpnEvent::Connected { id } => {
                self.store
                    .borrow_mut()
                    .update(id, |p| p.last_connected = Some(format::now_unix()));
                if let Some(creds) = self.pending_save.borrow_mut().remove(id) {
                    let name = self.profile(id).map(|p| p.name).unwrap_or_default();
                    self.save_password(id, &name, creds.password);
                }
                self.emit(CoreEvent::ProfilesChanged);
            }
            VpnEvent::Disconnected {
                id,
                auth_rejected: true,
                ..
            } => {
                self.pending_save.borrow_mut().remove(id);
                let Some(profile) = self.profile(id) else {
                    return;
                };
                if !profile.requires_credentials() && !profile.info.auth_from_file {
                    // The server wants username/password although the config
                    // doesn't say so: enable it and try again.
                    self.set_use_auth(id, true);
                    self.emit(CoreEvent::Info(format!(
                        "“{}” requires a username and password",
                        profile.name
                    )));
                    self.connect(id, None);
                }
            }
            VpnEvent::Disconnected { id, .. } => {
                self.pending_save.borrow_mut().remove(id);
            }
            _ => {}
        }
    }

    fn migrate_legacy_passwords(self: &Rc<Self>) {
        let legacy: Vec<(String, String, String)> = self
            .store
            .borrow()
            .all()
            .iter()
            .filter_map(|p| {
                p.password
                    .clone()
                    .map(|pw| (p.id.clone(), p.name.clone(), pw))
            })
            .collect();
        for (id, name, password) in legacy {
            log::info!("Moving the saved password of “{name}” to the keyring");
            self.save_password(&id, &name, password);
        }
    }
}
