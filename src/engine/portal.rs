//! The wallet's own payment portal: a Cassis Order Protocol server on the node's receiver endpoint,
//! served while the app runs, that payers reach through the `cop://` links the receive screen
//! shows.
//!
//! A link says all there is to know of what it asks for, in its parameters, so the portal keeps no
//! record of the links it made and a printed one keeps working:
//!
//! - `mint`: the host of the mint the invoice is payable at;
//! - `amount` (sats): the *simple* flow, where the payer gets the invoice as soon as it connects,
//!   with no page at all. Without it the flow is *custom amount*: the page only asks the payer how
//!   much, then sends the invoice for that;
//! - `description` (optional): the invoice's description;
//! - `request` (optional): names the receive screen that made the link, so it can tell when one of
//!   the invoices issued for it is paid.
//!
//! A payer can change the parameters of a link, but all that gets them is an invoice for what they
//! asked for: what was received is what the invoices say, never what the link said.
//!
//! The invoices note the iroh key of the wallet that asked for them, so the page of the custom
//! amount flow can list what that wallet paid before: a Praline payer reaches each server from a
//! key of its own for it, so that is the same wallet coming back.
//!
//! TODO: the other way to receive, a gateway invoice. When a gateway and a preimage server are set
//! in the settings (as iroh URIs), have the gateway issue the invoice (the simple flow of
//! `../cassis/cassis-gateway`, with the payee online, not the delegated one), so a payer can pay it
//! when the wallet is not reachable.

use std::{collections::HashMap, time::Duration};

use cassis_core::{Invoice, sats_for_msat};
use hypereffect::{
    Action, Handler, Metadata, RendererMessage, ServerMessage, json,
    message::{encode_line, parse_line},
    vtree::{self, button, card, column, input, list, notice, row, text},
};
use iroh::{
    Endpoint,
    endpoint::{Connection, RecvStream, SendStream},
};
use tokio::io::{AsyncBufReadExt, BufReader};

use super::{
    Engine, PaymentNotes,
    cassis::cassis_network,
    mints::host_of,
    store::{CassisStatus, CassisTx, CassisTxHash},
};

const ALPN: &[u8] = b"cassis-order";
/// What the portal calls itself, to the payer.
const NAME: &str = "Praline";

/// An invoice the portal issued for a link of the receive screen.
#[derive(Clone, Debug, PartialEq)]
pub struct LinkInvoice {
    pub payment_hash: String,
    pub amount_sat: u64,
}

/// A link to the portal, for the payer to scan.
#[derive(Clone, Debug, PartialEq)]
pub struct ReceiveLink {
    pub uri: String,
    /// What the link's invoices are filed under, see [`Engine::link_invoices`].
    pub request: String,
}

/// What a link asks for, from the parameters of the `hello`.
struct Ask {
    /// The mints its invoices can be paid at.
    mint_urls: Vec<String>,
    amount_sat: Option<u64>,
    description: Option<String>,
    request: Option<String>,
}

fn encode(text: &str) -> String {
    text.bytes()
        .map(|byte| match byte {
            b'A'..=b'Z' | b'a'..=b'z' | b'0'..=b'9' | b'-' | b'_' | b'.' | b'~' => {
                (byte as char).to_string()
            }
            _ => format!("%{byte:02X}"),
        })
        .collect()
}

/// An amount as the payer typed it: a number input may send a number or a string.
fn amount_of(value: Option<&hypereffect::Value>) -> Option<u64> {
    match value? {
        hypereffect::Value::Number(n) => n.as_u64(),
        hypereffect::Value::String(s) => s.trim().parse().ok(),
        _ => None,
    }
    .filter(|sats| *sats > 0)
}

impl Engine {
    /// The portal's endpoint, the node's receiver endpoint, served the first time it is asked
    /// for.
    async fn portal(&self) -> Result<&Endpoint, String> {
        self.0
            .portal
            .get_or_try_init(|| async {
                let transport = self.0.node.transport();
                let engine = self.clone();
                transport.accept(
                    ALPN,
                    std::sync::Arc::new(move |connection| {
                        tokio::spawn(engine.clone().serve_portal(connection));
                    }),
                );
                let endpoint = transport.endpoint().clone();
                // Long enough to learn the relay the links name.
                let _ = tokio::time::timeout(Duration::from_secs(10), endpoint.online()).await;
                Ok(endpoint)
            })
            .await
    }

    /// Start serving the portal, so the links made before are answered.
    pub(crate) async fn open_portal(self) {
        if let Err(error) = self.portal().await {
            tracing::warn!("the payment portal is closed: {error}");
        }
    }

    async fn serve_portal(self, connection: Connection) {
        let Ok((send, recv)) = connection.accept_bi().await else {
            return;
        };
        let mut flow = PortalFlow {
            engine: self,
            payer: connection.remote_id().to_string(),
            send,
            page: None,
            watcher: None,
        };
        if let Err(error) = flow.run(recv).await {
            tracing::warn!("portal flow ended: {error}");
        }
        connection.close(0u32.into(), b"done");
    }

    /// A link to the portal asking for `amount_sat` (or for what the payer chooses, if `None`)
    /// at any of the mints at `mint_urls`, which the link names by their hosts, comma-separated.
    pub async fn receive_link(
        &self,
        mint_urls: &[String],
        amount_sat: Option<u64>,
        description: Option<String>,
    ) -> Result<ReceiveLink, String> {
        if mint_urls.is_empty() {
            return Err("choose a mint to receive at".into());
        }
        if let Some(url) = mint_urls
            .iter()
            .find(|url| cassis_network(url).is_none() || !self.on_cassis(url))
        {
            return Err(format!("{} is not on Cassis", host_of(url)));
        }
        let hosts: Vec<String> = mint_urls.iter().map(|url| encode(&host_of(url))).collect();
        let engine = self.clone();
        self.run(async move {
            let endpoint = engine.portal().await?;
            let mut bytes = [0; 8];
            getrandom::fill(&mut bytes).map_err(|e| format!("no randomness: {e}"))?;
            let request = lowercase_hex::encode(bytes);

            let mut uri = format!("cop://{}", endpoint.id());
            if let Some(relay) = endpoint.addr().relay_urls().next() {
                uri.push_str(&format!("?_relay={}", encode(&relay.to_string())));
            }
            uri.push_str(&format!("#name={}&mint={}", encode(NAME), hosts.join(",")));
            if let Some(sats) = amount_sat {
                uri.push_str(&format!("&amount={sats}"));
            }
            if let Some(description) = &description {
                uri.push_str(&format!("&description={}", encode(description)));
            }
            uri.push_str(&format!("&request={request}"));
            Ok(ReceiveLink { uri, request })
        })
        .await
    }

    /// The invoices the portal issued for the link `request`, oldest first.
    pub fn link_invoices(&self, request: &str) -> Vec<LinkInvoice> {
        self.0
            .link_invoices()
            .get(request)
            .cloned()
            .unwrap_or_default()
    }

    /// Read what a link asks for. Of its mints, those still ours and on Cassis are kept: at least
    /// one must be.
    fn ask(&self, params: &HashMap<String, String>) -> Result<Ask, String> {
        let hosts: Vec<&str> = params
            .get("mint")
            .ok_or("this link names no mint")?
            .split(',')
            .collect();
        let mint_urls: Vec<String> = self
            .0
            .cassis_mints()
            .iter()
            .filter(|url| cassis_network(url).is_some() && hosts.contains(&host_of(url).as_str()))
            .cloned()
            .collect();
        if mint_urls.is_empty() {
            return Err("this wallet no longer receives at the mints of this link".into());
        }
        let amount_sat = match params.get("amount") {
            Some(amount) => Some(
                amount
                    .parse()
                    .ok()
                    .filter(|sats| *sats > 0)
                    .ok_or("this link asks for no valid amount")?,
            ),
            None => None,
        };
        Ok(Ask {
            mint_urls,
            amount_sat,
            description: params.get("description").filter(|d| !d.is_empty()).cloned(),
            request: params.get("request").filter(|r| !r.is_empty()).cloned(),
        })
    }

    /// What the wallet with the iroh key `payer` paid on the portal, newest first.
    fn payments_from(&self, payer: &str) -> Vec<CassisTx> {
        let db = &self.0.db;
        let Ok(paid) = db.portal_payments().by_payer(payer.to_owned()) else {
            return Vec::new();
        };
        let mut payments: Vec<CassisTx> = paid
            .into_iter()
            .filter_map(|p| db.cassis_txes().get(CassisTxHash(p.payment_hash.0)).ok()?)
            .filter(|tx| tx.status == CassisStatus::Done)
            .collect();
        payments.sort_by_key(|tx| std::cmp::Reverse(tx.at));
        payments.truncate(HISTORY);
        payments
    }

    /// Issue the invoice the wallet `payer` asked for on a link, and file it under the link's
    /// request.
    async fn link_invoice(
        &self,
        ask: &Ask,
        amount_sat: u64,
        payer: &str,
    ) -> Result<Invoice, String> {
        let invoice = self
            .issue_invoice(
                &ask.mint_urls,
                amount_sat,
                None,
                PaymentNotes {
                    memo: ask.description.clone(),
                    payer: Some(payer.to_owned()),
                    ..PaymentNotes::default()
                },
            )
            .await?;
        if let Some(request) = &ask.request {
            self.0
                .link_invoices()
                .entry(request.clone())
                .or_default()
                .push(LinkInvoice {
                    payment_hash: invoice.body.payment_hash.to_string(),
                    amount_sat: sats_for_msat(invoice.body.amount_msat),
                });
        }
        Ok(invoice)
    }
}

/// What the page of a custom amount flow says under the amount.
#[derive(Clone)]
enum Status {
    None,
    Error(String),
    Sent(u64),
}

/// How many of a payer's payments the page lists.
const HISTORY: usize = 10;

/// One payer on the portal.
struct PortalFlow {
    engine: Engine,
    /// The iroh key of the payer's wallet.
    payer: String,
    send: SendStream,
    /// The page the payer was last sent.
    page: Option<vtree::Node>,
    /// Tells when the last invoice sent is paid.
    watcher: Option<tokio::task::JoinHandle<()>>,
}

impl Drop for PortalFlow {
    fn drop(&mut self) {
        if let Some(watcher) = self.watcher.take() {
            watcher.abort();
        }
    }
}

impl PortalFlow {
    async fn send(&mut self, lines: String) -> Result<(), String> {
        self.send
            .write_all(lines.as_bytes())
            .await
            .map_err(|e| format!("send: {e}"))
    }

    async fn redraw(&mut self, new: vtree::Node) -> Result<(), String> {
        let messages = match &self.page {
            Some(old) => vtree::diff(old, &new),
            None => vtree::render(&new),
        };
        self.send(messages.iter().map(ServerMessage::to_line).collect())
            .await?;
        self.page = Some(new);
        Ok(())
    }

    /// Draw the page of a custom amount flow, with what the payer paid before.
    async fn show(&mut self, ask: &Ask, status: &Status) -> Result<(), String> {
        let payments = self.engine.payments_from(&self.payer);
        self.redraw(page(ask, status, &payments)).await
    }

    async fn send_invoice(&mut self, invoice: &Invoice, memo: Option<&str>) -> Result<(), String> {
        let body = json!({"invoice": invoice, "memo": memo});
        self.send(encode_line("invoice", &body)).await
    }

    async fn run(&mut self, recv: RecvStream) -> Result<(), String> {
        let mut lines = BufReader::new(recv).lines();
        let params: HashMap<String, String> =
            match lines.next_line().await.map_err(|e| e.to_string())? {
                Some(line) => match RendererMessage::parse(&line) {
                    Ok(RendererMessage::Hello(body)) => body
                        .get("params")
                        .and_then(serde_json::Value::as_object)
                        .map(|params| {
                            params
                                .iter()
                                .filter_map(|(k, v)| Some((k.clone(), v.as_str()?.to_owned())))
                                .collect()
                        })
                        .unwrap_or_default(),
                    _ => return Err("the flow does not start with a hello".into()),
                },
                None => return Ok(()),
            };
        let ask = self.engine.ask(&params);
        let mut metadata = Metadata::new().name(NAME);
        if let Some(description) = ask.as_ref().ok().and_then(|a| a.description.as_deref()) {
            metadata = metadata.description(description);
        }
        self.send(ServerMessage::from(metadata).to_line()).await?;

        let ask = match ask {
            Ok(ask) => ask,
            Err(error) => {
                self.redraw(column("page").child(notice("status").variant("failure").text(error)))
                    .await?;
                return self.drain(&mut lines).await;
            }
        };
        match ask.amount_sat {
            // Simple: the invoice straight away, and no page.
            Some(sats) => {
                let invoice = self.engine.link_invoice(&ask, sats, &self.payer).await?;
                self.send_invoice(&invoice, ask.description.as_deref())
                    .await?;
                self.drain(&mut lines).await
            }
            // Custom amount: ask how much, then send the invoice for it.
            None => {
                let (paid_tx, mut paid_rx) = tokio::sync::mpsc::unbounded_channel();
                self.send(ServerMessage::signal(json!({"pay": {"amount": ""}})).to_line())
                    .await?;
                self.show(&ask, &Status::None).await?;
                loop {
                    tokio::select! {
                        line = lines.next_line() => {
                            let Some(line) = line.map_err(|e| e.to_string())? else {
                                return Ok(());
                            };
                            if let Ok(RendererMessage::Action(action)) = RendererMessage::parse(&line) {
                                self.action(&ask, action, &paid_tx).await?;
                            }
                        }
                        // The payment shows at the top of the list.
                        Some(()) = paid_rx.recv() => {
                            self.show(&ask, &Status::None).await?;
                        }
                    }
                }
            }
        }
    }

    /// Read what the payer sends until it closes the flow: nothing more is asked of it.
    async fn drain(
        &mut self,
        lines: &mut tokio::io::Lines<BufReader<RecvStream>>,
    ) -> Result<(), String> {
        while let Some(line) = lines.next_line().await.map_err(|e| e.to_string())? {
            if let Ok((tag, _)) = parse_line(&line) {
                tracing::debug!("portal: ignoring {tag}");
            }
        }
        Ok(())
    }

    async fn action(
        &mut self,
        ask: &Ask,
        action: Action,
        paid: &tokio::sync::mpsc::UnboundedSender<()>,
    ) -> Result<(), String> {
        if action.name != "continue" {
            tracing::debug!("portal: unknown action {}", action.name);
            return Ok(());
        }
        let Some(sats) = amount_of(action.signal("pay.amount")) else {
            return self
                .show(ask, &Status::Error("Type how many sats to pay.".into()))
                .await;
        };
        let invoice = match self.engine.link_invoice(ask, sats, &self.payer).await {
            Ok(invoice) => invoice,
            Err(error) => return self.show(ask, &Status::Error(error)).await,
        };
        self.send_invoice(&invoice, ask.description.as_deref())
            .await?;
        self.show(ask, &Status::Sent(sats)).await?;

        // Only the last invoice sent is watched: the page speaks of that one.
        if let Some(watcher) = self.watcher.take() {
            watcher.abort();
        }
        let (engine, paid) = (self.engine.clone(), paid.clone());
        let (hash, expires_at) = (
            invoice.body.payment_hash.to_string(),
            invoice.body.expires_at,
        );
        self.watcher = Some(tokio::spawn(async move {
            while super::store::unix_now() < expires_at {
                if engine.payment_status(&hash) == Some(CassisStatus::Done) {
                    let _ = paid.send(());
                    return;
                }
                tokio::time::sleep(Duration::from_secs(2)).await;
            }
        }));
        Ok(())
    }
}

/// The page of a custom amount flow, with the `payments` the payer made before.
fn page(ask: &Ask, status: &Status, payments: &[CassisTx]) -> vtree::Node {
    let status = match status {
        Status::None => None,
        Status::Error(error) => Some(notice("status").variant("failure").text(error.as_str())),
        Status::Sent(sats) => Some(
            notice("status")
                .variant("info")
                .text(format!("Pay the invoice for {sats} sats in your wallet.")),
        ),
    };
    column("page")
        .child(text("title").variant("h1").text(format!("Pay {NAME}")))
        .children(
            ask.description
                .as_deref()
                .map(|d| text("description").text(d)),
        )
        .child(
            input("amount")
                .variant("number")
                .label("Amount (sats)")
                .placeholder("1000")
                .bind("pay.amount"),
        )
        .children(status)
        .child(
            button("continue")
                .variant("primary")
                .label("Continue")
                .on_press(Handler::action("continue")),
        )
        .children((!payments.is_empty()).then(|| history(payments)))
}

/// The list of what the payer paid before.
fn history(payments: &[CassisTx]) -> vtree::Node {
    card("history")
        .set("title", "Your payments")
        .child(list("payments").children(payments.iter().map(|tx| {
            let id = format!("paid-{}", tx.payment_hash.0);
            let when = match &tx.description {
                Some(description) => format!("{} · {description}", crate::fmt::when(tx.at)),
                None => crate::fmt::when(tx.at),
            };
            row(id.clone())
                .set("justify", "between")
                .child(text(format!("{id}-when")).variant("caption").text(when))
                .child(text(format!("{id}-amount")).text(crate::fmt::sats(tx.amount_sat)))
        })))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reads_typed_amounts() {
        assert_eq!(amount_of(Some(&json!(21))), Some(21));
        assert_eq!(amount_of(Some(&json!(" 1000 "))), Some(1000));
        assert_eq!(amount_of(Some(&json!(0))), None);
        assert_eq!(amount_of(Some(&json!("-3"))), None);
        assert_eq!(amount_of(Some(&json!("lots"))), None);
        assert_eq!(amount_of(None), None);
    }

    #[test]
    fn encodes_parameters() {
        assert_eq!(
            encode("Two coffees & a cake"),
            "Two%20coffees%20%26%20a%20cake"
        );
        let uri = freya_cop::CopUri::parse(&format!(
            "cop://{}#name=Praline&description={}",
            "ab".repeat(32),
            encode("café=1&2")
        ))
        .unwrap();
        assert_eq!(
            uri.params.get("description").map(String::as_str),
            Some("café=1&2")
        );
    }
}
