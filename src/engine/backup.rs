//! The mints, backed up on nostr relays as NUT-27 has it, so that the recovery phrase finds them
//! again: each time the list changes it is published, encrypted to a key from the seed, and a
//! wallet restored from the phrase reads it back and restores its proofs at each mint (NUT-09,
//! NUT-13).

use std::{
    path::Path,
    sync::atomic::{AtomicBool, Ordering},
    time::Duration,
};

use bitcoin::hashes::{Hash, sha256};
use ritualistic::{
    EventTemplate, Filter, Kind, PublishOptions, SecretKey, SubscriptionOptions, TagQuery, Tags,
    Timestamp, message_encryption,
};
use serde::{Deserialize, Serialize};

use super::{Engine, TEST_MONEY, mints::host_of, mints::mint_title, store::unix_now};

/// Public relays the backup is kept on, apart from the ones routes are announced on.
const BACKUP_RELAYS: &[&str] = &[
    "wss://relay.damus.io",
    "wss://nostr.mom",
    "wss://relay.snort.social",
    "wss://offchain.pub",
];

/// What the seed is hashed with into the key of the backup, see NUT-27.
const KEY_TAG: &[u8] = b"cashu-mint-backup";
/// Application-specific data (NIP-78), addressable by its `d` tag.
const BACKUP_KIND: u16 = 30078;
/// The `d` tag of NUT-27. The build for test money keeps a list of its own, so that the same
/// phrase in both builds does not put test mints in the place of the real ones.
const IDENTIFIER: &str = if TEST_MONEY {
    "praline-test-mint-list"
} else {
    "mint-list"
};
const RELAY_TIMEOUT: Duration = Duration::from_secs(15);

/// In the wallet's folder while a wallet restored from its phrase has not looked for its mints
/// yet: written with the phrase, removed once [`Engine::restore`] is done.
const RESTORING_FILE: &str = "restoring";
/// In the wallet's folder for good once it was restored from its phrase: the proofs at each mint
/// added after are restored too, since the phrase may have been used there before.
const RESTORED_FILE: &str = "restored";
/// In the wallet's folder while the list of mints changed and is not backed up yet: tried again
/// on the next start.
const BACKUP_DUE_FILE: &str = "backup-due";

/// The plaintext of the backup event.
#[derive(Serialize, Deserialize)]
struct MintBackup {
    mints: Vec<String>,
    timestamp: u64,
}

/// What publishing the backup needs to stay in order.
#[derive(Default)]
pub(crate) struct Backups {
    /// Whether the list changed since it was last published.
    due: AtomicBool,
    /// Held while publishing, with the `created_at` of the last event: a newer one must be later
    /// for relays to keep it.
    last: tokio::sync::Mutex<u32>,
}

/// One mint of the backup and what was found at it.
#[derive(Clone, PartialEq)]
pub struct RestoredMint {
    pub title: String,
    /// The sats found unspent, or why the mint could not be restored.
    pub result: Result<u64, String>,
}

/// What [`Engine::restore`] found.
#[derive(Clone, PartialEq)]
pub struct RestoreReport {
    /// Whether a backup of the mints was found on the relays.
    pub found: bool,
    pub mints: Vec<RestoredMint>,
}

/// Write the config of a wallet restored from `phrase` into `dir`, which has none yet, for
/// [`Engine::start`] to open.
pub fn write_recovery_phrase(dir: &Path, phrase: &str) -> Result<(), String> {
    let words = phrase.split_whitespace().collect::<Vec<_>>().join(" ");
    let mnemonic = bip39::Mnemonic::parse(words.to_lowercase())
        .map_err(|e| format!("this is not a recovery phrase: {e}"))?;
    let home = dir.join("cassis");
    std::fs::create_dir_all(&home).map_err(|e| format!("create {}: {e}", home.display()))?;
    for marker in [RESTORING_FILE, RESTORED_FILE] {
        std::fs::write(dir.join(marker), "").map_err(|e| format!("write {marker}: {e}"))?;
    }
    cassis_wallet::config::write_private(
        &home.join(cassis_wallet::config::FILE),
        &format!("mnemonic = \"{mnemonic}\"\n"),
    )
}

/// Whether the wallet in `dir` was made already, so that it opens without asking how.
pub fn wallet_exists(dir: &Path) -> bool {
    dir.join("cassis")
        .join(cassis_wallet::config::FILE)
        .exists()
}

/// The key the backup is signed and encrypted with, from the seed as NUT-27 has it.
fn backup_key(seed: &[u8; 64]) -> Result<SecretKey, String> {
    let mut data = seed.to_vec();
    data.extend_from_slice(KEY_TAG);
    SecretKey::from_bytes(sha256::Hash::hash(&data).to_byte_array()).map_err(|e| e.to_string())
}

impl Engine {
    fn marker(&self, name: &str) -> bool {
        self.0.dir.join(name).exists()
    }

    fn set_marker(&self, name: &str, on: bool) {
        let path = self.0.dir.join(name);
        let result = if on {
            std::fs::write(&path, "")
        } else {
            std::fs::remove_file(&path).or_else(|e| match e.kind() {
                std::io::ErrorKind::NotFound => Ok(()),
                _ => Err(e),
            })
        };
        if let Err(error) = result {
            tracing::warn!("{}: {error}", path.display());
        }
    }

    /// Whether the wallet was restored from its phrase and has not looked for its mints yet.
    pub fn restore_pending(&self) -> bool {
        self.marker(RESTORING_FILE)
    }

    /// Whether the wallet was restored from its phrase.
    pub(crate) fn restored(&self) -> bool {
        self.marker(RESTORED_FILE)
    }

    /// Back up the mints, in their order, in the background: the latest list wins.
    pub(crate) fn back_up_mints(&self) {
        self.0.backups.due.store(true, Ordering::SeqCst);
        self.set_marker(BACKUP_DUE_FILE, true);
        let engine = self.clone();
        self.0.runtime.spawn(async move {
            let mut last = engine.0.backups.last.lock().await;
            // A later change already published the list, or a restore is under way, adding back
            // what the backup holds.
            if !engine.0.backups.due.swap(false, Ordering::SeqCst) || engine.restore_pending() {
                return;
            }
            match engine.publish_backup(&mut last).await {
                Ok(()) => {
                    if !engine.0.backups.due.load(Ordering::SeqCst) {
                        engine.set_marker(BACKUP_DUE_FILE, false);
                    }
                }
                Err(error) => tracing::warn!("backing up the mints: {error}"),
            }
        });
    }

    /// Back up the mints if the last change of the list was not, at startup.
    pub(crate) fn back_up_mints_if_due(&self) {
        if self.marker(BACKUP_DUE_FILE) {
            self.back_up_mints();
        }
    }

    async fn publish_backup(&self, last: &mut u32) -> Result<(), String> {
        let key = backup_key(&self.0.seed)?;
        let backup = MintBackup {
            mints: self.mint_urls().await?,
            timestamp: unix_now(),
        };
        let plaintext = serde_json::to_string(&backup).map_err(|e| e.to_string())?;
        let conversation = message_encryption::generate_conversation_key(&key.pubkey(), &key);
        let content = message_encryption::encrypt(&plaintext, &conversation, None)
            .map_err(|e| e.to_string())?;
        let created_at = (unix_now() as u32).max(*last + 1);
        let event = EventTemplate {
            created_at: Timestamp(created_at),
            kind: Kind(BACKUP_KIND),
            tags: Tags(vec![
                vec!["d".to_owned(), IDENTIFIER.to_owned()],
                vec!["client".to_owned(), "praline".to_owned()],
            ]),
            content,
        }
        .finalize(&key);
        *last = created_at;

        let mut pool = ritualistic::Network::new();
        let mut replies = pool
            .publish_many(BACKUP_RELAYS, event, PublishOptions::default())
            .await;
        let mut accepted = 0;
        let _ = tokio::time::timeout(RELAY_TIMEOUT, async {
            while let Some(reply) = replies.recv().await {
                match reply.error {
                    None => accepted += 1,
                    Some(error) => {
                        tracing::debug!("{} refused the backup: {error}", reply.relay_url)
                    }
                }
            }
        })
        .await;
        if accepted == 0 {
            return Err("no relay took it".into());
        }
        tracing::info!(
            "backed up {} mints on {accepted} relays",
            backup.mints.len()
        );
        Ok(())
    }

    /// The mints of the newest backup on the relays, if one is found.
    async fn fetch_backup(&self) -> Result<Option<Vec<String>>, String> {
        let key = backup_key(&self.0.seed)?;
        let pubkey = key.pubkey();
        let filter = Filter {
            kinds: Some(vec![Kind(BACKUP_KIND)]),
            authors: Some(vec![pubkey]),
            tags: Some(vec![TagQuery("d".to_owned(), vec![IDENTIFIER.to_owned()])]),
            ..Default::default()
        };
        let pool = ritualistic::Network::new();
        let events = tokio::time::timeout(
            RELAY_TIMEOUT,
            pool.query(BACKUP_RELAYS, filter, SubscriptionOptions::default()),
        )
        .await
        .unwrap_or_default();
        let conversation = message_encryption::generate_conversation_key(&pubkey, &key);
        // `query` sorts the newest first.
        Ok(events
            .iter()
            .filter(|event| event.pubkey == pubkey && event.verify_signature())
            .find_map(|event| {
                let plaintext = message_encryption::decrypt(&event.content, &conversation).ok()?;
                serde_json::from_str::<MintBackup>(&plaintext).ok()
            })
            .map(|backup| backup.mints))
    }

    /// Look for the mints backed up with the phrase, add them back and restore the proofs the
    /// wallet holds at each. Until [`Engine::finish_restore`], it is done again at each start.
    pub async fn restore(&self) -> Result<RestoreReport, String> {
        let engine = self.clone();
        self.run(async move {
            let Some(urls) = engine.fetch_backup().await? else {
                return Ok(RestoreReport {
                    found: false,
                    mints: Vec::new(),
                });
            };
            let mut mints = Vec::with_capacity(urls.len());
            let mut added = Vec::with_capacity(urls.len());
            for url in &urls {
                let (title, result) = match engine.put_mint(url, |_| {}).await {
                    Ok(url) => {
                        let result = engine.recover_proofs(&url).await;
                        let title = engine.mint_summary(&url).await.map(|m| m.title());
                        added.push(url.clone());
                        (
                            title.unwrap_or_else(|_| mint_title(&host_of(&url), None)),
                            result,
                        )
                    }
                    Err(error) => (mint_title(&host_of(url), None), Err(error)),
                };
                mints.push(RestoredMint { title, result });
            }
            engine.store_mint_order(&added)?;
            Ok(RestoreReport { found: true, mints })
        })
        .await
    }

    /// Open the wallet as usual from now on, without looking for its mints again. A mint not
    /// restored is restored when added again by hand, see [`Engine::restored`].
    pub fn finish_restore(&self) {
        self.set_marker(RESTORING_FILE, false);
    }

    /// Restore the proofs the wallet holds at `url` from the seed. Returns the sats found unspent.
    pub(crate) async fn recover_proofs(&self, url: &str) -> Result<u64, String> {
        let restored = self
            .wallet(url)?
            .restore()
            .await
            .map_err(|e| format!("restoring: {e}"))?;
        self.changed();
        Ok(u64::from(restored.unspent))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn backup_key_follows_nut27() {
        let seed = bip39::Mnemonic::parse(
            "half depart obvious quality work element tank gorilla view sugar picture humble",
        )
        .unwrap()
        .to_seed("");
        let key = backup_key(&seed).unwrap();
        assert_eq!(
            key.to_hex(),
            "e7ca79469a270b36617e4227ff2f068d3bcbb6b072c8584190b0203597c53c0d"
        );
        assert_eq!(
            key.pubkey().to_hex(),
            "0767277aaed200af7a8843491745272fc1ad2c7bfe340225e6f34f3a9a273aed"
        );
    }

    #[test]
    fn phrase_is_checked_before_anything_is_written() {
        let dir = std::env::temp_dir().join(format!("praline-phrase-{}", unix_now()));
        assert!(write_recovery_phrase(&dir, "not a phrase").is_err());
        assert!(!dir.exists());
    }

    /// A wallet backs up its mint on the relays, and another restored from its phrase finds it
    /// there. Run with `cargo test --lib -- --ignored --nocapture backup_round_trip`.
    #[test]
    #[ignore = "needs the network"]
    fn backup_round_trip() {
        let stamp = unix_now();
        let first = std::env::temp_dir().join(format!("praline-backup-{stamp}"));
        let engine = Engine::start(&first).expect("start");
        let url = "https://testnut.cashudevkit.org";
        engine.run_blocking(engine.add_mint(url)).expect("add mint");
        let phrase = engine.recovery_phrase();
        while engine.marker(BACKUP_DUE_FILE) {
            std::thread::sleep(Duration::from_millis(500));
        }

        let second = std::env::temp_dir().join(format!("praline-restore-{stamp}"));
        write_recovery_phrase(&second, &phrase).expect("phrase");
        let restored = Engine::start(&second).expect("start restored");
        assert!(restored.restore_pending());
        let report = restored.run_blocking(restored.restore()).expect("restore");
        assert!(report.found);
        assert_eq!(report.mints.len(), 1);
        assert!(
            report.mints[0].result.is_ok(),
            "{:?}",
            report.mints[0].result
        );
        restored.finish_restore();
        assert!(!restored.restore_pending());
        assert!(restored.restored());
    }
}
