//! The wallet's registration with a gateway, see [`gateway`].

use std::time::{Duration, Instant};

use cassis_core::{NetworkId, sats_for_msat};
use freya_cop::CopUri;

use super::{
    Engine,
    cassis::cassis_network,
    gateway::{self, Claimed, GatewayAccount, Providers, Registration},
    store::{Blob, BlobKey, CassisDirection, CassisStatus, CassisTx, CassisTxHash, unix_now},
};

pub const SUGGESTED_GATEWAY: &str = if super::TEST_MONEY {
    "gateway.test.cassis.cash"
} else {
    "gateway.cassis.cash"
};
pub const SUGGESTED_PREIMAGE_SERVER: &str = if super::TEST_MONEY {
    "preimage-server.test.cassis.cash"
} else {
    "preimage-server.cassis.cash"
};

/// The longest the wallet asks to be able to stay closed: gateways may allow less.
const MAX_OFFLINE_SECS: u64 = 30 * 24 * 3600;
const REDEEM_EVERY: Duration = Duration::from_secs(30);
/// How often payments that expired are looked for too.
const REDEEM_EXPIRED_EVERY: Duration = Duration::from_secs(3600);
const KEY: &str = "setting/gateway";

/// What the wallet keeps in memory of its gateway.
#[derive(Default)]
pub(crate) struct Offline {
    /// Held while the registration changes.
    changing: tokio::sync::Mutex<()>,
    /// Held while payments are claimed, with those claimed so far: when, and the sats.
    claimed: tokio::sync::Mutex<Vec<(u64, u64)>>,
    /// When payments that expired were last looked for.
    expired_at: std::sync::Mutex<Option<Instant>>,
}

impl Offline {
    fn expired_at(&self) -> std::sync::MutexGuard<'_, Option<Instant>> {
        self.expired_at.lock().unwrap_or_else(|e| e.into_inner())
    }
}

impl Engine {
    fn registration(&self) -> Option<Registration> {
        let blob = self.0.db.blobs().get(BlobKey(KEY.to_owned())).ok()??;
        serde_json::from_slice(&blob.data).ok()?
    }

    fn set_registration(&self, registration: Option<&Registration>) -> Result<(), String> {
        let data = serde_json::to_vec(&registration).map_err(|e| e.to_string())?;
        self.0
            .db
            .blobs()
            .upsert(&Blob {
                key: BlobKey(KEY.to_owned()),
                kind: "setting".to_owned(),
                group: String::new(),
                data,
            })
            .map(|_| ())
            .map_err(|e| e.to_string())
    }

    /// The networks of every mint found on Cassis so far.
    fn offline_networks(&self) -> Vec<NetworkId> {
        self.0
            .cassis_mints()
            .iter()
            .filter_map(|url| cassis_network(url))
            .collect()
    }

    /// The gateway the wallet is paid through while it is closed, if it signed up with one.
    pub fn gateway_account(&self) -> Option<GatewayAccount> {
        self.registration()?.account(&self.0.node)
    }

    /// Whether `uri` is the private link to the user's account at the gateway.
    pub(super) fn is_gateway_management(&self, uri: &CopUri) -> bool {
        self.gateway_account()
            .and_then(|account| CopUri::parse(&account.management?).ok())
            .is_some_and(|management| management == *uri)
    }

    /// Sign up with `providers`, in place of those it had.
    pub async fn register_gateway(&self, providers: Providers) -> Result<(), String> {
        let engine = self.clone();
        self.run(async move {
            let _changing = engine.0.offline.changing.lock().await;
            let node = &engine.0.node;
            let old = engine.registration();
            let networks = engine.offline_networks();
            let new = gateway::register(node, providers, &networks, MAX_OFFLINE_SECS).await?;
            engine.set_registration(Some(&new))?;
            if let Some(old) = old
                && let Err(error) = old.revoke(node).await
            {
                tracing::warn!("leaving the previous gateway: {error}");
            }
            Ok(())
        })
        .await
    }

    /// Stop being paid through the gateway. What it took already is still claimed.
    pub async fn leave_gateway(&self) -> Result<(), String> {
        let engine = self.clone();
        self.run(async move {
            let _changing = engine.0.offline.changing.lock().await;
            if let Some(registration) = engine.registration() {
                registration.revoke(&engine.0.node).await?;
            }
            engine.set_registration(None)
        })
        .await
    }

    /// Whether the gateway can take a payment now, and the currencies it converts from.
    pub async fn check_gateway(&self) -> Result<Vec<String>, String> {
        let registration = self.registration().ok_or("There is no gateway set.")?;
        let engine = self.clone();
        self.run(async move { registration.check(&engine.0.node).await })
            .await
    }

    /// Claim what the gateway took. Returns the sats claimed since `since`, now or before.
    pub async fn redeem_offline(&self, since: u64) -> Result<u64, String> {
        let engine = self.clone();
        self.run(async move {
            let mut claimed = engine.0.offline.claimed.lock().await;
            let networks = engine.offline_networks();
            let expired = engine
                .0
                .offline
                .expired_at()
                .is_none_or(|at| at.elapsed() >= REDEEM_EXPIRED_EVERY);
            let new = gateway::redeem(&engine.0.node, &networks, expired).await;
            if expired && new.is_ok() {
                *engine.0.offline.expired_at() = Some(Instant::now());
            }
            for payment in new.iter().flatten() {
                engine.record_offline(payment);
                claimed.push((unix_now(), sats_for_msat(payment.amount_msat)));
            }
            if new.as_ref().is_ok_and(|new| !new.is_empty()) {
                engine.changed();
            }
            let total = claimed
                .iter()
                .filter(|(at, _)| *at >= since)
                .map(|(_, sats)| sats)
                .sum();
            if total == 0 {
                new.map(|_| 0)
            } else {
                Ok(total)
            }
        })
        .await
    }

    fn record_offline(&self, payment: &Claimed) {
        let hash = CassisTxHash(payment.payment_hash.clone());
        if self
            .0
            .db
            .cassis_txes()
            .contains(hash.clone())
            .unwrap_or(false)
        {
            return;
        }
        let mint_url = self
            .0
            .cassis_mints()
            .iter()
            .find(|url| cassis_network(url).is_some_and(|n| n == payment.network))
            .cloned();
        let Some(mint_url) = mint_url else {
            return;
        };
        let row = CassisTx {
            peer: self.registration().map(|r| r.providers.gateway),
            status: CassisStatus::Done,
            ..CassisTx::pending(
                hash.0,
                mint_url,
                CassisDirection::Received,
                sats_for_msat(payment.amount_msat),
                unix_now(),
            )
        };
        if let Err(error) = self.0.db.cassis_txes().upsert(&row) {
            tracing::warn!("recording an offline payment: {error}");
        }
    }

    async fn renew_gateway(&self) -> Result<(), String> {
        let _changing = self.0.offline.changing.lock().await;
        let Some(registration) = self.registration() else {
            return Ok(());
        };
        let mints = self.mint_urls().await?;
        let kept: Vec<_> = mints.iter().filter_map(|url| cassis_network(url)).collect();
        let renewed = registration
            .renewed(
                &self.0.node,
                &self.offline_networks(),
                &kept,
                MAX_OFFLINE_SECS,
            )
            .await?;
        match renewed {
            Some(renewed) => self.set_registration(Some(&renewed)),
            None => Ok(()),
        }
    }

    /// Claim what the gateway takes, and keep the registration good, while the app is open.
    pub(crate) async fn offline_upkeep(self) {
        loop {
            if let Err(error) = self.redeem_offline(0).await {
                tracing::warn!("claiming offline payments: {error}");
            }
            if let Err(error) = self.renew_gateway().await {
                tracing::warn!("renewing the registration at the gateway: {error}");
            }
            tokio::time::sleep(REDEEM_EVERY).await;
        }
    }
}
