use std::{str::FromStr, sync::Arc};

use cdk::{
    Amount,
    amount::SplitTarget,
    cdk_database::WalletDatabase,
    mint_url::MintUrl,
    nuts::{CurrencyUnit, MintQuoteState, PaymentMethod, Token, nut00::KnownMethod},
    wallet::{MeltOutcome, MeltQuote, MintQuote, ReceiveOptions, SendMemo, SendOptions, Wallet},
};

use super::{
    Engine,
    htlc::{refund_key, refundable_with, token_payment_hash},
    store::{Blob, BlobKey, CassisDirection, CassisTxHash},
    transactions::cassis_metadata,
};

const MINT_ORDER_KEY: &str = "setting/mint_order";

/// A mint of the wallet, with what it holds.
#[derive(Clone, Debug, PartialEq)]
pub struct MintSummary {
    pub url: String,
    /// The host it is served at, which names it before anything it says of itself.
    pub host: String,
    /// The name the mint gives itself, if any.
    pub name: Option<String>,
    /// What the wallet holds there, in sats.
    pub balance_sat: u64,
    /// Whether payments can be made through it with Cassis (`cashu::<host>`).
    pub cassis: bool,
    /// Whether the mint makes ecash from paid Lightning invoices (NUT-04 `bolt11`).
    pub lightning_deposit: bool,
    /// Whether the mint pays Lightning invoices out of ecash (NUT-05 `bolt11`).
    pub lightning_withdraw: bool,
    /// Whether the mint makes ecash from bitcoin sent to an address.
    pub onchain_deposit: bool,
    /// Whether the mint pays bitcoin addresses out of ecash.
    pub onchain_withdraw: bool,
}

impl MintSummary {
    /// `host · name`, or the host alone.
    pub fn title(&self) -> String {
        mint_title(&self.host, self.name.as_deref())
    }
}

/// How a mint is called in lists: its host, then the name it gives itself.
pub(crate) fn mint_title(host: &str, name: Option<&str>) -> String {
    match name {
        Some(name) if !name.is_empty() && name != host => format!("{host} · {name}"),
        _ => host.to_owned(),
    }
}

/// The URL of a mint as the wallet keeps it: with its scheme, and no trailing slash.
pub fn normalize_mint_url(input: &str) -> Result<String, String> {
    let input = input.trim();
    if input.is_empty() {
        return Err("enter the mint's address".into());
    }
    let with_scheme = if input.contains("://") {
        input.to_owned()
    } else {
        format!("https://{input}")
    };
    MintUrl::from_str(&with_scheme)
        .map(|url| url.to_string())
        .map_err(|e| format!("not a mint address: {e}"))
}

impl Engine {
    /// The cdk wallet of `url`, made on first use.
    pub(crate) fn wallet(&self, url: &str) -> Result<Arc<Wallet>, String> {
        let mut wallets = self.0.wallets.lock().unwrap_or_else(|e| e.into_inner());
        if let Some(wallet) = wallets.get(url) {
            return Ok(wallet.clone());
        }
        let wallet = Wallet::new(
            url,
            CurrencyUnit::Sat,
            Arc::new(self.0.store.clone()),
            self.0.seed,
            None,
        )
        .map_err(|e| e.to_string())?;
        let wallet = Arc::new(wallet);
        wallets.insert(url.to_owned(), wallet.clone());
        Ok(wallet)
    }

    /// Add a mint, checking that it answers. Returns it as it is listed.
    pub async fn add_mint(&self, url: &str) -> Result<MintSummary, String> {
        let url = normalize_mint_url(url)?;
        let engine = self.clone();
        self.run(async move {
            let wallet = engine.wallet(&url)?;
            let info = wallet
                .load_mint_info()
                .await
                .map_err(|e| format!("this mint does not answer: {e}"))?;
            cdk::cdk_database::WalletDatabase::add_mint(
                &engine.0.store,
                MintUrl::from_str(&url).map_err(|e| e.to_string())?,
                Some(info),
            )
            .await
            .map_err(|e| e.to_string())?;
            engine.open_cassis(&url);
            engine.mint_summary(&url).await
        })
        .await
    }

    /// The mints, in the order the user put them in; the others after, by address.
    pub async fn mints(&self) -> Result<Vec<MintSummary>, String> {
        let engine = self.clone();
        self.run(async move {
            let mut urls: Vec<String> =
                cdk::cdk_database::WalletDatabase::get_mints(&engine.0.store)
                    .await
                    .map_err(|e| e.to_string())?
                    .into_keys()
                    .map(|url| url.to_string())
                    .collect();
            let order = engine.mint_order();
            urls.sort_by_key(|url| {
                (
                    order.iter().position(|o| o == url).unwrap_or(usize::MAX),
                    url.clone(),
                )
            });
            let mut mints = Vec::with_capacity(urls.len());
            for url in urls {
                mints.push(engine.mint_summary(&url).await?);
            }
            Ok(mints)
        })
        .await
    }

    pub(crate) async fn mint_summary(&self, url: &str) -> Result<MintSummary, String> {
        let info = cdk::cdk_database::WalletDatabase::get_mint(
            &self.0.store,
            MintUrl::from_str(url).map_err(|e| e.to_string())?,
        )
        .await
        .map_err(|e| e.to_string())?;
        // What the mint says it supports in its info (NUT-06), under NUT-04 and NUT-05.
        let supports = |method: &PaymentMethod, deposit: bool| {
            info.as_ref().is_some_and(|info| {
                let unit = CurrencyUnit::Sat;
                if deposit {
                    !info.nuts.nut04.disabled
                        && info.nuts.nut04.get_settings(&unit, method).is_some()
                } else {
                    !info.nuts.nut05.disabled
                        && info.nuts.nut05.get_settings(&unit, method).is_some()
                }
            })
        };
        let onchain = PaymentMethod::Known(KnownMethod::Onchain);
        let (onchain_deposit, onchain_withdraw) =
            (supports(&onchain, true), supports(&onchain, false));
        let (lightning_deposit, lightning_withdraw) = (
            supports(&PaymentMethod::BOLT11, true),
            supports(&PaymentMethod::BOLT11, false),
        );
        let name = info
            .and_then(|info| info.name)
            .filter(|name| !name.is_empty());
        Ok(MintSummary {
            url: url.to_owned(),
            host: host_of(url),
            name,
            lightning_deposit,
            lightning_withdraw,
            onchain_deposit,
            onchain_withdraw,
            balance_sat: self.balance(url).await?,
            cassis: self.on_cassis(url),
        })
    }

    /// What the wallet holds at `url`, in sats.
    pub(crate) async fn balance(&self, url: &str) -> Result<u64, String> {
        let held = self
            .wallet(url)?
            .total_balance()
            .await
            .map_err(|e| e.to_string())?;
        Ok(u64::from(held))
    }

    /// The mints in the order the user put them in, by URL.
    fn mint_order(&self) -> Vec<String> {
        self.0
            .db
            .blobs()
            .get(BlobKey(MINT_ORDER_KEY.to_owned()))
            .ok()
            .flatten()
            .and_then(|blob| serde_json::from_slice(&blob.data).ok())
            .unwrap_or_default()
    }

    /// Keep the order the mints are listed in.
    pub fn set_mint_order(&self, urls: &[String]) -> Result<(), String> {
        let data = serde_json::to_vec(urls).map_err(|e| e.to_string())?;
        self.0
            .db
            .blobs()
            .upsert(&Blob {
                key: BlobKey(MINT_ORDER_KEY.to_owned()),
                kind: "setting".to_owned(),
                group: String::new(),
                data,
            })
            .map(|_| ())
            .map_err(|e| e.to_string())
    }

    /// Forget a mint. Only one that holds nothing.
    pub async fn remove_mint(&self, url: &str) -> Result<(), String> {
        if self.balance(url).await? > 0 {
            return Err("this mint still holds funds: withdraw or send them first".into());
        }
        cdk::cdk_database::WalletDatabase::remove_mint(
            &self.0.store,
            MintUrl::from_str(url).map_err(|e| e.to_string())?,
        )
        .await
        .map_err(|e| e.to_string())?;
        self.0
            .wallets
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .remove(url);
        Ok(())
    }

    /// Ask the mint for a Lightning invoice that, once paid, becomes ecash in the wallet.
    /// Returns the invoice and the quote to ask about with [`Engine::check_deposit`].
    pub async fn start_deposit(&self, url: &str, amount_sat: u64) -> Result<Deposit, String> {
        let (engine, url) = (self.clone(), url.to_owned());
        self.run(async move {
            let quote = engine
                .wallet(&url)?
                .mint_quote(
                    PaymentMethod::BOLT11,
                    Some(Amount::from(amount_sat)),
                    None,
                    None,
                )
                .await
                .map_err(|e| e.to_string())?;
            Ok(Deposit {
                quote_id: quote.id,
                invoice: quote.request,
                amount_sat,
                expiry: quote.expiry,
            })
        })
        .await
    }

    /// Ask the mint where a deposit is, taking its ecash if it was paid. The screen showing it
    /// asks every few seconds; every deposit is also asked about each minute while the app is
    /// open, see [`Engine::sweep_deposits`].
    ///
    /// Asked one at a time rather than with cdk's subscription: mints without websocket
    /// notifications for a quote's method get polled every 2 seconds by it, which runs into
    /// their rate limits.
    pub async fn check_deposit(&self, url: &str, quote_id: &str) -> Result<DepositState, String> {
        let (engine, url, quote_id) = (self.clone(), url.to_owned(), quote_id.to_owned());
        self.run(async move { engine.settle_deposit(&url, &quote_id).await })
            .await
    }

    /// [`Engine::check_deposit`], one at a time for each quote so that it is minted once.
    async fn settle_deposit(&self, url: &str, quote_id: &str) -> Result<DepositState, String> {
        let lock = self
            .0
            .deposit_locks()
            .entry(quote_id.to_owned())
            .or_default()
            .clone();
        let _held = lock.lock().await;
        let wallet = self.wallet(url)?;
        let quote = wallet
            .check_mint_quote_status(quote_id)
            .await
            .map_err(|e| e.to_string())?;
        if quote.amount_mintable() > Amount::ZERO {
            let proofs = wallet
                .mint(quote_id, SplitTarget::default(), None)
                .await
                .map_err(|e| e.to_string())?;
            self.changed();
            return Ok(DepositState::Received(
                proofs.iter().map(|p| u64::from(p.amount)).sum(),
            ));
        }
        let issued = match quote.state {
            MintQuoteState::Issued => quote.amount.unwrap_or(quote.amount_issued),
            _ => quote.amount_issued,
        };
        if issued > Amount::ZERO {
            return Ok(DepositState::Received(u64::from(issued)));
        }
        if quote.expiry != 0 && quote.expiry < super::store::unix_now() {
            return Ok(DepositState::Expired);
        }
        Ok(DepositState::Waiting)
    }

    /// The Lightning deposits at the mint at `url` still waiting to be paid, after asking the
    /// mint about each again: newest first.
    pub async fn pending_deposits(&self, url: &str) -> Result<Vec<Deposit>, String> {
        let (engine, url) = (self.clone(), url.to_owned());
        self.run(async move {
            Ok(engine
                .waiting_quotes(&url, PaymentMethod::BOLT11)
                .await?
                .into_iter()
                .map(|q| Deposit {
                    amount_sat: q.amount.map_or(0, u64::from),
                    quote_id: q.id,
                    invoice: q.request,
                    expiry: q.expiry,
                })
                .collect())
        })
        .await
    }

    /// The onchain deposits at the mint at `url` still waiting for bitcoin, after asking the mint
    /// about each again: newest first.
    pub async fn pending_onchain_deposits(&self, url: &str) -> Result<Vec<OnchainDeposit>, String> {
        let (engine, url) = (self.clone(), url.to_owned());
        self.run(async move {
            Ok(engine
                .waiting_quotes(&url, PaymentMethod::Known(KnownMethod::Onchain))
                .await?
                .into_iter()
                .map(|q| OnchainDeposit {
                    quote_id: q.id,
                    address: q.request,
                    expiry: q.expiry,
                })
                .collect())
        })
        .await
    }

    async fn waiting_quotes(
        &self,
        url: &str,
        method: PaymentMethod,
    ) -> Result<Vec<MintQuote>, String> {
        let mint_url = MintUrl::from_str(url).map_err(|e| e.to_string())?;
        let mut quotes: Vec<MintQuote> = WalletDatabase::get_mint_quotes(&self.0.store)
            .await
            .map_err(|e| e.to_string())?
            .into_iter()
            .filter(|q| q.mint_url == mint_url && q.payment_method == method && waiting(q))
            .collect();
        quotes.sort_by_key(|q| std::cmp::Reverse(q.expiry));
        let mut still = Vec::new();
        for quote in quotes {
            // One the mint did not answer about is kept, to be asked about again.
            if !matches!(
                self.settle_deposit(url, &quote.id).await,
                Ok(DepositState::Received(_) | DepositState::Expired)
            ) {
                still.push(quote);
            }
        }
        Ok(still)
    }

    /// What it would cost to pay a Lightning invoice out of the mint.
    pub async fn quote_withdrawal(&self, url: &str, invoice: &str) -> Result<Withdrawal, String> {
        let (engine, url, invoice) = (self.clone(), url.to_owned(), invoice.trim().to_owned());
        self.run(async move {
            let quote = engine
                .wallet(&url)?
                .melt_quote(PaymentMethod::BOLT11, invoice, None, None)
                .await
                .map_err(|e| e.to_string())?;
            Ok(Withdrawal {
                quote_id: quote.id,
                amount_sat: u64::from(quote.amount),
                fee_reserve_sat: u64::from(quote.fee_reserve),
            })
        })
        .await
    }

    /// Pay the invoice of a [`Withdrawal`]. Returns the fee that was paid.
    pub async fn confirm_withdrawal(&self, url: &str, quote_id: &str) -> Result<u64, String> {
        let (engine, url, quote_id) = (self.clone(), url.to_owned(), quote_id.to_owned());
        self.run(async move {
            let wallet = engine.wallet(&url)?;
            let prepared = wallet
                .prepare_melt(&quote_id, Default::default())
                .await
                .map_err(|e| e.to_string())?;
            let finalized = prepared.confirm().await.map_err(|e| e.to_string())?;
            Ok(u64::from(finalized.fee_paid()))
        })
        .await
    }

    /// Ask the mints about the deposits waiting to be paid, taking the ecash of those that were.
    /// With `prune`, at startup, every deposit there is gets asked about, so those paid while the
    /// app was closed are taken, and the quotes that can make no more ecash are forgotten.
    pub(crate) async fn sweep_deposits(&self, prune: bool) {
        let quotes = WalletDatabase::get_mint_quotes(&self.0.store)
            .await
            .unwrap_or_default();
        for quote in quotes.into_iter().filter(|q| prune || waiting(q)) {
            let url = quote.mint_url.to_string();
            let url = url.trim_end_matches('/');
            // On no answer the quote is asked about again the next time.
            let state = match self.settle_deposit(url, &quote.id).await {
                Ok(state) => state,
                Err(error) => {
                    tracing::warn!("checking deposit {} at {url}: {error}", quote.id);
                    continue;
                }
            };
            if !prune || state == DepositState::Waiting {
                continue;
            }
            // An invoice is paid once, and not after it expires; an address can still be paid
            // after, so it is kept a week longer.
            let forget = quote.payment_method == PaymentMethod::BOLT11
                || (quote.expiry != 0 && quote.expiry + 7 * 24 * 3600 < super::store::unix_now());
            if forget {
                let _ = WalletDatabase::remove_mint_quote(&self.0.store, &quote.id).await;
            }
        }
    }

    /// Ask the mint for a bitcoin address that, once paid, becomes ecash in the wallet.
    /// Returns the address and the quote to ask about with [`Engine::check_deposit`].
    pub async fn start_onchain_deposit(&self, url: &str) -> Result<OnchainDeposit, String> {
        let (engine, url) = (self.clone(), url.to_owned());
        self.run(async move {
            let quote = engine
                .wallet(&url)?
                .mint_quote(PaymentMethod::Known(KnownMethod::Onchain), None, None, None)
                .await
                .map_err(|e| e.to_string())?;
            Ok(OnchainDeposit {
                quote_id: quote.id,
                address: quote.request,
                expiry: quote.expiry,
            })
        })
        .await
    }

    /// The ways the mint offers to pay `amount_sat` to a bitcoin address, one for each fee level.
    pub async fn quote_onchain_withdrawal(
        &self,
        url: &str,
        address: &str,
        amount_sat: u64,
    ) -> Result<Vec<OnchainOption>, String> {
        let (engine, url, address) = (self.clone(), url.to_owned(), address.trim().to_owned());
        self.run(async move {
            let quotes = engine
                .wallet(&url)?
                .quote_onchain_melt_options(&address, Amount::from(amount_sat), None)
                .await
                .map_err(|e| e.to_string())?;
            let mut options: Vec<_> = quotes
                .into_iter()
                .map(|quote| OnchainOption {
                    amount_sat: u64::from(quote.amount),
                    fee_reserve_sat: u64::from(quote.fee_reserve),
                    estimated_blocks: quote.estimated_blocks,
                    quote,
                })
                .collect();
            options.sort_by_key(|o| o.fee_reserve_sat);
            Ok(options)
        })
        .await
    }

    /// Pay to the address with the fee level of `option`. Returns the fee that was paid, or none
    /// if the payment was sent but is not settled yet.
    pub async fn confirm_onchain_withdrawal(
        &self,
        url: &str,
        option: &OnchainOption,
    ) -> Result<Option<u64>, String> {
        let (engine, url, quote) = (self.clone(), url.to_owned(), option.quote.clone());
        self.run(async move {
            let wallet = engine.wallet(&url)?;
            let quote_id = quote.id.clone();
            wallet
                .select_onchain_melt_quote(quote)
                .await
                .map_err(|e| e.to_string())?;
            let prepared = wallet
                .prepare_melt(&quote_id, Default::default())
                .await
                .map_err(|e| e.to_string())?;
            match prepared
                .confirm_prefer_async()
                .await
                .map_err(|e| e.to_string())?
            {
                MeltOutcome::Paid(finalized) => Ok(Some(u64::from(finalized.fee_paid()))),
                MeltOutcome::Pending(_) => Ok(None),
            }
        })
        .await
    }

    /// Take `amount_sat` out of the mint as a token anyone can redeem.
    pub async fn send_token(
        &self,
        url: &str,
        amount_sat: u64,
        memo: Option<String>,
    ) -> Result<String, String> {
        let (engine, url) = (self.clone(), url.to_owned());
        self.run(async move {
            let options = SendOptions {
                memo: memo.filter(|m| !m.is_empty()).map(|memo| SendMemo {
                    memo,
                    include_memo: true,
                }),
                ..Default::default()
            };
            let wallet = engine.wallet(&url)?;
            let prepared = wallet
                .prepare_send(Amount::from(amount_sat), options)
                .await
                .map_err(|e| e.to_string())?;
            let token = prepared.confirm(None).await.map_err(|e| e.to_string())?;
            Ok(token.to_string())
        })
        .await
    }

    /// Redeem a token, adding its mint if the wallet does not know it. Returns the mint's URL and
    /// the sats received.
    ///
    /// A token whose proofs are locked in an HTLC is the pending token of a payment: once its
    /// locktime has passed, it is refunded with the wallet's refund key, and the receive is tied
    /// to the Cassis payment that funded it.
    pub async fn receive_token(&self, token: &str) -> Result<(String, u64), String> {
        let token = token.trim().to_owned();
        let parsed = Token::from_str(&token).map_err(|e| format!("not a cashu token: {e}"))?;
        let url = parsed.mint_url().map_err(|e| e.to_string())?.to_string();
        let known = self.mints().await?.iter().any(|m| m.url == url);
        if !known {
            self.add_mint(&url).await?;
        }
        let (engine, mint) = (self.clone(), url.clone());
        let received = self
            .run(async move {
                let key = refund_key(&engine.0.seed);
                let mut options = ReceiveOptions::default();
                if refundable_with(&parsed, &key) {
                    options.p2pk_signing_keys = vec![key];
                }
                if let Some(hash) = token_payment_hash(&parsed) {
                    let payment = engine
                        .0
                        .db
                        .cassis_txes()
                        .get(CassisTxHash(hash.clone()))
                        .ok()
                        .flatten()
                        .is_some_and(|row| {
                            row.direction == CassisDirection::Sent && row.mint_url == mint
                        });
                    if payment {
                        options.metadata = cassis_metadata(hash);
                    }
                }
                engine
                    .wallet(&mint)?
                    .receive(&token, options)
                    .await
                    .map_err(|e| e.to_string())
            })
            .await?;
        Ok((url, u64::from(received)))
    }
}

/// A deposit waiting for its Lightning invoice to be paid.
#[derive(Clone, Debug, PartialEq)]
pub struct Deposit {
    pub quote_id: String,
    /// The BOLT11 invoice to pay.
    pub invoice: String,
    pub amount_sat: u64,
    pub expiry: u64,
}

/// Where a deposit is, as its mint says.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum DepositState {
    /// Not paid yet.
    Waiting,
    /// Its ecash is in the wallet, these sats of it, taken now or before.
    Received(u64),
    /// It can no longer be paid, and never was.
    Expired,
}

/// Whether a quote may still be paid, as the wallet last knew of it.
fn waiting(quote: &MintQuote) -> bool {
    quote.state != MintQuoteState::Issued
        && quote.amount_issued == Amount::ZERO
        && (quote.expiry == 0 || quote.expiry >= super::store::unix_now())
}

/// A deposit waiting for bitcoin to arrive at its address.
#[derive(Clone, Debug, PartialEq)]
pub struct OnchainDeposit {
    pub quote_id: String,
    pub address: String,
    /// Zero if the address does not expire.
    pub expiry: u64,
}

/// A bitcoin payment out of a mint, quoted at one fee level and not yet made.
#[derive(Clone, Debug, PartialEq)]
pub struct OnchainOption {
    pub amount_sat: u64,
    /// The most the network fee can be; what is not used is returned.
    pub fee_reserve_sat: u64,
    /// How long the mint expects the payment to take to confirm.
    pub estimated_blocks: Option<u32>,
    quote: MeltQuote,
}

/// A Lightning payment out of a mint, quoted and not yet made.
#[derive(Clone, Debug, PartialEq)]
pub struct Withdrawal {
    pub quote_id: String,
    pub amount_sat: u64,
    /// The most the Lightning fee can be; what is not used is returned.
    pub fee_reserve_sat: u64,
}

pub(crate) fn host_of(url: &str) -> String {
    url.split_once("://")
        .map_or(url, |(_, rest)| rest)
        .trim_end_matches('/')
        .to_owned()
}
