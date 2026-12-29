//! Being paid while the wallet is closed: a gateway takes the payments and locks each one to this
//! wallet, and one or two preimage servers check that it did before it can keep the payer's money
//! (see section 5 of Cassis's `SPEC.md`). The wallet claims what was locked when it is back.
//!
//! The user types where each of them is: an iroh key, its address
//! (`cassis-gateway://<key>?_relay=...` or `cassis-preimage-server://...`), or a web address whose
//! page has that in a `<link>` of its `<head>` (section 5.2.1):
//!
//! ```html
//! <link rel="cassis-gateway" href="cassis-gateway://<key>?_relay=<relay>">
//! ```
//!
//! The keys are read once, when registering: a page that changes later changes nothing.

use std::{
    collections::HashSet,
    sync::{Arc, Mutex},
    time::Duration,
};

use async_trait::async_trait;
use cassis_core::{
    Bytes32, Htlc, HtlcDescriptor, HtlcReceiver, InvoiceTarget, Network, NetworkError, NetworkId,
    OutgoingState,
    offline::{PayeeGatewayReceiveAuthorization, PreimageGroup, endpoint_public_key},
    receive::{
        GatewayInfo, GatewayRequest, GatewayResponse, GatewayService, PreimageRequest,
        PreimageResponse, PreimageService,
    },
    transport::PeerAddr,
    unix_now,
};
use cassis_node::{
    Node,
    db::{DelegationLinkKind, FullDelegation, FullDelegationId},
    node::{
        FixedProviders, OfflineEndpoints, authorize_gateway, redeem_offline_payments,
        revoke_delegation,
    },
};
use freya_cop::CopUri;
use serde::{Deserialize, Serialize};

const CHECK_TIMEOUT: Duration = Duration::from_secs(12);
const YEAR: u64 = 365 * 24 * 3600;
/// The payee's clock may be ahead of the servers'.
const CLOCK_SLACK: u64 = 5 * 60;
/// One bitcoin: the most a single invoice may ask for.
const MAX_AMOUNT_MSAT: u64 = 100_000_000_000;

/// The gateway and the preimage servers, as the user typed them.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct Providers {
    pub gateway: String,
    /// One, or two that must both agree to each payment.
    pub preimage_servers: Vec<String>,
}

/// What the wallet keeps of its registration: the rest is in the node's delegation.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Registration {
    pub providers: Providers,
    /// The hex id of the authorization the wallet signed.
    authorization: String,
}

/// A registration, as the screens show it.
#[derive(Clone, Debug, PartialEq)]
pub struct GatewayAccount {
    pub providers: Providers,
    /// The `cop://` link payers open.
    pub portal: String,
    /// Where the gateway lets the user see and change their account.
    pub management: Option<String>,
    pub networks: Vec<String>,
    pub valid_until: u64,
    /// How long the wallet may stay closed before a payment goes back.
    pub max_offline_secs: u64,
}

/// How much a gateway link asks for.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Asked<'a> {
    Sats(u64),
    /// An amount of fiat already written out, and its code.
    Fiat(&'a str, &'a str),
    /// The payer types it, in this currency if there is one.
    PayerChooses(Option<&'a str>),
}

/// A payment claimed from what a gateway locked.
#[derive(Clone, Debug, PartialEq)]
pub struct Claimed {
    pub payment_hash: String,
    pub network: NetworkId,
    pub amount_msat: u64,
}

/// `portal` with the parameters every gateway takes.
pub fn link(portal: &str, asked: Asked, description: Option<&str>) -> String {
    let mut uri = portal.to_owned();
    match asked {
        Asked::Sats(sats) => uri.push_str(&format!("&amount_msat={}", sats * 1000)),
        Asked::Fiat(value, code) => uri.push_str(&format!("&fiat={code}&amount_fiat={value}")),
        Asked::PayerChooses(Some(code)) => uri.push_str(&format!("&fiat={code}")),
        Asked::PayerChooses(None) => {}
    }
    if let Some(description) = description {
        uri.push_str("&description=");
        for byte in description.bytes() {
            match byte {
                b'A'..=b'Z' | b'a'..=b'z' | b'0'..=b'9' | b'-' | b'_' | b'.' | b'~' => {
                    uri.push(byte as char)
                }
                _ => uri.push_str(&format!("%{byte:02X}")),
            }
        }
    }
    uri
}

const GATEWAY: &str = "cassis-gateway";
const PREIMAGE_SERVER: &str = "cassis-preimage-server";
/// The link is in the head: what is past this does not matter.
const MAX_PAGE_BYTES: usize = 256 * 1024;
const MAX_REDIRECTS: usize = 3;

#[derive(Debug, PartialEq)]
enum Address {
    Known(PeerAddr),
    Page(String),
}

/// Reads the address of a server of `role`, whose name is also its scheme.
fn parse_uri(uri: &str, role: &str) -> Result<PeerAddr, String> {
    let rest = match uri.split_once("://") {
        Some((scheme, rest)) if scheme.eq_ignore_ascii_case(role) => rest,
        _ => return Err(format!("{uri} is not a {role}:// address")),
    };
    let uri = CopUri::parse(&format!("cop://{rest}")).map_err(|e| e.to_string())?;
    let id = uri.endpoint.parse();
    Ok(PeerAddr {
        id: id.map_err(|e| format!("{} is not a key: {e}", uri.endpoint))?,
        relay: uri.relay,
    })
}

fn parse_address(typed: &str, role: &str) -> Result<Address, String> {
    let typed = typed.trim();
    if let Ok(id) = typed.parse() {
        return Ok(Address::Known(PeerAddr { id, relay: None }));
    }
    let rest = match typed.split_once("://") {
        Some((scheme, rest)) if ["https", "http"].contains(&&*scheme.to_ascii_lowercase()) => rest,
        Some(_) => return parse_uri(typed, role).map(Address::Known),
        None => typed,
    };
    let host = rest.split(['/', '?', '#']).next().unwrap_or_default();
    let plain = |c: char| c.is_ascii_alphanumeric() || matches!(c, '.' | '-' | ':');
    if !host.contains('.') || !host.chars().all(plain) {
        return Err(format!("{typed} is not a web address or a key"));
    }
    Ok(Address::Page(format!("https://{rest}")))
}

async fn resolve(typed: &str, role: &str) -> Result<PeerAddr, String> {
    let url = match parse_address(typed, role)? {
        Address::Known(address) => return Ok(address),
        Address::Page(url) => url,
    };
    let page = fetch(&url)
        .await
        .map_err(|e| format!("Could not open {url}: {e}"))?;
    find_link(&page, role).ok_or_else(|| format!("{url} has no {role} link."))
}

async fn fetch(url: &str) -> Result<String, String> {
    let redirects = reqwest::redirect::Policy::custom(|attempt| {
        if attempt.previous().len() > MAX_REDIRECTS || attempt.url().scheme() != "https" {
            attempt.stop()
        } else {
            attempt.follow()
        }
    });
    let client = reqwest::Client::builder()
        .timeout(CHECK_TIMEOUT)
        .redirect(redirects)
        .https_only(true)
        .build()
        .map_err(|e| e.to_string())?;
    let mut response = client.get(url).send().await.map_err(|e| e.to_string())?;
    if !response.status().is_success() {
        return Err(format!("status {}", response.status()));
    }
    let mut page = Vec::new();
    while let Some(chunk) = response.chunk().await.map_err(|e| e.to_string())? {
        page.extend_from_slice(&chunk);
        if page.len() >= MAX_PAGE_BYTES {
            page.truncate(MAX_PAGE_BYTES);
            break;
        }
    }
    Ok(String::from_utf8_lossy(&page).into_owned())
}

/// The address in the first valid `<link rel="role">` of the `<head>`.
fn find_link(html: &str, role: &str) -> Option<PeerAddr> {
    let lower = html.to_ascii_lowercase();
    let start = lower.find("<head")?;
    let end = lower[start..]
        .find("</head")
        .map_or(html.len(), |i| start + i);
    lower[start..end]
        .match_indices("<link")
        .find_map(|(i, tag)| {
            let tag = &html[start + i + tag.len()..end];
            if !tag.starts_with(|c: char| c.is_ascii_whitespace() || c == '/') {
                return None;
            }
            let attributes = attributes(tag);
            let value = |name| attributes.iter().find(|(k, _)| k == name).map(|(_, v)| *v);
            value("rel")?
                .split_ascii_whitespace()
                .find(|rel| rel.eq_ignore_ascii_case(role))?;
            parse_uri(value("href")?.trim(), role).ok()
        })
}

/// The attributes of the tag `rest` starts in, up to its `>`, their names in lower case.
fn attributes(mut rest: &str) -> Vec<(String, &str)> {
    let blank = |c: char| c.is_ascii_whitespace() || c == '/';
    let mut found = Vec::new();
    loop {
        rest = rest.trim_start_matches(blank);
        if rest.is_empty() || rest.starts_with('>') {
            return found;
        }
        let ends = |c: char| blank(c) || matches!(c, '=' | '>');
        // A stray `=` starts a name, so that each turn takes something.
        let first = rest.chars().next().map_or(0, char::len_utf8);
        let name_end = rest[first..].find(ends).map_or(rest.len(), |i| first + i);
        let name = rest[..name_end].to_ascii_lowercase();
        rest = rest[name_end..].trim_start();
        let mut value = "";
        if let Some(after) = rest.strip_prefix('=') {
            let after = after.trim_start();
            let quote = after.chars().next().filter(|c| matches!(c, '"' | '\''));
            let (from, length) = match quote {
                Some(quote) => (1, after[1..].find(quote)),
                None => (0, after.find(|c: char| c.is_ascii_whitespace() || c == '>')),
            };
            let to = length.map_or(after.len(), |length| from + length);
            value = &after[from..to];
            rest = &after[(to + from).min(after.len())..];
        }
        found.push((name, value));
    }
}

/// A wallet that receives, as the network the offline flows ask for: it never funds anything.
struct Receiver {
    inner: Arc<dyn HtlcReceiver>,
    /// The HTLCs that did not verify.
    doubtful: Mutex<HashSet<Bytes32>>,
}

impl Receiver {
    fn doubtful(&self) -> std::sync::MutexGuard<'_, HashSet<Bytes32>> {
        self.doubtful.lock().unwrap_or_else(|e| e.into_inner())
    }
}

fn receives_only() -> NetworkError {
    NetworkError::invalid("this wallet only receives through a gateway")
}

#[async_trait]
impl Network for Receiver {
    fn id(&self) -> NetworkId {
        self.inner.network_id()
    }

    fn min_htlc_msat(&self) -> u64 {
        self.inner.min_htlc_msat()
    }

    async fn receive_target(
        &self,
        payment_hash: Bytes32,
        amount_msat: u64,
        expiry: u64,
    ) -> Result<InvoiceTarget, NetworkError> {
        self.inner
            .incoming_target(payment_hash, amount_msat, expiry)
            .await
    }

    async fn cancel_receive(&self, payment_hash: Bytes32) -> Result<(), NetworkError> {
        self.inner.cancel_incoming(payment_hash).await
    }

    /// The preimage servers checked the expiry when it was locked, and it is claimed right away.
    /// One that does not verify is claimed all the same, since what it holds is this wallet's
    /// (its mint may just have changed keysets meanwhile), but not taken for the payment.
    async fn verify_incoming_htlc(&self, htlc: &Htlc) -> Result<(), NetworkError> {
        let now = Htlc {
            expiry: htlc.expiry.min(unix_now()),
            ..htlc.clone()
        };
        match self.inner.verify_incoming(&now).await {
            Err(error @ (NetworkError::NotYet(_) | NetworkError::Network(_))) => Err(error),
            Err(error) => {
                tracing::warn!("{} does not verify: {error}", htlc.payment_hash);
                self.doubtful().insert(htlc.payment_hash);
                Ok(())
            }
            Ok(()) => Ok(()),
        }
    }

    async fn claim_incoming_htlc(
        &self,
        htlc: &Htlc,
        preimage: Bytes32,
    ) -> Result<(), NetworkError> {
        self.inner.claim_incoming(htlc, preimage).await?;
        match self.doubtful().contains(&htlc.payment_hash) {
            true => Err(NetworkError::invalid("claimed, but it did not verify")),
            false => Ok(()),
        }
    }

    async fn create_outgoing_htlc(
        &self,
        _: Bytes32,
        _: u64,
        _: u64,
        _: &InvoiceTarget,
    ) -> Result<HtlcDescriptor, NetworkError> {
        Err(receives_only())
    }

    async fn check_outgoing_htlc(&self, _: &Htlc) -> Result<OutgoingState, NetworkError> {
        Err(receives_only())
    }

    async fn refund_outgoing_htlc(&self, _: &Htlc) -> Result<(), NetworkError> {
        Err(receives_only())
    }

    async fn can_send(&self, _: u64) -> Result<(), NetworkError> {
        Err(receives_only())
    }

    async fn can_receive(&self, _: u64) -> Result<(), NetworkError> {
        Ok(())
    }
}

fn receivers(node: &Node, networks: &[NetworkId]) -> Vec<Arc<dyn Network>> {
    networks
        .iter()
        .filter_map(|id| node.receiver(id).ok())
        .map(|inner| {
            Arc::new(Receiver {
                inner,
                doubtful: Mutex::default(),
            }) as Arc<dyn Network>
        })
        .collect()
}

async fn info(node: &Node, gateway: &PeerAddr) -> Result<GatewayInfo, String> {
    let request = GatewayRequest::Info {};
    let call = node.transport().call::<GatewayService>(gateway, &request);
    match tokio::time::timeout(CHECK_TIMEOUT, call).await {
        Err(_) => Err("The gateway is not answering.".into()),
        Ok(Err(error)) => {
            tracing::warn!("gateway {}: {error}", gateway.id);
            Err("The gateway is not answering.".into())
        }
        Ok(Ok(GatewayResponse::Info(info))) => Ok(info),
        Ok(Ok(GatewayResponse::Error(reason))) => Err(format!("The gateway refused: {reason}")),
        Ok(Ok(_)) => Err("The gateway answered something else.".into()),
    }
}

/// The group the servers typed form, if it takes every one of them to release a payment.
async fn group_of(node: &Node, servers: &[PeerAddr]) -> Result<PreimageGroup, String> {
    let mut found: Option<PreimageGroup> = None;
    for server in servers {
        let request = PreimageRequest::Info {};
        let call = node.transport().call::<PreimageService>(server, &request);
        let group = match tokio::time::timeout(CHECK_TIMEOUT, call).await {
            Ok(Ok(PreimageResponse::Info(info))) => info.group,
            Ok(Ok(PreimageResponse::Error(reason))) => {
                return Err(format!("A preimage server refused: {reason}"));
            }
            Ok(Ok(_)) => return Err("A preimage server answered something else.".into()),
            Ok(Err(error)) => {
                tracing::warn!("preimage server {}: {error}", server.id);
                return Err("A preimage server is not answering.".into());
            }
            Err(_) => return Err("A preimage server is not answering.".into()),
        };
        check_group(&group, servers)?;
        if found.as_ref().is_some_and(|f| f.keys() != group.keys()) {
            return Err("The preimage servers disagree on their group.".into());
        }
        found = Some(group);
    }
    found.ok_or_else(|| "Type a preimage server.".into())
}

fn check_group(group: &PreimageGroup, servers: &[PeerAddr]) -> Result<(), String> {
    let theirs: HashSet<_> = group.keys().into_iter().collect();
    let typed: HashSet<_> = servers.iter().map(|server| server.id).collect();
    if theirs != typed {
        return Err(match (typed.len(), theirs.len()) {
            (1, 2) => "This preimage server works along with another: type both.".into(),
            (2, 1) => "These preimage servers do not work together: type only one.".into(),
            _ => "These preimage servers do not work together.".into(),
        });
    }
    if usize::from(group.threshold) != typed.len() {
        return Err("These preimage servers do not need each other's agreement.".into());
    }
    Ok(())
}

/// Sign up with `providers`, to be paid on `networks`, staying closed at most `max_offline_secs`.
pub async fn register(
    node: &Node,
    providers: Providers,
    networks: &[NetworkId],
    max_offline_secs: u64,
) -> Result<Registration, String> {
    let gateway = resolve(&providers.gateway, GATEWAY).await?;
    let mut servers: Vec<PeerAddr> = Vec::new();
    for typed in &providers.preimage_servers {
        let server = resolve(typed, PREIMAGE_SERVER).await?;
        if servers.iter().any(|other| other.id == server.id) {
            return Err("Both preimage servers are the same one.".into());
        }
        servers.push(server);
    }
    if servers.iter().any(|server| server.id == gateway.id) {
        return Err("The gateway cannot be its own preimage server.".into());
    }
    let group = group_of(node, &servers).await?;
    let endpoints = OfflineEndpoints {
        gateway,
        preimage_servers: group,
    };
    let authorization = authorize(node, endpoints, networks, max_offline_secs).await?;
    Ok(Registration {
        providers,
        authorization,
    })
}

async fn authorize(
    node: &Node,
    endpoints: OfflineEndpoints,
    networks: &[NetworkId],
    max_offline_secs: u64,
) -> Result<String, String> {
    let networks = receivers(node, networks);
    if networks.is_empty() {
        return Err("There is nothing to be paid on yet.".into());
    }
    let info = info(node, &endpoints.gateway).await?;
    let accepted = &info.preimage_servers;
    let takes = |server: &PeerAddr| accepted.accepted.iter().any(|a| a.id == server.id);
    if !accepted.accept_any && !endpoints.preimage_servers.servers.iter().all(takes) {
        return Err("This gateway does not work with these preimage servers.".into());
    }
    let min_msat = networks.iter().map(|n| n.min_htlc_msat()).min();
    let from = unix_now() - CLOCK_SLACK;
    let authorized = authorize_gateway(
        node.db(),
        node.keys(),
        node.transport(),
        &FixedProviders::new(endpoints),
        &networks,
        from,
        from + info.terms.max_authorization_secs.min(YEAR),
        min_msat.unwrap_or_default().max(1000),
        MAX_AMOUNT_MSAT,
        info.terms.max_final_timeout_secs.min(max_offline_secs),
        None,
        None,
    )
    .await?;
    let id = authorized.authorization.id()?;
    if authorized.portal.is_none() {
        if let Some(delegation) = delegation(node, &id.to_string()) {
            let _ = revoke_delegation(node.keys(), node.transport(), &delegation).await;
        }
        return Err("This gateway gives no link to be paid with.".into());
    }
    Ok(id.to_string())
}

fn delegation(node: &Node, authorization: &str) -> Option<FullDelegation> {
    let id: Bytes32 = authorization.parse().ok()?;
    node.db()
        .full_delegations()
        .get(FullDelegationId(id.0))
        .ok()?
}

fn endpoints(delegation: &FullDelegation) -> Result<OfflineEndpoints, String> {
    let authorization = PayeeGatewayReceiveAuthorization::try_from(&delegation.authorization)?;
    Ok(OfflineEndpoints {
        gateway: PeerAddr {
            id: authorization.gateway,
            relay: delegation.gateway_relay.clone(),
        },
        preimage_servers: PreimageGroup {
            threshold: authorization.preimage_threshold,
            servers: delegation
                .preimage_servers
                .iter()
                .map(PeerAddr::try_from)
                .collect::<Result<_, _>>()?,
        },
    })
}

impl Registration {
    pub fn account(&self, node: &Node) -> Option<GatewayAccount> {
        let delegation = delegation(node, &self.authorization)?;
        let authorization =
            PayeeGatewayReceiveAuthorization::try_from(&delegation.authorization).ok()?;
        let link = |kind| {
            let mut links = delegation.links.iter();
            links.find(|link| link.kind == kind).map(|l| l.url.clone())
        };
        Some(GatewayAccount {
            providers: self.providers.clone(),
            portal: link(DelegationLinkKind::Portal)?,
            management: link(DelegationLinkKind::Management),
            networks: authorization
                .destinations
                .iter()
                .map(|destination| destination.network().to_string())
                .collect(),
            valid_until: authorization.valid_until,
            max_offline_secs: authorization.min_final_timeout_secs,
        })
    }

    /// Ask the gateway whether it can take a payment for this wallet now. Returns the codes of the
    /// currencies it converts from.
    pub async fn check(&self, node: &Node) -> Result<Vec<String>, String> {
        let delegation = delegation(node, &self.authorization).ok_or("Not registered.")?;
        let gateway = endpoints(&delegation)?.gateway;
        let info = info(node, &gateway).await?;
        let request = GatewayRequest::GatewayPayee {
            payee: endpoint_public_key(&node.keys().iroh),
        };
        let call = node.transport().call::<GatewayService>(&gateway, &request);
        match tokio::time::timeout(CHECK_TIMEOUT, call).await {
            Ok(Ok(GatewayResponse::GatewayPayee(Ok(payee)))) if payee.accepting => Ok(info.fiat),
            Ok(Ok(GatewayResponse::GatewayPayee(Ok(_)))) => {
                Err("The gateway is not taking payments for this wallet now.".into())
            }
            Ok(Ok(GatewayResponse::GatewayPayee(Err(reason)) | GatewayResponse::Error(reason))) => {
                Err(format!("The gateway refused: {reason}"))
            }
            _ => Err("The gateway is not answering.".into()),
        }
    }

    /// The registration made again with the same servers, when it runs out, leaves out one of
    /// `open` or has one not in `kept` anymore: a network the wallet still has may just not be
    /// open yet. `None` while it is good.
    pub async fn renewed(
        &self,
        node: &Node,
        open: &[NetworkId],
        kept: &[NetworkId],
        max_offline_secs: u64,
    ) -> Result<Option<Self>, String> {
        let old = delegation(node, &self.authorization).ok_or("not registered")?;
        let authorization = PayeeGatewayReceiveAuthorization::try_from(&old.authorization)?;
        let covered: Vec<&NetworkId> = authorization
            .destinations
            .iter()
            .map(|destination| destination.network())
            .collect();
        if open.is_empty()
            || !stale(
                &covered,
                open,
                kept,
                authorization.valid_from,
                authorization.valid_until,
                unix_now(),
            )
        {
            return Ok(None);
        }
        let authorization = authorize(node, endpoints(&old)?, open, max_offline_secs).await?;
        if let Err(error) = revoke_delegation(node.keys(), node.transport(), &old).await {
            tracing::warn!("revoking the authorization replaced: {error}");
        }
        Ok(Some(Self {
            providers: self.providers.clone(),
            authorization,
        }))
    }

    pub async fn revoke(&self, node: &Node) -> Result<(), String> {
        match delegation(node, &self.authorization) {
            Some(delegation) => revoke_delegation(node.keys(), node.transport(), &delegation).await,
            None => Ok(()),
        }
    }
}

/// Whether an authorization for `covered` should be made again, see [`Registration::renewed`]. It
/// runs out in the last quarter of its time.
fn stale(
    covered: &[&NetworkId],
    open: &[NetworkId],
    kept: &[NetworkId],
    from: u64,
    until: u64,
    now: u64,
) -> bool {
    open.iter().any(|network| !covered.contains(&network))
        || covered.iter().any(|network| !kept.contains(network))
        || now >= until - until.saturating_sub(from) / 4
}

/// When the payments to look for start: with the registration, or else with the oldest that may
/// not have expired.
fn search_from(created_at: u64, timeout_secs: u64, expired: bool, now: u64) -> u64 {
    let first = created_at.saturating_sub(CLOCK_SLACK);
    match expired {
        true => first,
        false => first.max(now.saturating_sub(2 * timeout_secs)),
    }
}

/// Claim what gateways locked while the wallet was closed, through every group it ever registered
/// with: a payment made just before leaving one is still to be claimed. Those that expired are
/// looked for too with `expired`, as most networks let them be claimed until they are taken back.
pub async fn redeem(
    node: &Node,
    networks: &[NetworkId],
    expired: bool,
) -> Result<Vec<Claimed>, String> {
    let delegations = node
        .db()
        .full_delegations()
        .all()
        .map_err(|e| e.to_string())?;
    let now = unix_now();
    let mut groups: Vec<(Vec<PeerAddr>, u64)> = Vec::new();
    for delegation in &delegations {
        let servers = endpoints(delegation)?.preimage_servers.servers;
        let timeout = delegation.authorization.min_final_timeout_secs;
        let since = search_from(delegation.created_at, timeout, expired, now);
        match groups.iter_mut().find(|(other, _)| *other == servers) {
            Some((_, earliest)) => *earliest = since.min(*earliest),
            None => groups.push((servers, since)),
        }
    }
    let networks = receivers(node, networks);
    let mut claimed = Vec::new();
    let mut failure = None;
    for (servers, since) in groups {
        let report = redeem_offline_payments(
            node.db(),
            node.keys(),
            node.transport(),
            &servers,
            &networks,
            since,
        )
        .await;
        match report {
            Ok(report) => {
                for (hash, reason) in report.pending.iter().chain(&report.failed) {
                    tracing::warn!("offline payment {hash}: {reason}");
                }
                claimed.extend(
                    report
                        .claimed
                        .into_iter()
                        .map(|(hash, network, msat)| Claimed {
                            payment_hash: hash.to_string(),
                            network,
                            amount_msat: msat,
                        }),
                );
            }
            Err(error) => failure = Some(error),
        }
    }
    match failure {
        Some(error) if claimed.is_empty() => Err(error),
        _ => Ok(claimed),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const KEY: &str = "3b6a27bcceb6a42d62a3a8d02a6f0d73653215771de243a63ac048a18b59da29";
    const OTHER: &str = "8a88e3dd7409f195fd52db2d3cba5d72ca6709bf1d94121bf3748801b40f6f5c";

    fn peer(key: &str) -> PeerAddr {
        PeerAddr {
            id: key.parse().unwrap(),
            relay: None,
        }
    }

    #[test]
    fn reads_what_the_user_types() {
        let known = |key, relay: Option<&str>| {
            Ok(Address::Known(PeerAddr {
                relay: relay.map(str::to_owned),
                ..peer(key)
            }))
        };
        assert_eq!(parse_address(KEY, GATEWAY), known(KEY, None));
        let uri = format!("cassis-gateway://{KEY}?_relay=https%3A%2F%2Fr.example");
        assert_eq!(
            parse_address(&uri, GATEWAY),
            known(KEY, Some("https://r.example"))
        );
        assert!(parse_address(&uri, PREIMAGE_SERVER).is_err());
        for (typed, url) in [
            ("gateway.example", "https://gateway.example"),
            (" http://gateway.example/a ", "https://gateway.example/a"),
            ("HTTPS://gateway.example/", "https://gateway.example/"),
        ] {
            assert_eq!(
                parse_address(typed, GATEWAY),
                Ok(Address::Page(url.into())),
                "{typed}"
            );
        }
        let cop = format!("cop://{KEY}");
        for typed in ["", "gateway", "ftp://a.example", "u@a.example", &cop] {
            assert!(parse_address(typed, GATEWAY).is_err(), "{typed}");
        }
    }

    #[test]
    fn finds_the_link_of_a_role() {
        let page = format!(
            r#"<!doctype html><HTML><Head lang=en><link rel="stylesheet" href="a.css">
            <linkx rel="cassis-gateway" href="cassis-gateway://{OTHER}">
            <link rel="cassis-gateway" href="cop://{OTHER}">
            <link rel=cassis-preimage-server href=cassis-preimage-server://{OTHER}>
            <LINK href='cassis-gateway://{KEY}?_relay=https%3A%2F%2Fr.example' async REL = "alternate Cassis-Gateway"/>
            </head><body><link rel="cassis-order" href="cop://{KEY}"></body></html>"#
        );
        let gateway = find_link(&page, GATEWAY).unwrap();
        assert_eq!(gateway.id, peer(KEY).id);
        assert_eq!(gateway.relay.as_deref(), Some("https://r.example"));
        assert_eq!(find_link(&page, PREIMAGE_SERVER), Some(peer(OTHER)));
        let body =
            format!(r#"<head></head><link rel="cassis-gateway" href="cassis-gateway://{KEY}">"#);
        for page in [
            "",
            "<head>",
            "<head><link",
            "<head><link rel=\"",
            "<head><link = ==>",
            &body,
        ] {
            assert_eq!(find_link(page, GATEWAY), None, "{page}");
        }
    }

    #[test]
    fn writes_links() {
        let portal = format!("cop://{KEY}#payee={OTHER}");
        let written = |asked, description| link(&portal, asked, description);
        assert_eq!(written(Asked::PayerChooses(None), None), portal);
        assert_eq!(
            written(Asked::Sats(21), Some("Two coffees & a cake")),
            format!("{portal}&amount_msat=21000&description=Two%20coffees%20%26%20a%20cake")
        );
        assert_eq!(
            written(Asked::Fiat("4.50", "EUR"), None),
            format!("{portal}&fiat=EUR&amount_fiat=4.50")
        );
        assert_eq!(
            written(Asked::PayerChooses(Some("EUR")), None),
            format!("{portal}&fiat=EUR")
        );
    }

    #[test]
    fn takes_only_groups_that_need_every_server_typed() {
        let group = |threshold, keys: &[&str]| PreimageGroup {
            threshold,
            servers: keys.iter().map(|key| peer(key)).collect(),
        };
        let one = [peer(KEY)];
        let two = [peer(OTHER), peer(KEY)];
        assert!(check_group(&group(1, &[KEY]), &one).is_ok());
        assert!(check_group(&group(2, &[KEY, OTHER]), &two).is_ok());
        assert!(check_group(&group(1, &[KEY, OTHER]), &two).is_err());
        assert!(check_group(&group(2, &[KEY, OTHER]), &one).is_err());
        assert!(check_group(&group(1, &[KEY]), &two).is_err());
    }

    #[test]
    fn renews_for_other_networks_or_near_the_end() {
        let a = NetworkId::parse("cashu::a.example").unwrap();
        let b = NetworkId::parse("cashu::b.example").unwrap();
        let both = [a.clone(), b.clone()];
        let only_a = [a.clone()];
        assert!(!stale(&[&b, &a], &both, &both, 0, 100, 74));
        assert!(stale(&[&b, &a], &both, &both, 0, 100, 75));
        assert!(stale(&[&a], &both, &both, 0, 100, 0));
        assert!(!stale(&[&b, &a], &only_a, &both, 0, 100, 0));
        assert!(stale(&[&b, &a], &only_a, &only_a, 0, 100, 0));
    }

    #[test]
    fn looks_for_expired_payments_from_the_start() {
        assert_eq!(search_from(1_000, 100, true, 1_000_000), 700);
        assert_eq!(search_from(1_000, 100, false, 1_000_000), 999_800);
        assert_eq!(search_from(1_000, 100, false, 1_050), 850);
    }
}
