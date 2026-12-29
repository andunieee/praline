//! Paying and receiving Cassis invoices on the mints' networks.
//!
//! A mint's Cassis network (`cashu::<host>`) is served by the mint's own cdk wallet: it locks the
//! HTLCs of payments and claims the ones it is paid (see [`htlc::CdkWallet`]), so the wallet's
//! ecash is all there is.

use std::{collections::HashSet, sync::Arc};

use cassis_core::{
    Invoice, NetworkId,
    routing::{self, RouteAnnouncement, RouteSearch},
    sats_for_msat, unix_now as now,
};
use cassis_node::node::PayRoute;
use freya_cop::CopUri;
use iroh::PublicKey;
use serde_json::Value;

use super::{
    Engine,
    htlc::CdkWallet,
    invoice,
    mints::host_of,
    store::{
        Blob, BlobKey, CassisDirection, CassisStatus, CassisTx, CassisTxHash, CopSessionId,
        RouteHop, unix_now,
    },
};

/// What paying an invoice would do, for the wallet's payment screen. Everything here comes from
/// the invoice itself, never from the page it was sent with.
#[derive(Clone, Debug)]
pub struct PaymentOffer {
    pub(crate) invoice: Invoice,
    pub amount_sat: u64,
    /// The payee's key.
    pub payee: String,
    pub description: Option<String>,
    pub expires_at: u64,
    /// The mints it can be paid from, best first.
    pub options: Vec<PayOption>,
}

impl PaymentOffer {
    /// Refuse an invoice that pays another payee than the one the link at `uri` names, as a gateway
    /// could send its own (section 5.5.4 of Cassis's `SPEC.md`).
    pub fn check_payee(&self, uri: &CopUri) -> Result<(), String> {
        check_payee(uri, self.invoice.receiver.payee())
    }
}

fn check_payee(uri: &CopUri, payee: &PublicKey) -> Result<(), String> {
    let named: Option<PublicKey> = uri.params.get("payee").and_then(|key| key.parse().ok());
    match named {
        Some(named) if named != *payee => {
            Err("This invoice pays someone else than the link says: it was refused.".into())
        }
        _ => Ok(()),
    }
}

impl PartialEq for PaymentOffer {
    fn eq(&self, other: &Self) -> bool {
        self.invoice.body.payment_hash == other.invoice.body.payment_hash
    }
}

#[derive(Clone, Debug, PartialEq)]
pub struct PayOption {
    pub mint_url: String,
    pub mint_name: String,
    pub balance_sat: u64,
    /// Whether the balance covers the invoice with room for the mint's fees.
    pub enough: bool,
}

/// How many ways to pay an invoice are shown.
const MAX_ROUTES: usize = 5;

/// A way to pay an offer: from one of the mints, over a route to one of the invoice's networks.
#[derive(Clone, Debug, PartialEq)]
pub struct RouteChoice {
    pub mint_url: String,
    pub mint_name: String,
    pub balance_sat: u64,
    /// Whether the balance covers the invoice and the route's fees, with room for the mint's.
    pub enough: bool,
    /// What the routers take, on top of the invoice: zero when it is paid directly.
    pub fee_sat: u64,
    /// The hosts of the networks it passes, the mint's first and the payee's last: only the
    /// mint's when it is paid directly.
    pub path: Vec<String>,
    /// Seconds the hops are expected to add.
    pub wait_secs: u64,
    pub(crate) route: PayRoute,
}

/// How a network is called in a route: the host of its mint.
pub(crate) fn network_label(network: &NetworkId) -> String {
    network
        .host_url()
        .map(|url| host_of(&url))
        .unwrap_or_else(|_| network.to_string())
}

/// The routes to show out of each mint's, best first: the best of every mint, then their second
/// bests, and so on, `max` in all. Within each round those that can be paid and cost the least
/// come first, and so does the list.
fn pick_routes(per_mint: Vec<Vec<RouteChoice>>, max: usize) -> Vec<RouteChoice> {
    let key = |c: &RouteChoice| (!c.enough, c.route.cost_msat(), c.wait_secs);
    let mut queues: Vec<std::vec::IntoIter<RouteChoice>> =
        per_mint.into_iter().map(Vec::into_iter).collect();
    let mut picked = Vec::new();
    while picked.len() < max {
        let mut round: Vec<RouteChoice> = queues.iter_mut().filter_map(Iterator::next).collect();
        if round.is_empty() {
            break;
        }
        round.sort_by_key(key);
        picked.extend(round.into_iter().take(max - picked.len()));
    }
    picked.sort_by_key(key);
    picked
}

/// What the history keeps of a payment besides the invoice.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct PaymentNotes {
    /// Who it is paid to, as the server called itself.
    pub peer: Option<String>,
    /// When paying, the payer's label for it, shown in place of the invoice's description. When
    /// issuing an invoice, its description.
    pub memo: Option<String>,
    /// The COP session it is paid in.
    pub cop_session: Option<String>,
    /// When issuing an invoice on the portal, the iroh key of the wallet that asked for it.
    pub payer: Option<String>,
    /// When issuing an invoice on the portal, the note the payer left with it.
    pub note: Option<String>,
}

/// An invoice that was paid.
#[derive(Clone, Debug, PartialEq)]
pub struct PaidInvoice {
    pub amount_sat: u64,
    pub fee_sat: u64,
}

/// The Cassis network of a mint, if it has one: only mints at the root of their host do.
pub(crate) fn cassis_network(mint_url: &str) -> Option<NetworkId> {
    let host = host_of(mint_url);
    if host.contains('/') {
        return None;
    }
    let id = NetworkId::parse(&format!("cashu::{host}")).ok()?;
    let back = id.host_url().ok()?;
    (back.trim_end_matches('/') == mint_url.trim_end_matches('/')).then_some(id)
}

/// The nostr relays routes are read from, until the user picks their own: the public ones for
/// test money, a paid one for real sats.
pub const DEFAULT_RELAYS: &[&str] = if super::TEST_MONEY {
    &[
        "wss://nos.lol",
        "wss://relay.ditto.pub",
        "wss://relay.primal.net",
    ]
} else {
    &["wss://nostr.wine"]
};

const RELAYS_KEY: &str = "setting/relays";

/// A relay as typed, as a `wss://` URL. A bare host gets `wss://`; any scheme but `ws` and `wss`
/// is not a relay.
pub fn normalize_relay(relay: &str) -> Option<String> {
    let relay = relay.trim();
    if relay.contains(char::is_whitespace) {
        return None;
    }
    let (scheme, host) = relay.split_once("://").unwrap_or(("wss", relay));
    let host = host.trim_end_matches('/');
    if host.is_empty() || !matches!(scheme, "wss" | "ws") {
        return None;
    }
    Some(format!("{scheme}://{host}"))
}

fn route_hop(hop: &RouteAnnouncement) -> RouteHop {
    RouteHop {
        node: hop.node_pubkey.to_string(),
        from: hop.from.0.clone(),
        to: hop.to.0.clone(),
        fee_base_msat: hop.conditional_incoming_fee_msat,
        fee_ppm: hop.conditional_relative_fee_ppm,
    }
}

fn hash_bytes(hex: &str) -> Option<[u8; 32]> {
    lowercase_hex::decode(hex).ok()?.try_into().ok()
}

/// The most the mint's fees can add to paying `amount_sat`: a percent, and a few sats.
fn fee_room(amount_sat: u64) -> u64 {
    amount_sat.div_ceil(100) + 3
}

impl Engine {
    /// Whether the mint pays and is paid with Cassis.
    pub(crate) fn on_cassis(&self, mint_url: &str) -> bool {
        self.0.cassis_mints().contains(mint_url)
    }

    /// The nostr relays Cassis routes are read from.
    pub fn relays(&self) -> Vec<String> {
        self.0
            .db
            .blobs()
            .get(BlobKey(RELAYS_KEY.to_owned()))
            .ok()
            .flatten()
            .and_then(|blob| serde_json::from_slice(&blob.data).ok())
            .unwrap_or_else(|| DEFAULT_RELAYS.iter().map(|r| (*r).to_owned()).collect())
    }

    /// Keep the relays to read Cassis routes from. At least one is needed.
    pub fn set_relays(&self, mut relays: Vec<String>) -> Result<(), String> {
        let mut seen = HashSet::new();
        relays.retain(|relay| seen.insert(relay.clone()));
        if relays.is_empty() {
            return Err("Add at least one relay.".into());
        }
        let data = serde_json::to_vec(&relays).map_err(|e| e.to_string())?;
        self.0
            .db
            .blobs()
            .upsert(&Blob {
                key: BlobKey(RELAYS_KEY.to_owned()),
                kind: "setting".to_owned(),
                group: String::new(),
                data,
            })
            .map(|_| ())
            .map_err(|e| e.to_string())
    }

    /// Put the mint on Cassis, if it can be: its cdk wallet funds the payments and claims the
    /// ones it is paid.
    pub(crate) fn open_cassis(&self, mint_url: &str) {
        if let Err(error) = self.try_open_cassis(mint_url) {
            tracing::warn!("{mint_url} is not on Cassis: {error}");
        }
    }

    fn try_open_cassis(&self, mint_url: &str) -> Result<(), String> {
        let network = cassis_network(mint_url).ok_or("its address is not a plain host")?;
        if self.on_cassis(mint_url) {
            return Ok(());
        }
        let wallet = Arc::new(CdkWallet::new(
            network.clone(),
            self.wallet(mint_url)?,
            &self.0.seed,
        ));
        self.0.node.set_funder(network.clone(), wallet.clone());
        self.0.node.set_receiver(network, wallet);
        // Only now: a mint that failed to open is tried again the next time.
        self.0.cassis_mints().insert(mint_url.to_owned());
        Ok(())
    }

    /// Put every mint the wallet had on Cassis, at startup.
    pub(crate) async fn reopen_networks(self) {
        let urls = cdk::cdk_database::WalletDatabase::get_mints(&self.0.store)
            .await
            .unwrap_or_default()
            .into_keys()
            .map(|url| url.to_string());
        for url in urls {
            self.open_cassis(url.trim_end_matches('/'));
        }
    }

    /// Read an invoice a server sent and work out how it could be paid.
    pub async fn offer(&self, invoice: Value) -> Result<PaymentOffer, String> {
        let invoice: Invoice =
            serde_json::from_value(invoice).map_err(|e| format!("not a Cassis invoice: {e}"))?;
        invoice.verify()?;
        let amount_sat = sats_for_msat(invoice.body.amount_msat);
        // Any mint on Cassis can pay: if the invoice is not on its network, the payment is routed.
        let urls: Vec<String> = self.0.cassis_mints().iter().cloned().collect();
        let mut options = Vec::new();
        for url in urls {
            let summary = self.mint_summary(&url).await?;
            options.push(PayOption {
                enough: summary.balance_sat >= amount_sat + fee_room(amount_sat),
                mint_url: url,
                mint_name: summary.title(),
                balance_sat: summary.balance_sat,
            });
        }
        options.sort_by_key(|o| (!o.enough, std::cmp::Reverse(o.balance_sat)));
        Ok(PaymentOffer {
            amount_sat,
            payee: invoice.receiver.payee().to_string(),
            description: invoice.body.description.clone(),
            expires_at: invoice.body.expires_at,
            invoice,
            options,
        })
    }

    /// The ways to pay an offer, see [`pick_routes`]: up to [`MAX_ROUTES`], at least one from
    /// each mint that has a route. Routes past the direct ones come from the routers announced on
    /// the relays: if they cannot be read, only the direct ones are given.
    pub async fn payment_routes(&self, offer: &PaymentOffer) -> Result<Vec<RouteChoice>, String> {
        let (engine, offer) = (self.clone(), offer.clone());
        self.run(async move {
            let invoice = &offer.invoice;
            let amount_msat = invoice.body.amount_msat;
            let accepted: Vec<NetworkId> = invoice
                .body
                .networks
                .iter()
                .map(|entry| entry.target.network().clone())
                .collect();
            let announcements = match routing::fetch_announcements(&engine.relays()).await {
                Ok(announcements) => announcements,
                Err(error) => {
                    tracing::warn!("reading the routes: {error}");
                    Vec::new()
                }
            };

            let mut per_mint = Vec::new();
            for option in &offer.options {
                let Some(from) = cassis_network(&option.mint_url) else {
                    continue;
                };
                let mut routes = Vec::new();
                if accepted.contains(&from) {
                    let delta = invoice.incoming_delta_for(&from);
                    if let Ok(plan) = routing::plan_route(&[], amount_msat, delta, now()) {
                        routes.push(PayRoute {
                            hops: Vec::new(),
                            network: from.clone(),
                            plan,
                        });
                    }
                }
                let destinations: Vec<NetworkId> =
                    accepted.iter().filter(|n| **n != from).cloned().collect();
                if !destinations.is_empty() && !announcements.is_empty() {
                    let search = RouteSearch::new(
                        announcements.clone(),
                        from.clone(),
                        &destinations,
                        amount_msat,
                    );
                    for (network, hops) in search {
                        if routes.len() >= MAX_ROUTES {
                            break;
                        }
                        let delta = invoice.incoming_delta_for(&network);
                        if let Ok(plan) = routing::plan_route(&hops, amount_msat, delta, now()) {
                            routes.push(PayRoute {
                                hops,
                                network,
                                plan,
                            });
                        }
                    }
                }
                per_mint.push(
                    routes
                        .into_iter()
                        .map(|route| {
                            // Routers keep part of their fee outside what is locked.
                            let upfront: u64 = route
                                .hops
                                .iter()
                                .map(|hop| hop.upfront_always_outgoing_fee_msat)
                                .sum();
                            let fee_sat = sats_for_msat(
                                route.cost_msat().saturating_sub(amount_msat) + upfront,
                            );
                            let mut path = vec![network_label(&from)];
                            path.extend(route.hops.iter().map(|hop| network_label(&hop.to)));
                            RouteChoice {
                                mint_url: option.mint_url.clone(),
                                mint_name: option.mint_name.clone(),
                                balance_sat: option.balance_sat,
                                enough: option.balance_sat
                                    >= offer.amount_sat + fee_sat + fee_room(offer.amount_sat),
                                fee_sat,
                                path,
                                wait_secs: route.expected_wait_secs(),
                                route,
                            }
                        })
                        .collect(),
                );
            }
            Ok(pick_routes(per_mint, MAX_ROUTES))
        })
        .await
    }

    /// Pay an offer from the mint at `mint_url`, over `route` if one was chosen (see
    /// [`Engine::payment_routes`]), else over the best one found now. `notes` go in the history.
    pub async fn pay(
        &self,
        offer: &PaymentOffer,
        mint_url: &str,
        route: Option<RouteChoice>,
        notes: PaymentNotes,
    ) -> Result<PaidInvoice, String> {
        let (engine, offer, mint_url) = (self.clone(), offer.clone(), mint_url.to_owned());
        self.run(async move {
            let network = cassis_network(&mint_url).ok_or("this mint is not on Cassis")?;
            let hash = offer.invoice.body.payment_hash.to_string();
            let before = engine.balance(&mint_url).await?;

            let mut row = CassisTx {
                description: offer.description.clone(),
                peer: notes.peer,
                cop_session: notes.cop_session.map(CopSessionId),
                ..CassisTx::pending(
                    hash,
                    mint_url.clone(),
                    CassisDirection::Sent,
                    offer.amount_sat,
                    offer.expires_at,
                )
            };
            engine
                .0
                .db
                .cassis_txes()
                .upsert(&row)
                .map_err(|e| e.to_string())?;
            // The payer's note is their label for it: the invoice's description stays.
            if notes.memo.is_some() {
                engine.set_label(&row.payment_hash.0, notes.memo)?;
            }

            // The HTLC is funded from the mint's cdk wallet, see [`CdkWallet`].
            let node = &engine.0.node;
            let outcome = match route {
                Some(choice) => {
                    node.pay_with_route(
                        &offer.invoice,
                        &network,
                        &engine.relays(),
                        &choice.route,
                    )
                    .await
                }
                None => {
                    node.pay(&offer.invoice, &network, &engine.relays(), &HashSet::new())
                        .await
                }
            };

            // A payment that could not start has no route; otherwise the report says how far it got.
            let outcome = match outcome {
                Ok(report) => {
                    row.route = report.route.iter().map(route_hop).collect();
                    match report.outcome {
                        Ok(_) => Ok(()),
                        Err(failure) => {
                            if let Some(hop) = &failure.hop {
                                row.failed_hop = u32::try_from(hop.index).ok();
                                row.hop_error = Some(hop.error.to_string());
                            }
                            Err(failure.message)
                        }
                    }
                }
                Err(error) => Err(error),
            };
            match outcome {
                Ok(()) => {
                    let after = engine.balance(&mint_url).await.unwrap_or(before);
                    row.status = CassisStatus::Done;
                    row.fee_sat = before
                        .saturating_sub(after)
                        .saturating_sub(offer.amount_sat);
                    engine
                        .0
                        .db
                        .cassis_txes()
                        .upsert(&row)
                        .map_err(|e| e.to_string())?;
                    Ok(PaidInvoice {
                        amount_sat: offer.amount_sat,
                        fee_sat: row.fee_sat,
                    })
                }
                Err(error) => {
                    // Once proofs are locked the payee can still claim them whatever the report
                    // says, so the payment stays pending until it is claimed or refunded.
                    let payment_hash = row.payment_hash.0.clone();
                    let locked = engine
                        .locked_proofs(|_, hash| hash == payment_hash)
                        .is_ok_and(|proofs| !proofs.is_empty());
                    if !locked {
                        row.status = CassisStatus::Failed;
                    }
                    row.error = Some(error.clone());
                    engine
                        .0
                        .db
                        .cassis_txes()
                        .upsert(&row)
                        .map_err(|e| e.to_string())?;
                    Err(error)
                }
            }
        })
        .await
    }

    /// The mints that can receive a payment a server offers, with their names.
    pub async fn receivable_mints(&self) -> Result<Vec<(String, String)>, String> {
        let mut found = Vec::new();
        for summary in self.mints().await? {
            if cassis_network(&summary.url).is_some() && self.on_cassis(&summary.url) {
                found.push((summary.url.clone(), summary.title()));
            }
        }
        Ok(found)
    }

    /// Make the invoice that answers an `invoicerequest` offering `amount_sat`, payable at any
    /// of the mints at `mint_urls`, with `notes` for the history (the memo is the invoice's
    /// description). Returns it as the JSON to send back.
    pub async fn invoice_for_offer(
        &self,
        mint_urls: &[String],
        amount_sat: u64,
        expires_in: Option<u64>,
        notes: PaymentNotes,
    ) -> Result<Value, String> {
        let invoice = self
            .issue_invoice(mint_urls, amount_sat, expires_in, notes)
            .await?;
        serde_json::to_value(&invoice).map_err(|e| e.to_string())
    }

    /// Where the payment of the invoice for `payment_hash` is, once a payer has committed to it.
    pub fn payment_status(&self, payment_hash: &str) -> Option<CassisStatus> {
        let row = self
            .0
            .db
            .cassis_txes()
            .get(CassisTxHash(payment_hash.to_owned()))
            .ok()??;
        Some(row.status)
    }

    /// Make an invoice for `amount_sat`, payable at any of the mints at `mint_urls`. The notes
    /// come back with the payment, for the history: the memo is also the invoice's description.
    pub(super) async fn issue_invoice(
        &self,
        mint_urls: &[String],
        amount_sat: u64,
        expires_in: Option<u64>,
        notes: PaymentNotes,
    ) -> Result<Invoice, String> {
        let memo = notes.memo;
        let networks = mint_urls
            .iter()
            .map(|url| cassis_network(url).ok_or(format!("{} is not on Cassis", host_of(url))))
            .collect::<Result<Vec<_>, _>>()?;
        if networks.is_empty() {
            return Err("choose a mint to receive at".into());
        }
        let engine = self.clone();
        self.run(async move {
            let expires_at = unix_now() + expires_in.unwrap_or(15 * 60).clamp(60, 24 * 3600);
            let (metadata, preimage) = invoice::issue(
                &invoice::invoice_secret(&engine.0.seed),
                invoice::Terms {
                    amount_msat: amount_sat * 1000,
                    expires_at,
                    memo: memo.clone(),
                    peer: notes.peer,
                    session: notes.cop_session,
                    payer: notes.payer,
                    note: notes.note,
                },
            )?;
            // Nothing of the invoice is kept: the metadata brings it back with the payment.
            engine
                .0
                .node
                .build_invoice(
                    &networks,
                    preimage.sha256(),
                    amount_sat * 1000,
                    expires_at,
                    memo,
                    Some(metadata),
                )
                .await
        })
        .await
    }

    /// Settle the records of Cassis payments with what the node knows of them.
    pub(crate) async fn reconcile_cassis(&self) {
        let now = unix_now();
        let Ok(rows) = self.0.db.cassis_txes().all() else {
            return;
        };
        for mut row in rows.into_iter().filter(|r| r.status != CassisStatus::Done) {
            let done = hash_bytes(&row.payment_hash.0).is_some_and(|hash| {
                self.0
                    .node
                    .db()
                    .transactions()
                    .get(cassis_node::db::TransactionHash(hash))
                    .ok()
                    .flatten()
                    .is_some()
            });
            // A payment marked failed may still have been claimed: the node has the last word.
            if done {
                row.status = CassisStatus::Done;
                row.error = None;
            } else if row.status != CassisStatus::Pending {
                continue;
            } else if row.direction == CassisDirection::Sent
                && self
                    .locked_proofs(|_, hash| hash == row.payment_hash.0.as_str())
                    .is_ok_and(|proofs| !proofs.is_empty())
            {
                // Locked proofs can be claimed until they are refunded, invoice expired or not.
                continue;
            } else if row.error.is_some() {
                // It reported an error after locking, and no proofs are left: they were refunded.
                row.status = CassisStatus::Failed;
            } else if row.expires_at + 3600 < now {
                row.status = CassisStatus::Failed;
                row.error = Some("expired".into());
            } else {
                continue;
            }
            let _ = self.0.db.cassis_txes().upsert(&row);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn refuses_invoices_of_another_payee_than_the_links() {
        let key = |byte: u8| cassis_core::offline::endpoint_public_key(&[byte; 32]);
        let link = |params: &str| CopUri::parse(&format!("cop://{}{params}", key(1))).unwrap();
        let gateway = link(&format!("#payee={}&amount_msat=21000", key(2)));
        assert!(check_payee(&gateway, &key(2)).is_ok());
        assert!(check_payee(&gateway, &key(1)).is_err());
        assert!(check_payee(&link(""), &key(1)).is_ok());
        assert!(check_payee(&link("#payee=table+4"), &key(1)).is_ok());
    }

    #[test]
    fn normalizes_relays() {
        assert_eq!(normalize_relay("nos.lol").as_deref(), Some("wss://nos.lol"));
        assert_eq!(
            normalize_relay("  wss://relay.primal.net/ ").as_deref(),
            Some("wss://relay.primal.net")
        );
        assert_eq!(
            normalize_relay("ws://localhost:7777").as_deref(),
            Some("ws://localhost:7777")
        );
        assert_eq!(normalize_relay("https://relay.example.com"), None);
        assert_eq!(normalize_relay("wss://"), None);
        assert_eq!(normalize_relay(""), None);
        assert_eq!(normalize_relay("nos .lol"), None);
    }

    #[test]
    fn only_mints_at_the_root_of_their_host_are_on_cassis() {
        let network = cassis_network("https://mint.example.com").unwrap();
        assert_eq!(network.0, "cashu::mint.example.com");
        assert_eq!(cassis_network("https://mint.example.com/"), Some(network));
        assert_eq!(cassis_network("https://mint.example.com/sat"), None);
        // The network names a host, and the host an https URL.
        assert_eq!(cassis_network("http://mint.example.com"), None);
    }

    #[test]
    fn decodes_payment_hashes() {
        let hash = [0xab; 32];
        assert_eq!(hash_bytes(&lowercase_hex::encode(hash)), Some(hash));
        assert_eq!(hash_bytes("abab"), None);
        assert_eq!(hash_bytes("not hex"), None);
    }

    /// A route from `mint` costing `cost` msat over the invoice's 1000.
    fn choice(mint: &str, cost: u64, enough: bool) -> RouteChoice {
        RouteChoice {
            mint_url: mint.to_owned(),
            mint_name: mint.to_owned(),
            balance_sat: 0,
            enough,
            fee_sat: 0,
            path: Vec::new(),
            wait_secs: 0,
            route: PayRoute {
                hops: Vec::new(),
                network: NetworkId::parse("cashu::mint.example").unwrap(),
                plan: routing::RoutePlan {
                    amounts: vec![cost, 1000],
                    expiries: Vec::new(),
                    upfront_refuelings_msat: Vec::new(),
                },
            },
        }
    }

    fn picked(per_mint: Vec<Vec<RouteChoice>>) -> Vec<(String, u64)> {
        pick_routes(per_mint, MAX_ROUTES)
            .into_iter()
            .map(|c| (c.mint_url, c.route.cost_msat()))
            .collect()
    }

    #[test]
    fn every_mint_gets_its_best_route_then_the_second_bests_fill_up() {
        let a = (1..=5).map(|i| choice("a", 1000 + i, true)).collect();
        let b = vec![choice("b", 1100, true), choice("b", 1200, true)];
        let c = vec![choice("c", 1500, true)];
        assert_eq!(
            picked(vec![a, b, Vec::new(), c]),
            [
                ("a".into(), 1001),
                ("a".into(), 1002),
                ("b".into(), 1100),
                ("b".into(), 1200),
                ("c".into(), 1500),
            ]
        );
    }

    #[test]
    fn with_more_mints_than_routes_shown_the_cheapest_that_can_pay_win() {
        let mints: Vec<Vec<RouteChoice>> = (0..7)
            .map(|i| vec![choice(&format!("m{i}"), 1000 + i, i != 0)])
            .collect();
        let shown: Vec<String> = picked(mints).into_iter().map(|(m, _)| m).collect();
        assert_eq!(shown, ["m1", "m2", "m3", "m4", "m5"]);
    }
}
