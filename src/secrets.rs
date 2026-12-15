//! Password storage in the desktop keyring (Secret Service via `oo7`).
//!
//! All functions are blocking and must be called off the GTK main thread,
//! e.g. through [`gio::spawn_blocking`].

use anyhow::{Context, Result};
use std::sync::OnceLock;

use crate::config::APP_ID;

fn runtime() -> &'static tokio::runtime::Runtime {
    static RT: OnceLock<tokio::runtime::Runtime> = OnceLock::new();
    RT.get_or_init(|| {
        tokio::runtime::Builder::new_multi_thread()
            .worker_threads(1)
            .thread_name("keyring")
            .enable_all()
            .build()
            .expect("failed to start keyring runtime")
    })
}

fn attributes(profile_id: &str) -> [(&'static str, String); 2] {
    [
        ("application", APP_ID.to_string()),
        ("profile-id", profile_id.to_string()),
    ]
}

async fn keyring() -> Result<oo7::Keyring> {
    let keyring = oo7::Keyring::new()
        .await
        .context("Secret Service unavailable")?;
    keyring.unlock().await.context("Keyring is locked")?;
    Ok(keyring)
}

pub fn store_password(profile_id: &str, profile_name: &str, password: &str) -> Result<()> {
    runtime().block_on(async {
        let keyring = keyring().await?;
        keyring
            .create_item(
                &format!("OpenVPN password for {profile_name}"),
                &attributes(profile_id),
                password,
                true,
            )
            .await
            .context("Failed to store password")?;
        Ok(())
    })
}

pub fn lookup_password(profile_id: &str) -> Result<Option<String>> {
    runtime().block_on(async {
        let keyring = keyring().await?;
        let items = keyring.search_items(&attributes(profile_id)).await?;
        let Some(item) = items.first() else {
            return Ok(None);
        };
        let secret = item.secret().await?;
        Ok(Some(
            String::from_utf8_lossy(secret.as_bytes()).into_owned(),
        ))
    })
}

pub fn delete_password(profile_id: &str) -> Result<()> {
    runtime().block_on(async {
        let keyring = keyring().await?;
        keyring.delete(&attributes(profile_id)).await?;
        Ok(())
    })
}
