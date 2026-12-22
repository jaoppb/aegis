//! The sysfs link and the wait for it to go.

use std::path::Path;
use std::time::Duration;

use aegis_adapters::{SysfsLink, until_lost};
use aegis_application::{LinkWatch, Presence, TailnetLink};

pub mod temp_root;
use temp_root::TempRoot;

#[cfg(test)]
fn runtime() -> tokio::runtime::Runtime {
    tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .unwrap()
}

/// A fresh interface directory that holds `interface` when one is given.
#[cfg(test)]
async fn interfaces(name: &str, interface: Option<&str>) -> TempRoot {
    let directory = TempRoot::new(&format!("link-{name}"));
    tokio::fs::create_dir_all(&directory).await.unwrap();
    if let Some(listed) = interface {
        tokio::fs::create_dir_all(directory.join(listed))
            .await
            .unwrap();
    }
    directory
}

#[cfg(test)]
async fn ends_within(directory: &Path, limit: Duration) -> bool {
    let watch = LinkWatch::new(SysfsLink::under(directory));
    let waiting = until_lost(watch, Duration::from_millis(10));
    tokio::time::timeout(limit, waiting).await.is_ok()
}

#[cfg(test)]
async fn presence_follows_the_listing() -> (Presence, Presence) {
    let directory = interfaces("listed", Some("tailscale0")).await;
    let link = SysfsLink::under(directory.to_path_buf());
    let before = link.presence().await;
    tokio::fs::remove_dir_all(directory.join("tailscale0"))
        .await
        .unwrap();
    (before, link.presence().await)
}

#[cfg(test)]
async fn wait_for_a_removal() -> bool {
    let directory = interfaces("goes", Some("tailscale0")).await;
    let interface = directory.join("tailscale0");
    let remover = tokio::spawn(async move {
        tokio::time::sleep(Duration::from_millis(100)).await;
        tokio::fs::remove_dir_all(interface).await.unwrap();
    });
    let ended = ends_within(&directory, Duration::from_secs(5)).await;
    remover.await.unwrap();
    ended
}

#[cfg(test)]
async fn wait_without_an_interface() -> bool {
    let directory = interfaces("never", None).await;
    ends_within(&directory, Duration::from_millis(200)).await
}

#[cfg(test)]
mod cases {
    use super::*;

    #[test]
    fn the_link_is_present_while_tailscale0_is_listed() {
        let seen = runtime().block_on(presence_follows_the_listing());
        assert_eq!(seen, (Presence::Present, Presence::Absent));
    }

    #[test]
    fn the_wait_ends_when_the_interface_goes() {
        assert!(runtime().block_on(wait_for_a_removal()));
    }

    #[test]
    fn the_wait_does_not_end_for_a_namespace_without_the_interface() {
        assert!(!runtime().block_on(wait_without_an_interface()));
    }
}
