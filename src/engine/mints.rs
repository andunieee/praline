use std::{collections::HashSet, str::FromStr, sync::Arc};

use cdk::{
    Amount, Bolt11Invoice, MintQuoteRequest,
    amount::SplitTarget,
    cdk_database::WalletDatabase,
    lightning_invoice::Currency,
    mint_url::MintUrl,
    nuts::{
        CurrencyUnit, MeltQuoteState, MintInfo, MintQuoteBolt11Request, MintQuoteOnchainRequest,
        MintQuoteState, PaymentMethod, SecretKey, Token, nut00::KnownMethod,
        nut04::MintMethodOptions,
    },
    wallet::{
        MeltQuote, MintQuote, ReceiveOptions, SendMemo, SendOptions, Wallet,
        types::{TransactionDirection, TransactionId, TransactionStatus},
    },
};

use super::{
    Engine, TEST_MONEY, chain,
    htlc::{refund_key, refundable_with, token_payment_hash},
    store::{
        Blob, BlobKey, CassisDirection, CassisTxHash, DepositQuoteId, DepositRecord, unix_now,
    },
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

/// What a mint says of itself (NUT-06), shown while it is being added.
#[derive(Clone, Debug, PartialEq)]
pub struct MintPreview {
    pub host: String,
    pub name: Option<String>,
    pub description: Option<String>,
    pub icon_url: Option<String>,
    /// The software it runs, as `name/version`.
    pub version: Option<String>,
    /// Its message of the day.
    pub motd: Option<String>,
    pub lightning_deposit: bool,
    pub lightning_withdraw: bool,
    pub onchain_deposit: bool,
    pub onchain_withdraw: bool,
}

impl MintPreview {
    fn new(url: &str, info: &MintInfo) -> Self {
        let given = |text: &Option<String>| text.clone().filter(|text| !text.trim().is_empty());
        let onchain = PaymentMethod::Known(KnownMethod::Onchain);
        Self {
            host: host_of(url),
            name: given(&info.name),
            description: given(&info.description),
            icon_url: given(&info.icon_url),
            version: info.version.as_ref().map(|version| version.to_string()),
            motd: given(&info.motd),
            lightning_deposit: supports(info, &PaymentMethod::BOLT11, true),
            lightning_withdraw: supports(info, &PaymentMethod::BOLT11, false),
            onchain_deposit: supports(info, &onchain, true),
            onchain_withdraw: supports(info, &onchain, false),
        }
    }
}

/// How far the adding of a mint has come, told as it goes.
#[derive(Clone, Debug, PartialEq)]
pub enum AddingStep {
    /// It answered with what it says of itself.
    Info(MintPreview),
    /// It deals in sats: whether they are real or test money is being told, which can take a
    /// few seconds.
    CheckingMoney,
    /// It is kept: what the recovery phrase held there before it was restored is looked for.
    Recovering,
}

/// Whether a mint says in its info (NUT-06) that it supports `method` in sats, under NUT-04 to
/// make ecash (`deposit`) or under NUT-05 to pay out of it.
fn supports(info: &MintInfo, method: &PaymentMethod, deposit: bool) -> bool {
    let unit = CurrencyUnit::Sat;
    if deposit {
        !info.nuts.nut04.disabled && info.nuts.nut04.get_settings(&unit, method).is_some()
    } else {
        !info.nuts.nut05.disabled && info.nuts.nut05.get_settings(&unit, method).is_some()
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

/// Seconds the fake backend of a test mint may take to settle an invoice nobody paid.
const FAKE_SETTLE_SECS: u64 = 6;

/// Whether the wallet can hold the ecash of a mint: it must deal in sats, and in the money of
/// this build, see [`TEST_MONEY`].
async fn check_money(
    wallet: &Wallet,
    info: &MintInfo,
    progress: &impl Fn(AddingStep),
) -> Result<(), String> {
    let client = wallet.mint_connector();
    let keysets = client
        .get_mint_keysets()
        .await
        .map_err(|e| format!("this mint does not answer: {e}"))?;
    if !keysets
        .keysets
        .iter()
        .any(|k| k.active && k.unit == CurrencyUnit::Sat)
    {
        return Err("this mint does not deal in sats".into());
    }
    progress(AddingStep::CheckingMoney);
    match (real_sats(wallet, info).await?, TEST_MONEY) {
        (true, true) => Err("this mint deals in real sats, not test money".into()),
        (false, false) => Err("this mint deals in test money, not real sats".into()),
        _ => Ok(()),
    }
}

/// Whether the sats of a mint are real, from where it takes deposits: a lightning invoice or an
/// address of mainnet, and an invoice that nobody pays staying unpaid (the fake backends of test
/// mints settle theirs by themselves, mainnet-looking or not). A mint that takes no deposits
/// cannot be told, and its sats are not taken for real.
async fn real_sats(wallet: &Wallet, info: &MintInfo) -> Result<bool, String> {
    let client = wallet.mint_connector();
    let answer = |e: cdk::Error| format!("this mint does not answer: {e}");
    let deposit = |method: &PaymentMethod| {
        (!info.nuts.nut04.disabled)
            .then(|| info.nuts.nut04.get_settings(&CurrencyUnit::Sat, method))
            .flatten()
    };
    if let Some(settings) = deposit(&PaymentMethod::BOLT11) {
        let quote = client
            .post_mint_quote(MintQuoteRequest::Bolt11(MintQuoteBolt11Request {
                amount: settings.min_amount.unwrap_or(Amount::ONE).max(Amount::ONE),
                unit: CurrencyUnit::Sat,
                description: None,
                pubkey: None,
            }))
            .await
            .map_err(answer)?;
        let invoice = Bolt11Invoice::from_str(quote.request())
            .map_err(|e| format!("this mint gives an invalid invoice: {e}"))?;
        if invoice.currency() != Currency::Bitcoin {
            return Ok(false);
        }
        for _ in 0..FAKE_SETTLE_SECS {
            tokio::time::sleep(std::time::Duration::from_secs(1)).await;
            let state = client
                .get_mint_quote_status(PaymentMethod::BOLT11, quote.quote())
                .await
                .map_err(answer)?
                .state();
            if matches!(state, Some(MintQuoteState::Paid | MintQuoteState::Issued)) {
                return Ok(false);
            }
        }
        return Ok(true);
    }
    if deposit(&PaymentMethod::Known(KnownMethod::Onchain)).is_some() {
        let quote = client
            .post_mint_quote(MintQuoteRequest::Onchain(MintQuoteOnchainRequest {
                unit: CurrencyUnit::Sat,
                pubkey: SecretKey::generate().public_key(),
            }))
            .await
            .map_err(answer)?;
        let address = bitcoin::Address::from_str(quote.request())
            .map_err(|e| format!("this mint gives an invalid address: {e}"))?;
        return Ok(address.is_valid_for_network(bitcoin::Network::Bitcoin));
    }
    Ok(false)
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
        self.add_mint_telling(url, async_channel::unbounded().0)
            .await
    }

    /// [`Engine::add_mint`], sending to `progress` how far it has come.
    pub async fn add_mint_telling(
        &self,
        url: &str,
        progress: async_channel::Sender<AddingStep>,
    ) -> Result<MintSummary, String> {
        let url = normalize_mint_url(url)?;
        let engine = self.clone();
        self.run(async move {
            let progress = |step| {
                let _ = progress.try_send(step);
            };
            engine.put_mint(&url, progress).await?;
            // The phrase may have been used at this mint before it was restored.
            if engine.restored() {
                progress(AddingStep::Recovering);
                if let Err(error) = engine.recover_proofs(&url).await {
                    tracing::warn!("{url}: {error}");
                }
            }
            engine.back_up_mints();
            engine.mint_summary(&url).await
        })
        .await
    }

    /// Add a mint to the wallet, checking that it answers, and put it on Cassis. Returns its
    /// address as it is kept. How far it has come goes to `progress`.
    pub(crate) async fn put_mint(
        &self,
        url: &str,
        progress: impl Fn(AddingStep),
    ) -> Result<String, String> {
        let url = normalize_mint_url(url)?;
        let wallet = self.wallet(&url)?;
        let info = wallet
            .load_mint_info()
            .await
            .map_err(|e| format!("this mint does not answer: {e}"))?;
        progress(AddingStep::Info(MintPreview::new(&url, &info)));
        check_money(&wallet, &info, &progress).await?;
        cdk::cdk_database::WalletDatabase::add_mint(
            &self.0.store,
            MintUrl::from_str(&url).map_err(|e| e.to_string())?,
            Some(info),
        )
        .await
        .map_err(|e| e.to_string())?;
        self.open_cassis(&url);
        Ok(url)
    }

    /// The mints, in the order the user put them in; the others after, by address.
    pub async fn mints(&self) -> Result<Vec<MintSummary>, String> {
        let engine = self.clone();
        self.run(async move {
            let mut mints = Vec::new();
            for url in engine.mint_urls().await? {
                mints.push(engine.mint_summary(&url).await?);
            }
            Ok(mints)
        })
        .await
    }

    /// The addresses of the mints, in the order of [`Engine::mints`].
    pub(crate) async fn mint_urls(&self) -> Result<Vec<String>, String> {
        let mut urls: Vec<String> = cdk::cdk_database::WalletDatabase::get_mints(&self.0.store)
            .await
            .map_err(|e| e.to_string())?
            .into_keys()
            .map(|url| url.to_string())
            .collect();
        let order = self.mint_order();
        urls.sort_by_key(|url| {
            (
                order.iter().position(|o| o == url).unwrap_or(usize::MAX),
                url.clone(),
            )
        });
        Ok(urls)
    }

    pub(crate) async fn mint_summary(&self, url: &str) -> Result<MintSummary, String> {
        let info = cdk::cdk_database::WalletDatabase::get_mint(
            &self.0.store,
            MintUrl::from_str(url).map_err(|e| e.to_string())?,
        )
        .await
        .map_err(|e| e.to_string())?;
        let supports = |method: &PaymentMethod, deposit: bool| {
            info.as_ref()
                .is_some_and(|info| supports(info, method, deposit))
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
        self.store_mint_order(urls)?;
        self.back_up_mints();
        Ok(())
    }

    pub(crate) fn store_mint_order(&self, urls: &[String]) -> Result<(), String> {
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
        self.back_up_mints();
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
            engine.record_deposit(&quote)?;
            Ok(Deposit {
                quote_id: quote.id,
                invoice: quote.request,
                amount_sat,
                expiry: quote.expiry,
            })
        })
        .await
    }

    /// Keep what cdk does not of a deposit just asked for.
    fn record_deposit(&self, quote: &MintQuote) -> Result<(), String> {
        self.0
            .db
            .deposit_records()
            .upsert(&DepositRecord {
                quote_id: DepositQuoteId(quote.id.clone()),
                mint_url: quote.mint_url.to_string(),
                created_at: unix_now(),
                seen_sat: 0,
                confirmations: None,
            })
            .map(|_| ())
            .map_err(|e| e.to_string())
    }

    pub(crate) fn deposit_record(&self, quote_id: &str) -> Option<DepositRecord> {
        self.0
            .db
            .deposit_records()
            .get(DepositQuoteId(quote_id.to_owned()))
            .ok()
            .flatten()
    }

    /// A deposit as its screen shows it, by its quote, after asking the mint about it and, for
    /// an onchain one, looking at what the chain shows of its address. Once its ecash is in the
    /// wallet it is a transaction like any other.
    pub async fn deposit(&self, quote_id: &str) -> Result<DepositLookup, String> {
        let (engine, quote_id) = (self.clone(), quote_id.to_owned());
        self.run(async move {
            let stored = || async {
                WalletDatabase::get_mint_quote(&engine.0.store, &quote_id)
                    .await
                    .map_err(|e| e.to_string())
            };
            let Some(quote) = stored().await? else {
                return engine
                    .deposit_transaction(&quote_id)
                    .await?
                    .map(DepositLookup::Received)
                    .ok_or_else(|| "this deposit is gone".to_owned());
            };
            let url = quote.mint_url.to_string().trim_end_matches('/').to_owned();
            let error = match engine.settle_deposit(&url, &quote_id).await {
                Ok(DepositState::Received(_)) => {
                    if let Some(id) = engine.deposit_transaction(&quote_id).await? {
                        return Ok(DepositLookup::Received(id));
                    }
                    None
                }
                Ok(DepositState::Waiting) if is_onchain(&quote) => {
                    engine.watch_chain(&quote).await.err()
                }
                Ok(_) => None,
                Err(error) => Some(error),
            };
            let quote = stored().await?.unwrap_or(quote);
            let record = engine.deposit_record(&quote_id);
            let onchain = is_onchain(&quote);
            Ok(DepositLookup::Open(DepositView {
                status: deposit_status(&quote, record.as_ref()),
                mint_name: host_of(&url),
                confirmations_needed: match onchain {
                    true => engine.confirmations_needed(&url).await,
                    false => None,
                },
                amount_sat: quote.amount.map(u64::from),
                created_at: record.map_or(quote.updated_at, |r| r.created_at),
                expiry: quote.expiry,
                request: quote.request,
                quote_id: quote.id,
                onchain,
                error,
            }))
        })
        .await
    }

    /// The id of the newest transaction that took ecash for the deposit `quote_id`.
    async fn deposit_transaction(&self, quote_id: &str) -> Result<Option<String>, String> {
        Ok(self
            .0
            .store
            .list_transactions(None, Some(TransactionDirection::Incoming), None)
            .await
            .map_err(|e| e.to_string())?
            .into_iter()
            .find(|t| t.quote_id.as_deref() == Some(quote_id))
            .map(|t| t.id().to_string()))
    }

    /// How many confirmations the mint at `url` waits for before an onchain deposit is ecash.
    async fn confirmations_needed(&self, url: &str) -> Option<u32> {
        let info = WalletDatabase::get_mint(&self.0.store, MintUrl::from_str(url).ok()?)
            .await
            .ok()??;
        let settings = info.nuts.nut04.get_settings(
            &CurrencyUnit::Sat,
            &PaymentMethod::Known(KnownMethod::Onchain),
        )?;
        match settings.options? {
            MintMethodOptions::Onchain { confirmations } => Some(confirmations),
            _ => None,
        }
    }

    /// Look at what the chain shows of the address of an onchain deposit, before its mint sees
    /// it confirmed, keeping it in its record. Tells the screens when it changed.
    async fn watch_chain(&self, quote: &MintQuote) -> Result<(), String> {
        let seen = chain::address(&quote.request).await?;
        let mut record = self.deposit_record(&quote.id).unwrap_or(DepositRecord {
            quote_id: DepositQuoteId(quote.id.clone()),
            mint_url: quote.mint_url.to_string(),
            created_at: quote.updated_at,
            seen_sat: 0,
            confirmations: None,
        });
        let (seen_sat, confirmations) = seen.map_or((0, None), |s| (s.sats, Some(s.confirmations)));
        if (record.seen_sat, record.confirmations) == (seen_sat, confirmations) {
            return Ok(());
        }
        record.seen_sat = seen_sat;
        record.confirmations = confirmations;
        self.0
            .db
            .deposit_records()
            .upsert(&record)
            .map_err(|e| e.to_string())?;
        self.changed();
        Ok(())
    }

    /// Forget a deposit's quote, and what the wallet kept of it.
    async fn forget_deposit(&self, quote_id: &str) {
        let _ = WalletDatabase::remove_mint_quote(&self.0.store, quote_id).await;
        let id = DepositQuoteId(quote_id.to_owned());
        if self
            .0
            .db
            .deposit_records()
            .contains(id.clone())
            .unwrap_or(false)
        {
            let _ = self.0.db.deposit_records().delete(id);
        }
    }

    /// Ask the mint where a deposit is, taking its ecash if it was paid, for the tests.
    #[cfg(test)]
    pub async fn check_deposit(&self, url: &str, quote_id: &str) -> Result<DepositState, String> {
        let (engine, url, quote_id) = (self.clone(), url.to_owned(), quote_id.to_owned());
        self.run(async move { engine.settle_deposit(&url, &quote_id).await })
            .await
    }

    /// Ask the mint where a deposit is, taking its ecash if it was paid, one at a time for each
    /// quote so that it is minted once. The screen showing it asks every few seconds, see
    /// [`Engine::deposit`]; every deposit is also asked about each minute while the app is open,
    /// see [`Engine::sweep_deposits`].
    ///
    /// Asked one at a time rather than with cdk's subscription: mints without websocket
    /// notifications for a quote's method get polled every 2 seconds by it, which runs into
    /// their rate limits.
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
        let issued = issued(&quote);
        if issued > 0 {
            return Ok(DepositState::Received(issued));
        }
        if quote.expiry != 0 && quote.expiry < unix_now() {
            return Ok(DepositState::Expired);
        }
        Ok(DepositState::Waiting)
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

    /// Pay the invoice of a [`Withdrawal`]. Returns the id of its transaction, which is pending
    /// until the mint says the payment went through, see [`Engine::finalize_withdrawals`].
    pub async fn confirm_withdrawal(&self, url: &str, quote_id: &str) -> Result<String, String> {
        let (engine, url, quote_id) = (self.clone(), url.to_owned(), quote_id.to_owned());
        self.run(async move { engine.melt(&url, &quote_id).await })
            .await
    }

    /// Pay the quote `quote_id` out of the mint, without waiting for the payment to settle.
    /// Returns the id of its transaction.
    async fn melt(&self, url: &str, quote_id: &str) -> Result<String, String> {
        let wallet = self.wallet(url)?;
        let prepared = wallet
            .prepare_melt(quote_id, Default::default())
            .await
            .map_err(|e| e.to_string())?;
        let id = TransactionId::from_saga_id(prepared.operation_id()).to_string();
        prepared
            .confirm_prefer_async()
            .await
            .map_err(|e| e.to_string())?;
        Ok(id)
    }

    /// Forget the withdrawal quotes that expired unused: each fee level offered for an onchain
    /// withdrawal is one, and only the one paid with is used.
    pub(crate) async fn forget_lapsed_withdrawals(&self) {
        let quotes = WalletDatabase::get_melt_quotes(&self.0.store)
            .await
            .unwrap_or_default();
        for quote in quotes {
            if quote.state == MeltQuoteState::Unpaid
                && quote.used_by_operation.is_none()
                && quote.expiry != 0
                && quote.expiry < unix_now()
            {
                let _ = WalletDatabase::remove_melt_quote(&self.0.store, &quote.id).await;
            }
        }
    }

    /// Ask the mints about the withdrawals still under way, settling those that are done.
    pub(crate) async fn finalize_withdrawals(&self) {
        let Ok(txs) = self
            .0
            .store
            .list_transactions(None, Some(TransactionDirection::Outgoing), None)
            .await
        else {
            return;
        };
        let urls: HashSet<String> = txs
            .iter()
            .filter(|t| t.status == TransactionStatus::Pending && t.quote_id.is_some())
            .map(|t| t.mint_url.to_string().trim_end_matches('/').to_owned())
            .collect();
        for url in urls {
            let Ok(wallet) = self.wallet(&url) else {
                continue;
            };
            match wallet.finalize_pending_melts().await {
                Ok(done) if !done.is_empty() => self.changed(),
                Ok(_) => {}
                Err(error) => tracing::warn!("finalizing withdrawals at {url}: {error}"),
            }
        }
    }

    /// Ask the mints about the deposits waiting to be paid, taking the ecash of those that were,
    /// and look at the chain for the onchain ones. An invoice that was paid or expired is asked
    /// about once more, then forgotten. With `prune`, at startup, every deposit there is gets
    /// asked about, so those paid while the app was closed are taken, and the onchain quotes
    /// that can make no more ecash are forgotten too.
    pub(crate) async fn sweep_deposits(&self, prune: bool) {
        let quotes = WalletDatabase::get_mint_quotes(&self.0.store)
            .await
            .unwrap_or_default();
        if prune {
            let ids: HashSet<&str> = quotes.iter().map(|q| q.id.as_str()).collect();
            for record in self.0.db.deposit_records().all().unwrap_or_default() {
                if !ids.contains(record.quote_id.0.as_str()) {
                    let _ = self.0.db.deposit_records().delete(record.quote_id);
                }
            }
        }
        let lightning = |q: &MintQuote| q.payment_method == PaymentMethod::BOLT11;
        for quote in quotes
            .into_iter()
            .filter(|q| prune || waiting(q) || lightning(q))
        {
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
            if state == DepositState::Waiting {
                if is_onchain(&quote)
                    && let Err(error) = self.watch_chain(&quote).await
                {
                    tracing::warn!("looking for deposit {} on chain: {error}", quote.id);
                }
                continue;
            }
            // An invoice is paid once, and not after it expires; an address can still be paid
            // after, so it is kept a week longer.
            let forget = lightning(&quote)
                || (prune && quote.expiry != 0 && quote.expiry + 7 * 24 * 3600 < unix_now());
            if forget {
                self.forget_deposit(&quote.id).await;
                self.changed();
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
            engine.record_deposit(&quote)?;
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

    /// Pay to the address with the fee level of `option`. Returns the id of its transaction,
    /// which is pending until the mint says it broadcast it.
    pub async fn confirm_onchain_withdrawal(
        &self,
        url: &str,
        option: &OnchainOption,
    ) -> Result<String, String> {
        let (engine, url, quote) = (self.clone(), url.to_owned(), option.quote.clone());
        self.run(async move {
            let quote_id = quote.id.clone();
            engine
                .wallet(&url)?
                .select_onchain_melt_quote(quote)
                .await
                .map_err(|e| e.to_string())?;
            engine.melt(&url, &quote_id).await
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

    /// What a token holds, to be shown before it is redeemed.
    pub async fn inspect_token(&self, token: &str) -> Result<TokenPreview, String> {
        let parsed = parse_token(token)?;
        if parsed.unit().is_some_and(|unit| unit != CurrencyUnit::Sat) {
            return Err("this token is not in sats".into());
        }
        let mint_url = parsed.mint_url().map_err(|e| e.to_string())?.to_string();
        let amount_sat = u64::from(parsed.value().map_err(|e| e.to_string())?);
        let known = self.mints().await?.into_iter().find(|m| m.url == mint_url);
        Ok(TokenPreview {
            mint_title: known
                .as_ref()
                .map_or_else(|| host_of(&mint_url), MintSummary::title),
            known: known.is_some(),
            mint_url,
            amount_sat,
            memo: parsed.memo().clone().filter(|m| !m.is_empty()),
        })
    }

    /// Redeem a token, adding its mint if the wallet does not know it. Returns the mint's URL and
    /// the sats received.
    ///
    /// A token whose proofs are locked in an HTLC is the pending token of a payment: once its
    /// locktime has passed, it is refunded with the wallet's refund key, and the receive is tied
    /// to the Cassis payment that funded it.
    pub async fn receive_token(&self, token: &str) -> Result<(String, u64), String> {
        let parsed = parse_token(token)?;
        let token = bare_token(token).to_owned();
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

/// A token not redeemed yet, as it is shown to be confirmed.
#[derive(Clone, Debug, PartialEq)]
pub struct TokenPreview {
    pub mint_url: String,
    /// How the mint is called in lists: its host alone if the wallet does not know it.
    pub mint_title: String,
    /// Whether the mint is one of the wallet's. Ecash from an unknown mint may be worthless.
    pub known: bool,
    pub amount_sat: u64,
    pub memo: Option<String>,
}

/// A token as written, without the `cashu:` scheme it may come with.
fn bare_token(token: &str) -> &str {
    let token = token.trim();
    token
        .get(..6)
        .filter(|scheme| scheme.eq_ignore_ascii_case("cashu:"))
        .map_or(token, |_| token[6..].trim_start_matches('/'))
}

/// How many proofs a token holds, if it is one.
pub fn token_proofs(token: &str) -> Option<usize> {
    Some(match parse_token(token).ok()? {
        Token::TokenV3(t) => t.token.iter().map(|t| t.proofs.len()).sum(),
        Token::TokenV4(t) => t.token.iter().map(|t| t.proofs.len()).sum(),
    })
}

fn parse_token(token: &str) -> Result<Token, String> {
    Token::from_str(bare_token(token)).map_err(|e| format!("not a cashu token: {e}"))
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
pub(crate) fn waiting(quote: &MintQuote) -> bool {
    quote.state != MintQuoteState::Issued
        && quote.amount_issued == Amount::ZERO
        && (quote.expiry == 0 || quote.expiry >= unix_now())
}

pub(crate) fn is_onchain(quote: &MintQuote) -> bool {
    quote.payment_method == PaymentMethod::Known(KnownMethod::Onchain)
}

/// The sats a quote made into ecash, as the wallet last knew of it.
fn issued(quote: &MintQuote) -> u64 {
    u64::from(match quote.state {
        MintQuoteState::Issued => quote.amount.unwrap_or(quote.amount_issued),
        _ => quote.amount_issued,
    })
}

/// Where a deposit not yet taken is, from its quote and what the chain last showed of it.
pub(crate) fn deposit_status(quote: &MintQuote, record: Option<&DepositRecord>) -> DepositStatus {
    match record.and_then(|r| r.confirmations.map(|c| (r.seen_sat, c))) {
        Some((sats, confirmations)) => DepositStatus::OnChain {
            sats,
            confirmations,
        },
        None if waiting(quote) => DepositStatus::Unpaid,
        None => DepositStatus::Expired,
    }
}

/// A deposit, or where it went.
#[derive(Clone, Debug, PartialEq)]
pub enum DepositLookup {
    /// Not received yet.
    Open(DepositView),
    /// Received: the id of the transaction that took its ecash.
    Received(String),
}

/// A deposit not received yet, for its screen.
#[derive(Clone, Debug, PartialEq)]
pub struct DepositView {
    pub quote_id: String,
    /// The host of the mint.
    pub mint_name: String,
    pub onchain: bool,
    /// The Lightning invoice or the bitcoin address to pay.
    pub request: String,
    /// What the invoice asks for; none for an address.
    pub amount_sat: Option<u64>,
    pub created_at: u64,
    /// Zero if it does not expire.
    pub expiry: u64,
    /// The confirmations the mint waits for before an onchain deposit is ecash, if it says.
    pub confirmations_needed: Option<u32>,
    pub status: DepositStatus,
    /// Why the mint or the chain could not be asked about it just now.
    pub error: Option<String>,
}

/// Where a deposit not received yet is.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum DepositStatus {
    /// Nothing was paid yet.
    Unpaid,
    /// Bitcoin was sent to the address, and the mint waits for it to confirm.
    OnChain {
        sats: u64,
        /// Zero while in the mempool.
        confirmations: u32,
    },
    /// It can no longer be paid, and never was.
    Expired,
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
