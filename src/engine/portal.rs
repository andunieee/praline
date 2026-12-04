//! The wallet's own payment portal: a Cassis Order Protocol server on the node's receiver endpoint,
//! served while the app runs, that payers reach through the `cop://` links the receive screen
//! shows.
//!
//! A link says all there is to know of what it asks for, in its parameters, so the portal keeps no
//! record of the links it made and a printed one keeps working:
//!
//! - `mint`: the host of the mint the invoice is payable at;
//! - `amount`: the *simple* flow, where the payer gets the invoice as soon as it connects, with no
//!   page at all. The link is single use (the `mode` of its metadata), so scanning it again goes
//!   back to the same flow instead of starting another. Without it the flow is *custom amount*:
//!   the page asks the payer how much on a keypad, then sends the invoice for that;
//! - `currency` (optional): with `amount`, the fiat currency it is in, turned into sats at the
//!   price of the moment the invoice is made; without it `amount` is in sats. Without `amount`,
//!   the fiat currency the payer may type the amount in instead of sats;
//! - `fiat=1` (optional): without `amount`, the keypad starts in `currency`;
//! - `description` (optional): the invoice's description;
//! - `request` (optional): names the receive screen that made the link, so it can tell when one of
//!   the invoices issued for it is paid.
//!
//! A payer can change the parameters of a link, but all that gets them is an invoice for what they
//! asked for: what was received is what the invoices say, never what the link said.
//!
//! The page's keypad is the app's own: each key is an action the portal answers with
//! [`crate::keypad::press`], and the amount it shows is drawn again. The payer may leave a note
//! with the payment, which comes back with it in the invoice's metadata.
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
    Currency, Engine, PaymentNotes,
    cassis::cassis_network,
    mints::host_of,
    price::sats_at,
    store::{CassisStatus, CassisTx, CassisTxHash},
};
use crate::keypad::{self, Key, Unit};

const ALPN: &[u8] = b"cassis-order";
/// What the portal calls itself, to the payer.
const NAME: &str = "Praline";
/// The longest note a payer may leave, in characters.
const MAX_NOTE_CHARS: usize = 280;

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

/// How much a link asks for.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Amount {
    Sats(u64),
    /// An amount of fiat, turned into sats when the invoice is made.
    Fiat(f64, Currency),
}

impl Amount {
    /// The `amount` and `currency` parameters of a link.
    fn params(self) -> (String, Option<Currency>) {
        match self {
            Amount::Sats(sats) => (sats.to_string(), None),
            Amount::Fiat(value, currency) => {
                (format!("{value:.0$}", currency.decimals()), Some(currency))
            }
        }
    }
}

/// What a link asks for, from the parameters of the `hello`.
struct Ask {
    /// The mints its invoices can be paid at.
    mint_urls: Vec<String>,
    amount: Option<Amount>,
    /// Without an amount, the fiat currency the payer may type it in.
    currency: Option<Currency>,
    /// Without an amount, whether the keypad starts in `currency`.
    in_fiat: bool,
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

/// What a link asks for, read from its parameters, payable at those of `mints` it names.
fn read_ask(params: &HashMap<String, String>, mints: &[String]) -> Result<Ask, String> {
    const INVALID: &str = "this link asks for no valid amount";
    let hosts: Vec<&str> = params
        .get("mint")
        .ok_or("this link names no mint")?
        .split(',')
        .collect();
    let mint_urls: Vec<String> = mints
        .iter()
        .filter(|url| cassis_network(url).is_some() && hosts.contains(&host_of(url).as_str()))
        .cloned()
        .collect();
    if mint_urls.is_empty() {
        return Err("this wallet no longer receives at the mints of this link".into());
    }
    let currency = match params.get("currency") {
        Some(code) => Some(
            Currency::from_code(code)
                .ok_or("this link asks for a currency the wallet does not know")?,
        ),
        None => None,
    };
    let amount = match (params.get("amount"), currency) {
        (Some(amount), None) => Some(Amount::Sats(
            amount
                .parse()
                .ok()
                .filter(|sats| *sats > 0)
                .ok_or(INVALID)?,
        )),
        (Some(amount), Some(currency)) => Some(Amount::Fiat(
            amount
                .parse::<f64>()
                .ok()
                .filter(|v| v.is_finite() && *v > 0.)
                .ok_or(INVALID)?,
            currency,
        )),
        (None, _) => None,
    };
    let typed_in = currency.filter(|_| amount.is_none());
    Ok(Ask {
        mint_urls,
        amount,
        currency: typed_in,
        in_fiat: typed_in.is_some() && params.get("fiat").is_some_and(|v| v == "1"),
        description: params.get("description").filter(|d| !d.is_empty()).cloned(),
        request: params.get("request").filter(|r| !r.is_empty()).cloned(),
    })
}

/// The note the payer typed, if any.
fn note_of(value: Option<&hypereffect::Value>) -> Option<String> {
    let note = value?.as_str()?.trim();
    (!note.is_empty()).then(|| note.chars().take(MAX_NOTE_CHARS).collect())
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
            typed: String::new(),
            unit: Unit::Sats,
            price: None,
        };
        if let Err(error) = flow.run(recv).await {
            tracing::warn!("portal flow ended: {error}");
        }
        connection.close(0u32.into(), b"done");
    }

    /// A link to the portal asking for `amount` (or for what the payer chooses, if `None`, in sats
    /// or in `currency`, which the keypad starts in if `in_fiat`) at any of the mints at
    /// `mint_urls`, which the link names by their hosts, comma-separated.
    pub async fn receive_link(
        &self,
        mint_urls: &[String],
        amount: Option<Amount>,
        currency: Currency,
        in_fiat: bool,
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
            match amount {
                Some(amount) => {
                    let (amount, currency) = amount.params();
                    uri.push_str(&format!("&amount={amount}"));
                    if let Some(currency) = currency {
                        uri.push_str(&format!("&currency={currency}"));
                    }
                }
                None => {
                    uri.push_str(&format!("&currency={currency}"));
                    if in_fiat {
                        uri.push_str("&fiat=1");
                    }
                }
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

    /// The sats `amount` stands for at the price of the moment.
    async fn sats_for(&self, amount: Amount) -> Result<u64, String> {
        match amount {
            Amount::Sats(sats) => Ok(sats),
            Amount::Fiat(value, currency) => {
                let price = self
                    .price(currency)
                    .await
                    .map_err(|e| format!("No exchange rate right now: {e}"))?;
                sats_at(value, price).ok_or_else(|| "This amount is less than a sat.".to_owned())
            }
        }
    }

    /// Issue the invoice the wallet `payer` asked for on a link, with the `note` it left, and file
    /// it under the link's request.
    async fn link_invoice(
        &self,
        ask: &Ask,
        amount_sat: u64,
        payer: &str,
        note: Option<String>,
    ) -> Result<Invoice, String> {
        let invoice = self
            .issue_invoice(
                &ask.mint_urls,
                amount_sat,
                None,
                PaymentNotes {
                    memo: ask.description.clone(),
                    payer: Some(payer.to_owned()),
                    note,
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
    /// The amount typed on the page's keypad, see [`keypad::press`].
    typed: String,
    unit: Unit,
    /// The price of a bitcoin in the fiat the payer types in, once asked for.
    price: Option<Result<f64, String>>,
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
        let in_sats = match (self.unit, &self.price) {
            (Unit::Sats, _) => None,
            (Unit::Fiat(currency), Some(Ok(price))) => Some(
                sats_at(keypad::fiat(&self.typed, currency), *price)
                    .map_or(String::new(), |sats| {
                        format!("≈ {}", crate::fmt::sats(sats))
                    }),
            ),
            (Unit::Fiat(_), Some(Err(error))) => {
                Some(format!("No exchange rate right now: {error}"))
            }
            (Unit::Fiat(_), None) => Some("Fetching the exchange rate…".to_owned()),
        };
        let typed = Typed {
            text: &self.typed,
            unit: self.unit,
            in_sats,
        };
        self.redraw(page(ask, &typed, status, &payments)).await
    }

    /// Learn the price of a bitcoin in the fiat the payer types in, again if it may be old.
    async fn fetch_price(&mut self) {
        if let Unit::Fiat(currency) = self.unit {
            self.price = Some(self.engine.price(currency).await);
        }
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
        let mints: Vec<String> = self.engine.0.cassis_mints().iter().cloned().collect();
        let ask = read_ask(&params, &mints);
        let mut metadata = Metadata::new().name(NAME);
        if let Ok(ask) = &ask {
            if let Some(description) = &ask.description {
                metadata = metadata.description(description);
            }
            // An amount set is paid once.
            if ask.amount.is_some() {
                metadata = metadata.extra("mode", "single_use");
            }
        }
        self.send(ServerMessage::from(metadata).to_line()).await?;

        let ask = match ask {
            Ok(ask) => ask,
            Err(error) => return self.fail(error, &mut lines).await,
        };
        match ask.amount {
            // Simple: the invoice straight away, and no page.
            Some(amount) => {
                let invoice = match self.engine.sats_for(amount).await {
                    Ok(sats) => {
                        self.engine
                            .link_invoice(&ask, sats, &self.payer, None)
                            .await
                    }
                    Err(error) => Err(error),
                };
                match invoice {
                    Ok(invoice) => {
                        self.send_invoice(&invoice, ask.description.as_deref())
                            .await?;
                        self.drain(&mut lines).await
                    }
                    Err(error) => self.fail(error, &mut lines).await,
                }
            }
            // Custom amount: ask how much, then send the invoice for it.
            None => {
                let (paid_tx, mut paid_rx) = tokio::sync::mpsc::unbounded_channel();
                if let (Some(currency), true) = (ask.currency, ask.in_fiat) {
                    self.unit = Unit::Fiat(currency);
                    self.fetch_price().await;
                }
                self.send(ServerMessage::signal(json!({"pay": {"note": ""}})).to_line())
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
                            self.typed.clear();
                            self.show(&ask, &Status::None).await?;
                        }
                    }
                }
            }
        }
    }

    /// Show the payer why the link cannot be paid, and wait for it to leave.
    async fn fail(
        &mut self,
        error: String,
        lines: &mut tokio::io::Lines<BufReader<RecvStream>>,
    ) -> Result<(), String> {
        self.redraw(column("page").child(notice("status").variant("failure").text(error)))
            .await?;
        self.drain(lines).await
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
        match action.name.as_str() {
            "key" => {
                let key = action
                    .payload_as::<String>()
                    .and_then(|k| Key::from_name(&k));
                match key.and_then(|key| keypad::press(&self.typed, key, self.unit)) {
                    Some(typed) => {
                        self.typed = typed;
                        self.show(ask, &Status::None).await
                    }
                    None => Ok(()),
                }
            }
            "unit" => {
                let Some(currency) = ask.currency else {
                    return Ok(());
                };
                self.unit = match self.unit {
                    Unit::Sats => Unit::Fiat(currency),
                    Unit::Fiat(_) => Unit::Sats,
                };
                self.typed.clear();
                self.fetch_price().await;
                self.show(ask, &Status::None).await
            }
            "continue" => self.pay(ask, &action, paid).await,
            name => {
                tracing::debug!("portal: unknown action {name}");
                Ok(())
            }
        }
    }

    /// Send the invoice for what the payer typed.
    async fn pay(
        &mut self,
        ask: &Ask,
        action: &Action,
        paid: &tokio::sync::mpsc::UnboundedSender<()>,
    ) -> Result<(), String> {
        let amount = match self.unit {
            Unit::Sats => Some(Amount::Sats(keypad::sats(&self.typed)))
                .filter(|_| keypad::sats(&self.typed) > 0),
            Unit::Fiat(currency) => {
                let value = keypad::fiat(&self.typed, currency);
                (value > 0.).then_some(Amount::Fiat(value, currency))
            }
        };
        let Some(amount) = amount else {
            let hint = format!("Type how much to pay, in {}.", self.unit.code());
            return self.show(ask, &Status::Error(hint)).await;
        };
        let sats = match self.engine.sats_for(amount).await {
            Ok(sats) => sats,
            Err(error) => return self.show(ask, &Status::Error(error)).await,
        };
        let note = note_of(action.signal("pay.note"));
        let invoice = match self.engine.link_invoice(ask, sats, &self.payer, note).await {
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

/// The amount on the page's keypad.
struct Typed<'a> {
    text: &'a str,
    unit: Unit,
    /// In fiat, what it is in sats, or why that is not known.
    in_sats: Option<String>,
}

/// The page of a custom amount flow, with the `payments` the payer made before.
fn page(ask: &Ask, typed: &Typed, status: &Status, payments: &[CassisTx]) -> vtree::Node {
    let status = match status {
        Status::None => None,
        Status::Error(error) => Some(notice("status").variant("failure").text(error.as_str())),
        Status::Sent(sats) => Some(
            notice("status")
                .variant("info")
                .text(format!("Pay the invoice for {sats} sats in your wallet.")),
        ),
    };
    let unit_switch = ask.currency.map(|currency| {
        button("unit")
            .variant("plain")
            .label(match typed.unit {
                Unit::Sats => format!("Pay in {currency}"),
                Unit::Fiat(_) => "Pay in sats".to_owned(),
            })
            .on_press(Handler::action("unit"))
    });
    column("page")
        .child(text("title").variant("h1").text(format!("Pay {NAME}")))
        .children(
            ask.description
                .as_deref()
                .map(|d| text("description").text(d)),
        )
        .child(
            column("typed")
                .set("align", "center")
                .set("gap", "small")
                .child(
                    text("amount")
                        .variant("h1")
                        .text(keypad::shown(typed.text, typed.unit)),
                )
                .children(
                    typed
                        .in_sats
                        .clone()
                        .map(|hint| text("in-sats").variant("caption").text(hint)),
                )
                .children(unit_switch),
        )
        .child(keys(typed.unit))
        .child(
            input("note")
                .label("Note (optional)")
                .placeholder("A word for the payee")
                .bind("pay.note"),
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

/// The keypad, the app's own: each key tells the portal it was pressed.
fn keys(unit: Unit) -> vtree::Node {
    column("keypad")
        .set("gap", "small")
        .children(keypad::rows(unit).into_iter().enumerate().map(|(i, keys)| {
            row(format!("keys-{i}"))
                .set("justify", "center")
                .children(keys.map(|key| {
                    button(format!("key-{}", key.name()))
                        .label(key.label())
                        .on_press(Handler::action("key").payload(key.name()))
                }))
        }))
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

    const MINT: &str = "https://mint.example";

    fn params(pairs: &[(&str, &str)]) -> HashMap<String, String> {
        pairs
            .iter()
            .map(|(k, v)| (k.to_string(), v.to_string()))
            .collect()
    }

    fn ask(pairs: &[(&str, &str)]) -> Result<Ask, String> {
        let mut pairs = pairs.to_vec();
        pairs.push(("mint", "mint.example"));
        read_ask(&params(&pairs), &[MINT.to_owned()])
    }

    #[test]
    fn reads_links() {
        assert!(read_ask(&params(&[]), &[MINT.to_owned()]).is_err());
        let sats = ask(&[("amount", "21"), ("description", "")]).unwrap();
        assert_eq!(sats.amount, Some(Amount::Sats(21)));
        assert_eq!(sats.description, None);
        assert!(ask(&[("amount", "0")]).is_err());

        let fiat = ask(&[("amount", "12.50"), ("currency", "eur")]).unwrap();
        assert_eq!(fiat.amount, Some(Amount::Fiat(12.5, Currency::Eur)));
        assert_eq!(fiat.currency, None);
        assert!(ask(&[("amount", "1"), ("currency", "XYZ")]).is_err());
        assert!(ask(&[("amount", "-1"), ("currency", "USD")]).is_err());

        let open = ask(&[("currency", "usd"), ("fiat", "1")]).unwrap();
        assert_eq!(open.amount, None);
        assert_eq!(open.currency, Some(Currency::Usd));
        assert!(open.in_fiat);
        assert!(!ask(&[]).unwrap().in_fiat);
        assert!(!ask(&[("fiat", "1")]).unwrap().in_fiat);
    }

    #[test]
    fn writes_amounts() {
        assert_eq!(Amount::Sats(21).params(), ("21".into(), None));
        assert_eq!(
            Amount::Fiat(12.5, Currency::Usd).params(),
            ("12.50".into(), Some(Currency::Usd))
        );
        assert_eq!(
            Amount::Fiat(1500., Currency::Jpy).params(),
            ("1500".into(), Some(Currency::Jpy))
        );
    }

    #[test]
    fn reads_notes() {
        assert_eq!(note_of(Some(&json!("  hi  "))), Some("hi".into()));
        assert_eq!(note_of(Some(&json!(" "))), None);
        assert_eq!(note_of(Some(&json!(3))), None);
        let long = "é".repeat(MAX_NOTE_CHARS + 10);
        assert_eq!(
            note_of(Some(&json!(long))).unwrap().chars().count(),
            MAX_NOTE_CHARS
        );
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
