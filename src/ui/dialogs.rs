//! Modal dialogs.

use adw::prelude::*;
use std::rc::Rc;

use crate::core::Core;
use crate::vpn::{CredentialAnswer, CredentialKind, CredentialRequest};

/// Ask for whatever the server needs: username/password (+ OTP), a
/// challenge response or a private-key passphrase.
pub fn credentials(parent: &impl IsA<gtk::Widget>, core: &Rc<Core>, req: CredentialRequest) {
    let Some(profile) = core.profile(&req.profile_id) else {
        core.cancel_credentials(&req);
        return;
    };

    let (heading, body) = match &req.kind {
        CredentialKind::UserPass { realm, .. } if realm != "Auth" => (
            format!("{realm} Sign-in"),
            format!("“{}” needs credentials for {realm}.", profile.name),
        ),
        CredentialKind::UserPass { .. } => (
            format!("Sign in to {}", profile.name),
            "Enter your VPN username and password.".to_string(),
        ),
        CredentialKind::PrivateKey => (
            "Private Key Passphrase".to_string(),
            format!(
                "The certificate of “{}” is protected by a passphrase.",
                profile.name
            ),
        ),
        CredentialKind::Challenge { text, .. } => {
            ("Verification Required".to_string(), text.clone())
        }
    };
    let body = if req.retry {
        format!("Authentication failed — please check your credentials.\n{body}")
    } else {
        body
    };

    let dialog = adw::AlertDialog::new(Some(&heading), Some(&body));
    dialog.add_responses(&[("cancel", "_Cancel"), ("connect", "C_onnect")]);
    dialog.set_response_appearance("connect", adw::ResponseAppearance::Suggested);
    dialog.set_default_response(Some("connect"));
    dialog.set_close_response("cancel");

    let group = gtk::ListBox::builder()
        .selection_mode(gtk::SelectionMode::None)
        .css_classes(["boxed-list"])
        .build();

    let mut username_row: Option<adw::EntryRow> = None;
    let mut password_row: Option<adw::PasswordEntryRow> = None;
    let mut response_row: Option<gtk::Widget> = None;
    let mut remember_row: Option<adw::SwitchRow> = None;
    let mut first_empty: Option<gtk::Widget> = None;

    match &req.kind {
        CredentialKind::UserPass {
            realm,
            static_challenge,
        } => {
            let prefill_user = req
                .prefill
                .as_ref()
                .map(|c| c.username.clone())
                .or_else(|| profile.username.clone())
                .unwrap_or_default();
            let u = adw::EntryRow::builder()
                .title("Username")
                .text(&prefill_user)
                .activates_default(true)
                .build();
            let p = adw::PasswordEntryRow::builder()
                .title("Password")
                .activates_default(true)
                .build();
            if let Some(c) = &req.prefill {
                p.set_text(&c.password);
            }
            group.append(&u);
            group.append(&p);
            if prefill_user.is_empty() {
                first_empty = Some(u.clone().upcast());
            } else if p.text().is_empty() {
                first_empty = Some(p.clone().upcast());
            }
            if let Some(sc) = static_challenge {
                let row: gtk::Widget = if sc.echo {
                    adw::EntryRow::builder()
                        .title(&sc.text)
                        .activates_default(true)
                        .build()
                        .upcast()
                } else {
                    adw::PasswordEntryRow::builder()
                        .title(&sc.text)
                        .activates_default(true)
                        .build()
                        .upcast()
                };
                group.append(&row);
                if first_empty.is_none() {
                    first_empty = Some(row.clone());
                }
                response_row = Some(row);
            }
            if realm == "Auth" {
                let r = adw::SwitchRow::builder()
                    .title("Remember password")
                    .subtitle("Stored securely in the system keyring")
                    .active(profile.save_password || profile.password.is_some())
                    .build();
                group.append(&r);
                remember_row = Some(r);
            }
            username_row = Some(u);
            password_row = Some(p);
        }
        CredentialKind::PrivateKey => {
            let p = adw::PasswordEntryRow::builder()
                .title("Passphrase")
                .activates_default(true)
                .build();
            group.append(&p);
            first_empty = Some(p.clone().upcast());
            password_row = Some(p);
        }
        CredentialKind::Challenge { echo, .. } => {
            let row: gtk::Widget = if *echo {
                adw::EntryRow::builder()
                    .title("Response")
                    .activates_default(true)
                    .build()
                    .upcast()
            } else {
                adw::PasswordEntryRow::builder()
                    .title("Response")
                    .activates_default(true)
                    .build()
                    .upcast()
            };
            group.append(&row);
            first_empty = Some(row.clone());
            response_row = Some(row);
        }
    }
    dialog.set_extra_child(Some(&group));

    let text_of = |w: &gtk::Widget| {
        w.downcast_ref::<gtk::Editable>()
            .map(|e| e.text().to_string())
            .unwrap_or_default()
    };

    // Keep "Connect" disabled until every field has a value.
    let fields: Vec<gtk::Widget> = username_row
        .iter()
        .map(|w| w.clone().upcast::<gtk::Widget>())
        .chain(password_row.iter().map(|w| w.clone().upcast()))
        .chain(response_row.iter().cloned())
        .collect();
    let validate = {
        let dialog = dialog.clone();
        let fields = fields.clone();
        move || {
            let ok = fields.iter().all(|f| !text_of(f).is_empty());
            dialog.set_response_enabled("connect", ok);
        }
    };
    validate();
    for f in &fields {
        if let Some(e) = f.downcast_ref::<gtk::Editable>() {
            let v = validate.clone();
            e.connect_changed(move |_| v());
        }
    }

    let core = Rc::downgrade(core);
    dialog.connect_response(None, move |_, response| {
        let Some(core) = core.upgrade() else { return };
        if response != "connect" {
            core.cancel_credentials(&req);
            return;
        }
        let password = password_row
            .as_ref()
            .map(|p| p.text().to_string())
            .unwrap_or_default();
        let response = response_row.as_ref().map(text_of);
        let remember = remember_row.as_ref().is_some_and(|r| r.is_active());
        let answer = match (&req.kind, &username_row) {
            (CredentialKind::UserPass { .. }, Some(u)) => CredentialAnswer::UserPass {
                username: u.text().trim().to_string(),
                password,
                response,
            },
            (CredentialKind::PrivateKey, _) => CredentialAnswer::Secret(password),
            _ => CredentialAnswer::Secret(response.unwrap_or_default()),
        };
        core.answer_credentials(&req, answer, remember);
    });

    dialog.present(Some(parent));
    if let Some(w) = first_empty {
        w.grab_focus();
    }
}

pub fn confirm_remove(parent: &impl IsA<gtk::Widget>, name: &str, on_confirm: impl Fn() + 'static) {
    let dialog = adw::AlertDialog::new(
        Some("Remove Profile?"),
        Some(&format!(
            "“{name}” and its saved password will be deleted from this computer. The original file is not affected."
        )),
    );
    dialog.add_responses(&[("cancel", "_Cancel"), ("remove", "_Remove")]);
    dialog.set_response_appearance("remove", adw::ResponseAppearance::Destructive);
    dialog.set_default_response(Some("cancel"));
    dialog.set_close_response("cancel");
    dialog.connect_response(Some("remove"), move |_, _| on_confirm());
    dialog.present(Some(parent));
}
