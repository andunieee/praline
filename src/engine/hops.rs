//! The routers that connect a mint to the others, from the routes they announce on the relays.

use cassis_core::routing::{self, RouteAnnouncement};

use super::{
    Engine, TEST_MONEY,
    cassis::{cassis_network, network_label},
};

/// A hop a router offers between a mint and another network.
#[derive(Clone, Debug, PartialEq)]
pub struct MintHop {
    /// The router's name, or its autoname if it published none.
    pub router: String,
    /// A hue in degrees to tell the router apart at a glance.
    pub router_hue: u16,
    /// The other side of the hop: the host of its mint.
    pub other: String,
    pub fee_base_msat: u64,
    pub fee_ppm: u64,
    pub min_msat: u64,
    /// Seconds it is expected to add to a payment.
    pub wait_secs: u64,
}

/// The hops of a mint, by direction.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct MintHops {
    /// From this mint to others: what paying from it can reach.
    pub outgoing: Vec<MintHop>,
    /// From others to this mint: what it can be paid from.
    pub incoming: Vec<MintHop>,
}

impl MintHops {
    /// How many routers there are, and how many other networks they reach, in either direction.
    pub fn counts(&self) -> (usize, usize) {
        let mut routers: Vec<&str> = Vec::new();
        let mut others: Vec<&str> = Vec::new();
        for hop in self.outgoing.iter().chain(&self.incoming) {
            if !routers.contains(&&*hop.router) {
                routers.push(&hop.router);
            }
            if !others.contains(&&*hop.other) {
                others.push(&hop.other);
            }
        }
        (routers.len(), others.len())
    }
}

impl Engine {
    /// The hops announced to and from a mint, cheapest first for each other mint, or `None` if
    /// the mint has no Cassis network.
    pub async fn mint_hops(&self, mint_url: &str) -> Result<Option<MintHops>, String> {
        let Some(network) = cassis_network(mint_url) else {
            return Ok(None);
        };
        let relays = self.relays();
        self.run(async move {
            let announcements: Vec<RouteAnnouncement> = routing::fetch_announcements(&relays)
                .await?
                .into_iter()
                .filter(|a| (a.from == network) != (a.to == network))
                // The relays of real sats may carry routers of test money too.
                .filter(|a| TEST_MONEY || !a.test_money)
                .collect();

            // The name each router published, asked of all at once.
            let mut names = tokio::task::JoinSet::new();
            let mut asked = Vec::new();
            for announcement in &announcements {
                if !asked.contains(&announcement.node_pubkey) {
                    asked.push(announcement.node_pubkey);
                    let announcement = announcement.clone();
                    names.spawn(
                        async move { (announcement.node_pubkey, announcement.name().await) },
                    );
                }
            }
            let names: Vec<_> = names.join_all().await;

            let mut hops = MintHops::default();
            for announcement in announcements {
                let outgoing = announcement.from == network;
                let router = names
                    .iter()
                    .find(|(key, _)| *key == announcement.node_pubkey)
                    .and_then(|(_, name)| name.clone())
                    .unwrap_or_else(|| announcement.autoname());
                let hop = MintHop {
                    router,
                    router_hue: announcement.autohue(),
                    other: network_label(if outgoing {
                        &announcement.to
                    } else {
                        &announcement.from
                    }),
                    fee_base_msat: announcement.conditional_incoming_fee_msat
                        + announcement.upfront_always_outgoing_fee_msat,
                    fee_ppm: announcement.conditional_relative_fee_ppm,
                    min_msat: announcement.min_htlc_msat,
                    wait_secs: announcement.expected_wait_secs(),
                };
                if outgoing {
                    hops.outgoing.push(hop);
                } else {
                    hops.incoming.push(hop);
                }
            }
            for list in [&mut hops.outgoing, &mut hops.incoming] {
                list.sort_by(|a, b| {
                    (&a.other, a.fee_base_msat, a.fee_ppm, &a.router).cmp(&(
                        &b.other,
                        b.fee_base_msat,
                        b.fee_ppm,
                        &b.router,
                    ))
                });
            }
            Ok(Some(hops))
        })
        .await
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::engine::DEFAULT_RELAYS;

    /// The hops of every mint routed to or from, against the default relays. Run with
    /// `cargo test --lib [--features real-money] -- --ignored --nocapture hops_smoke`.
    #[test]
    #[ignore]
    fn hops_smoke() {
        crate::install_crypto_provider();
        let runtime = tokio::runtime::Runtime::new().unwrap();
        let relays: Vec<String> = DEFAULT_RELAYS.iter().map(|r| (*r).to_owned()).collect();
        let announcements = runtime
            .block_on(routing::fetch_announcements(&relays))
            .unwrap();
        for a in &announcements {
            println!(
                "{} {} -> {} base={} ppm={} min={} test={}",
                a.autoname(),
                a.from,
                a.to,
                a.conditional_incoming_fee_msat,
                a.conditional_relative_fee_ppm,
                a.min_htlc_msat,
                a.test_money
            );
        }
    }
}
