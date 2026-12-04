use std::{
    collections::{HashMap, HashSet},
    str::FromStr,
};

use cdk::{
    cdk_database::WalletDatabase,
    mint_url::MintUrl,
    nuts::{Proof, Proofs, State, Token},
    wallet::{
        MintQuote,
        types::{Transaction, TransactionDirection, TransactionId, TransactionStatus},
    },
};

use super::{
    Engine, chain,
    contacts::given,
    mints::{DepositStatus, deposit_status, host_of, is_onchain, waiting},
    proofs::LockedProofView,
    store::{
        CassisDirection, CassisStatus, CassisTx, CassisTxHash, Contact, CopSession, Db,
        DepositRecord, RouteHop, SessionMetadata, TxLabel, TxLabelId, unix_now,
    },
};

/// What the id of the row of a deposit not received yet starts with, before its quote's.
const DEPOSIT_ROW: &str = "deposit:";

/// The id of the row of the deposit not received yet of `quote_id`.
pub fn deposit_row(quote_id: &str) -> String {
    format!("{DEPOSIT_ROW}{quote_id}")
}

/// The quote of the deposit a row of the lists is, if it is one not received yet.
pub fn deposit_quote(id: &str) -> Option<&str> {
    id.strip_prefix(DEPOSIT_ROW)
}

/// The metadata key of the cdk transactions a Cassis payment made, holding its payment hash.
const CASSIS_PAYMENT: &str = "cassis_payment";

/// The metadata key of the cdk receive that claimed a Cassis payment's HTLCs, holding the
/// amounts of the proofs claimed.
const CASSIS_PROOFS: &str = "cassis_proofs";

/// Metadata that ties a cdk transaction to the Cassis payment `payment_hash`: the activity list
/// hides it, and the payment shows it among its details.
pub(crate) fn cassis_metadata(payment_hash: impl ToString) -> HashMap<String, String> {
    HashMap::from([(CASSIS_PAYMENT.to_owned(), payment_hash.to_string())])
}

/// Metadata for the cdk receive that claims the HTLC `proofs` of `payment_hash`. cdk swaps the
/// proofs for new ones, so their amounts are kept here for the payment's details.
pub(crate) fn claim_metadata(
    payment_hash: impl ToString,
    proofs: &[Proof],
) -> HashMap<String, String> {
    let mut metadata = cassis_metadata(payment_hash);
    let amounts: Vec<u64> = proofs.iter().map(|p| u64::from(p.amount)).collect();
    if let Ok(amounts) = serde_json::to_string(&amounts) {
        metadata.insert(CASSIS_PROOFS.to_owned(), amounts);
    }
    metadata
}

/// The amounts of the HTLC proofs a received payment claimed, if it was recorded with them.
fn claimed_proofs(t: &Transaction) -> Vec<u64> {
    t.metadata
        .get(CASSIS_PROOFS)
        .and_then(|amounts| serde_json::from_str(amounts).ok())
        .unwrap_or_default()
}

/// What kind of money movement a transaction was.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum TxKind {
    /// Lightning in, minted as ecash.
    Deposit,
    /// Ecash melted into a Lightning payment.
    Withdraw,
    TokenSent,
    TokenReceived,
    CassisSent,
    CassisReceived,
}

impl TxKind {
    pub fn label(self) -> &'static str {
        match self {
            TxKind::Deposit => "Deposit",
            TxKind::Withdraw => "Withdraw",
            TxKind::TokenSent => "Token sent",
            TxKind::TokenReceived => "Token received",
            TxKind::CassisSent => "Cassis sent",
            TxKind::CassisReceived => "Cassis received",
        }
    }

    pub fn incoming(self) -> bool {
        matches!(
            self,
            TxKind::Deposit | TxKind::TokenReceived | TxKind::CassisReceived
        )
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum TxStatus {
    Pending,
    /// A Cassis payment that reported an error after locking its proofs: the payee can still
    /// claim them until they are refunded.
    LikelyFailed,
    Done,
    Failed,
}

impl TxStatus {
    pub fn label(self) -> &'static str {
        match self {
            TxStatus::Pending => "Pending",
            TxStatus::LikelyFailed => "Likely failed",
            TxStatus::Done => "Done",
            TxStatus::Failed => "Failed",
        }
    }
}

/// A transaction, as the lists show it.
#[derive(Clone, Debug, PartialEq)]
pub struct TxView {
    pub id: String,
    pub kind: TxKind,
    pub mint_url: String,
    /// The host of the mint.
    pub mint_name: String,
    pub amount_sat: u64,
    pub fee_sat: u64,
    pub description: String,
    /// The user's own label for it.
    pub label: Option<String>,
    /// The note the payer left with an incoming payment, on the portal's page.
    pub note: Option<String>,
    /// Who a Cassis payment was with, see [`Peers`].
    pub peer: Option<String>,
    /// Their icon, when the COP session it was made in has one to show.
    pub icon: Option<String>,
    pub at: u64,
    pub status: TxStatus,
}

impl TxView {
    /// What it is called in lists: the user's label, else its description.
    pub fn title(&self) -> &str {
        self.label.as_deref().unwrap_or(&self.description)
    }

    /// Whether a search for `query` finds it: each of its words in any of what it shows or keeps,
    /// ignoring case.
    pub fn matches(&self, query: &str) -> bool {
        let amount = crate::fmt::sats(self.amount_sat);
        let fields = [
            Some(self.description.as_str()),
            self.label.as_deref(),
            self.note.as_deref(),
            self.peer.as_deref(),
            Some(&self.mint_name),
            Some(&self.mint_url),
            Some(self.kind.label()),
            Some(self.status.label()),
            Some(&amount),
            Some(&self.id),
        ]
        .into_iter()
        .flatten()
        .map(str::to_owned)
        .chain([
            self.amount_sat.to_string(),
            self.fee_sat.to_string(),
            crate::fmt::relative_and_when(self.at),
        ])
        .map(|field| field.to_lowercase())
        .collect::<Vec<_>>();
        query
            .to_lowercase()
            .split_whitespace()
            .all(|word| fields.iter().any(|field| field.contains(word)))
    }
}

/// Who the Cassis payments were with: the name the user gave the contact of the COP session a
/// payment was made in, else what the session's server said of itself, else the peer the payment
/// noted. The icon is the session's, unless the user hid the contact's.
struct Peers {
    sessions: HashMap<String, CopSession>,
    metadata: HashMap<String, SessionMetadata>,
    contacts: HashMap<String, Contact>,
}

impl Peers {
    fn load(db: &Db) -> Result<Self, String> {
        let e = |e: orangedb::Error| e.to_string();
        Ok(Self {
            sessions: (db.cop_sessions().all().map_err(e)?.into_iter())
                .map(|s| (s.id.0.clone(), s))
                .collect(),
            metadata: (db.session_metadatas().all().map_err(e)?.into_iter())
                .map(|m| (m.session.0.clone(), m))
                .collect(),
            contacts: (db.contacts().all().map_err(e)?.into_iter())
                .map(|c| (c.uri.0.clone(), c))
                .collect(),
        })
    }

    /// The name and icon of who `t` was with.
    fn of(&self, t: &CassisTx) -> (Option<String>, Option<String>) {
        let session = t
            .cop_session
            .as_ref()
            .and_then(|id| self.sessions.get(&id.0));
        let metadata = session.and_then(|s| self.metadata.get(&s.id.0));
        let contact = session.and_then(|s| self.contacts.get(&s.uri));
        let name = contact
            .and_then(|c| given(&c.own_name))
            .or_else(|| metadata.and_then(|m| given(&m.name)))
            .or_else(|| session.and_then(|s| given(&s.name)))
            .or_else(|| given(&t.peer));
        let icon = match contact {
            Some(c) if c.hide_icon => None,
            _ => metadata
                .and_then(|m| given(&m.icon))
                .or_else(|| contact.and_then(|c| given(&c.icon))),
        };
        (name, icon)
    }
}

/// The user's labels, by transaction.
fn labels(db: &Db) -> Result<HashMap<String, String>, String> {
    Ok(db
        .tx_labels()
        .all()
        .map_err(|e| e.to_string())?
        .into_iter()
        .map(|l| (l.tx.0, l.label))
        .collect())
}

/// The notes payers left, by payment hash.
fn notes(db: &Db) -> Result<HashMap<String, String>, String> {
    Ok(db
        .payment_notes()
        .all()
        .map_err(|e| e.to_string())?
        .into_iter()
        .map(|n| (n.payment_hash.0, n.note))
        .collect())
}

/// A sent token found claimed while no screen was asking about it.
#[derive(Clone, Debug, PartialEq)]
pub struct ClaimedToken {
    /// The id of its transaction.
    pub id: String,
    pub amount_sat: u64,
    /// The host of its mint.
    pub mint_name: String,
}

/// How long to wait before asking the mint again whether a token sent `age` seconds ago was
/// claimed: 10 s at first, growing as a power of the age so that it is 2 h at a day old and a
/// day at a month old, where it stays. About 44 asks in the first day, most in the first hour,
/// when a token is most likely claimed.
fn token_check_interval(age: u64) -> u64 {
    const FIRST: f64 = 10.;
    const LONGEST: f64 = 24. * 3600.;
    // 10 s · (age / 10 s)^K is 2 h at 24 h.
    let k = (2. * 3600. / FIRST).ln() / (24. * 3600. / FIRST).ln();
    (FIRST * (age as f64 / FIRST).max(1.).powf(k)).min(LONGEST) as u64
}

/// A token sent and not claimed yet.
#[derive(Clone, Debug, PartialEq)]
pub struct SentToken {
    /// The whole token, to be given again.
    pub token: String,
    /// Whether it can be taken back into the wallet. Tokens sent before cdk kept sends as
    /// sagas cannot, but can still be redeemed as any other token.
    pub reclaimable: bool,
}

/// A transaction with everything the wallet knows of it, for its own screen.
#[derive(Clone, Debug, PartialEq)]
pub struct TxDetail {
    pub view: TxView,
    /// Whether it moved bitcoin on chain.
    pub onchain: bool,
    /// The Lightning invoice or bitcoin address it paid or was paid at.
    pub payment_request: Option<String>,
    /// What proves a withdrawal was paid: the preimage of its invoice.
    pub payment_proof: Option<String>,
    pub error: Option<String>,
    /// The hops a Cassis payment was sent over, and the one it failed at.
    pub route: Vec<RouteHop>,
    pub failed_hop: Option<u32>,
    /// When an invoice stops being payable, for Cassis payments.
    pub expires_at: Option<u64>,
    /// The COP session the payment was made in.
    pub cop_session: Option<CopSession>,
    /// The HTLC proofs the payment locked that are still waiting to be claimed or refunded.
    pub pending_htlcs: Vec<LockedProofView>,
    /// The amounts of the HTLC proofs a received payment claimed, biggest first. cdk swaps them
    /// for new proofs on receipt, so only their amounts are kept.
    pub claimed_proofs: Vec<u64>,
    /// A token sent that the mint says is not claimed yet.
    pub sent_token: Option<SentToken>,
    /// The ecash a Cassis payment moved in the cdk wallet, oldest first: the tokens it locked,
    /// claimed or took back by refund.
    pub cashu: Vec<TxView>,
}

fn cdk_view(t: &Transaction) -> TxView {
    let incoming = t.direction == TransactionDirection::Incoming;
    let lightning = t.quote_id.is_some();
    let onchain = t.payment_method.as_ref().is_some_and(|m| m.is_onchain());
    let (kind, fallback) = match (incoming, lightning) {
        (true, true) if onchain => (TxKind::Deposit, "Onchain deposit"),
        (false, true) if onchain => (TxKind::Withdraw, "Onchain payment"),
        (true, true) => (TxKind::Deposit, "Lightning deposit"),
        (false, true) => (TxKind::Withdraw, "Lightning payment"),
        (true, false) => (TxKind::TokenReceived, "Cashu token"),
        (false, false) => (TxKind::TokenSent, "Cashu token"),
    };
    let url = t.mint_url.to_string();
    TxView {
        id: t.id().to_string(),
        kind,
        mint_name: host_of(&url),
        mint_url: url,
        amount_sat: u64::from(t.amount),
        fee_sat: u64::from(t.fee),
        description: t
            .memo
            .clone()
            .filter(|m| !m.is_empty())
            .unwrap_or_else(|| fallback.to_owned()),
        label: None,
        note: None,
        peer: None,
        icon: None,
        at: t.timestamp,
        status: match t.status {
            TransactionStatus::Pending => TxStatus::Pending,
            TransactionStatus::Completed => TxStatus::Done,
            TransactionStatus::Failed => TxStatus::Failed,
        },
    }
}

/// A deposit not received yet, as a pending row of the lists.
fn deposit_view(quote: &MintQuote, record: Option<&DepositRecord>) -> TxView {
    let url = quote.mint_url.to_string();
    let url = url.trim_end_matches('/');
    let onchain = is_onchain(quote);
    let description = match (onchain, deposit_status(quote, record)) {
        (false, _) => "Lightning deposit".to_owned(),
        (true, DepositStatus::OnChain { confirmations, .. }) => match confirmations {
            0 => "Onchain deposit · in the mempool".to_owned(),
            1 => "Onchain deposit · 1 confirmation".to_owned(),
            n => format!("Onchain deposit · {n} confirmations"),
        },
        (true, _) => "Onchain deposit".to_owned(),
    };
    TxView {
        id: deposit_row(&quote.id),
        kind: TxKind::Deposit,
        mint_name: host_of(url),
        mint_url: url.to_owned(),
        amount_sat: match onchain {
            true => record.map_or(0, |r| r.seen_sat),
            false => quote.amount.map_or(0, u64::from),
        },
        fee_sat: 0,
        description,
        label: None,
        note: None,
        peer: None,
        icon: None,
        at: record.map_or(quote.updated_at, |r| r.created_at),
        status: TxStatus::Pending,
    }
}

fn cassis_view(t: &CassisTx, peers: &Peers) -> TxView {
    let kind = match t.direction {
        CassisDirection::Sent => TxKind::CassisSent,
        CassisDirection::Received => TxKind::CassisReceived,
    };
    let (peer, icon) = peers.of(t);
    let description = given(&t.description)
        .or_else(|| peer.clone())
        .unwrap_or_else(|| "Cassis payment".to_owned());
    TxView {
        id: t.payment_hash.0.clone(),
        kind,
        mint_name: host_of(&t.mint_url),
        mint_url: t.mint_url.clone(),
        amount_sat: t.amount_sat,
        fee_sat: t.fee_sat,
        description,
        label: None,
        note: None,
        peer,
        icon,
        at: t.at,
        status: match t.status {
            CassisStatus::Pending if t.error.is_some() => TxStatus::LikelyFailed,
            CassisStatus::Pending => TxStatus::Pending,
            CassisStatus::Done => TxStatus::Done,
            CassisStatus::Failed => TxStatus::Failed,
        },
    }
}

impl Engine {
    /// Every transaction, newest first; only those of `mint` if given.
    pub async fn transactions(&self, mint: Option<&str>) -> Result<Vec<TxView>, String> {
        let (engine, mint) = (self.clone(), mint.map(str::to_owned));
        self.run(async move {
            let mint_filter = mint
                .as_deref()
                .map(MintUrl::from_str)
                .transpose()
                .map_err(|e| e.to_string())?;

            let cassis = match &mint {
                Some(url) => engine
                    .0
                    .db
                    .cassis_txes()
                    .range_by_mint_at((url.clone(), 0)..=(url.clone(), u64::MAX)),
                None => engine.0.db.cassis_txes().all(),
            }
            .map_err(|e| e.to_string())?;
            // Only the ecash of a payment that is still in the history is hidden: one left
            // without its payment would otherwise show nowhere.
            let hashes: HashSet<&str> = cassis.iter().map(|t| t.payment_hash.0.as_str()).collect();
            let mut views: Vec<TxView> = engine
                .0
                .store
                .list_transactions(mint_filter.clone(), None, None)
                .await
                .map_err(|e| e.to_string())?
                .iter()
                // Shown inside the Cassis payment they were made for.
                .filter(|t| {
                    !t.metadata
                        .get(CASSIS_PAYMENT)
                        .is_some_and(|hash| hashes.contains(hash.as_str()))
                })
                .map(cdk_view)
                .collect();
            let peers = Peers::load(&engine.0.db)?;
            views.extend(cassis.iter().map(|t| cassis_view(t, &peers)));
            // The deposits not received yet: their quotes are all the wallet has of them.
            let quotes = WalletDatabase::get_mint_quotes(&engine.0.store)
                .await
                .map_err(|e| e.to_string())?;
            views.extend(
                quotes
                    .iter()
                    .filter(|q| {
                        waiting(q) && mint_filter.as_ref().is_none_or(|url| &q.mint_url == url)
                    })
                    .map(|q| deposit_view(q, engine.deposit_record(&q.id).as_ref())),
            );
            let (labels, notes) = (labels(&engine.0.db)?, notes(&engine.0.db)?);
            for view in &mut views {
                view.label = labels.get(&view.id).cloned();
                view.note = notes.get(&view.id).cloned();
            }
            views.sort_by_key(|v| std::cmp::Reverse(v.at));
            Ok(views)
        })
        .await
    }

    /// The transaction `id` of a list, with all there is to know of it.
    pub async fn transaction(&self, id: &str) -> Result<TxDetail, String> {
        let mut detail = self.transaction_found(id).await?;
        detail.view.label = labels(&self.0.db)?.remove(id);
        detail.view.note = notes(&self.0.db)?.remove(id);
        Ok(detail)
    }

    /// Give a transaction the user's own `label`, or take it away with `None`.
    pub fn set_label(&self, id: &str, label: Option<String>) -> Result<(), String> {
        let key = TxLabelId(id.to_owned());
        let labels = self.0.db.tx_labels();
        match label.map(|l| l.trim().to_owned()).filter(|l| !l.is_empty()) {
            Some(label) => labels.upsert(&TxLabel { tx: key, label }).map(|_| ()),
            None => labels.delete(key).map(|_| ()),
        }
        .map_err(|e| e.to_string())
    }

    async fn transaction_found(&self, id: &str) -> Result<TxDetail, String> {
        let (engine, id) = (self.clone(), id.to_owned());
        self.run(async move {
            if let Some(t) = engine
                .0
                .db
                .cassis_txes()
                .get(CassisTxHash(id.clone()))
                .map_err(|e| e.to_string())?
            {
                let cop_session = match &t.cop_session {
                    Some(session) => engine
                        .0
                        .db
                        .cop_sessions()
                        .get(session.clone())
                        .map_err(|e| e.to_string())?,
                    None => None,
                };
                let pending_htlcs = match t.direction {
                    CassisDirection::Sent => engine.locked_proofs(|_, hash| hash == id)?,
                    CassisDirection::Received => Vec::new(),
                };
                let related: Vec<Transaction> = engine
                    .0
                    .store
                    .list_transactions(MintUrl::from_str(&t.mint_url).ok(), None, None)
                    .await
                    .map_err(|e| e.to_string())?
                    .into_iter()
                    .filter(|c| c.metadata.get(CASSIS_PAYMENT) == Some(&id))
                    .collect();
                let mut claimed_proofs = match t.direction {
                    CassisDirection::Received => related
                        .iter()
                        .filter(|c| c.direction == TransactionDirection::Incoming)
                        .flat_map(claimed_proofs)
                        .collect(),
                    CassisDirection::Sent => Vec::new(),
                };
                claimed_proofs.sort_unstable_by(|a, b| b.cmp(a));
                let mut cashu: Vec<TxView> = related.iter().map(cdk_view).collect();
                cashu.sort_by_key(|v| v.at);
                return Ok(TxDetail {
                    onchain: false,
                    view: cassis_view(&t, &Peers::load(&engine.0.db)?),
                    payment_request: None,
                    payment_proof: None,
                    error: t.error.or(t.hop_error),
                    route: t.route,
                    failed_hop: t.failed_hop,
                    expires_at: Some(t.expires_at),
                    cop_session,
                    pending_htlcs,
                    claimed_proofs,
                    sent_token: None,
                    cashu,
                });
            }

            let tx_id =
                TransactionId::from_str(&id).map_err(|_| "this transaction is gone".to_owned())?;
            let get = || async {
                engine
                    .0
                    .store
                    .get_transaction(tx_id)
                    .await
                    .map_err(|e| e.to_string())?
                    .ok_or_else(|| "this transaction is gone".to_owned())
            };
            let mut t = get().await?;
            // A withdrawal under way: the mint is asked whether it went through.
            if let (TransactionStatus::Pending, TransactionDirection::Outgoing, Some(quote)) =
                (t.status, t.direction, &t.quote_id)
            {
                let url = t.mint_url.to_string();
                match engine.wallet(url.trim_end_matches('/')) {
                    Ok(wallet) => match wallet.check_melt_quote_status(quote).await {
                        Ok(_) => t = get().await?,
                        Err(error) => tracing::warn!("checking withdrawal {quote}: {error}"),
                    },
                    Err(error) => tracing::warn!("checking withdrawal {quote}: {error}"),
                }
            }
            let sent_token = match cdk_view(&t).kind {
                TxKind::TokenSent => engine.check_sent_token(&mut t).await,
                _ => None,
            };
            Ok(TxDetail {
                onchain: t.payment_method.as_ref().is_some_and(|m| m.is_onchain()),
                view: cdk_view(&t),
                payment_request: t.payment_request.clone(),
                payment_proof: t.payment_proof.clone(),
                error: None,
                route: Vec::new(),
                failed_hop: None,
                expires_at: None,
                cop_session: None,
                pending_htlcs: Vec::new(),
                claimed_proofs: Vec::new(),
                sent_token,
                cashu: Vec::new(),
            })
        })
        .await
    }

    /// The sent tokens found claimed by [`Engine::check_sent_tokens`], as they are.
    pub fn claimed_tokens(&self) -> async_channel::Receiver<ClaimedToken> {
        self.0.claimed.1.clone()
    }

    /// Asks the mints whether the sent tokens not claimed yet were, each when it is due, see
    /// [`token_check_interval`]. When it was last asked is only kept while the app runs: once
    /// opened again, each is asked about straight away.
    pub(super) async fn check_sent_tokens(&self) {
        let sent = match self
            .0
            .store
            .list_transactions(None, Some(TransactionDirection::Outgoing), None)
            .await
        {
            Ok(sent) => sent,
            Err(e) => {
                tracing::warn!("listing sent tokens: {e}");
                return;
            }
        };
        let now = unix_now();
        for mut t in sent {
            if t.status != TransactionStatus::Pending || cdk_view(&t).kind != TxKind::TokenSent {
                continue;
            }
            let id = t.id().to_string();
            let due = match self.0.token_checks().get(&id) {
                Some(&last) => now >= last + token_check_interval(last.saturating_sub(t.timestamp)),
                None => now >= t.timestamp + token_check_interval(0),
            };
            if !due {
                continue;
            }
            self.0.token_checks().insert(id.clone(), now);
            let view = cdk_view(&t);
            self.check_sent_token(&mut t).await;
            if t.status == TransactionStatus::Completed {
                self.0.token_checks().remove(&id);
                self.changed();
                let _ = self.0.claimed.0.try_send(ClaimedToken {
                    id,
                    amount_sat: view.amount_sat,
                    mint_name: view.mint_name,
                });
            }
        }
    }

    /// Asks the mint whether the token `t` sent was claimed, while it may not be: once it is,
    /// that is saved, and the mint is never asked again. Returns the token while it is not
    /// claimed, if its proofs are still known.
    async fn check_sent_token(&self, t: &mut Transaction) -> Option<SentToken> {
        if t.status != TransactionStatus::Pending {
            return None;
        }
        let url = t.mint_url.to_string();
        let wallet = self
            .wallet(url.trim_end_matches('/'))
            .inspect_err(|e| tracing::warn!("checking sent token {}: {e}", t.id()))
            .ok()?;
        let proofs: Proofs = self
            .0
            .store
            .get_proofs_by_ys(t.ys.clone())
            .await
            .inspect_err(|e| tracing::warn!("sent token {}: {e}", t.id()))
            .ok()?
            .into_iter()
            .map(|p| p.proof)
            .collect();
        let claimed = match t.saga_id {
            Some(saga) => wallet.check_send_status(saga).await,
            // The mint forgets nothing: proofs gone from the wallet were found spent before.
            None if proofs.is_empty() => Ok(true),
            None => wallet
                .check_proofs_spent(proofs.clone())
                .await
                .map(|states| states.iter().all(|s| s.state == State::Spent)),
        };
        match claimed {
            Ok(true) => {
                t.status = TransactionStatus::Completed;
                if let Err(e) = self.0.store.add_transaction(t.clone()).await {
                    tracing::warn!("saving sent token {} as claimed: {e}", t.id());
                }
                return None;
            }
            Ok(false) => {}
            // Shown as the wallet last knew of it, and asked again next time.
            Err(e) => tracing::warn!("checking sent token {}: {e}", t.id()),
        }
        if proofs.is_empty() {
            return None;
        }
        let token = Token::new(t.mint_url.clone(), proofs, t.memo.clone(), t.unit.clone());
        Some(SentToken {
            token: token.to_string(),
            reclaimable: t.saga_id.is_some(),
        })
    }

    /// Takes back the token sent in transaction `id`, not claimed yet: its proofs are swapped
    /// at its mint for new ones of the wallet's. Returns the sats taken back, less the mint's fee.
    pub async fn reclaim_token(&self, id: &str) -> Result<u64, String> {
        let (engine, id) = (self.clone(), id.to_owned());
        self.run(async move {
            let tx_id =
                TransactionId::from_str(&id).map_err(|_| "this transaction is gone".to_owned())?;
            let t = engine
                .0
                .store
                .get_transaction(tx_id)
                .await
                .map_err(|e| e.to_string())?
                .ok_or_else(|| "this transaction is gone".to_owned())?;
            let saga = t
                .saga_id
                .ok_or_else(|| "this token can only be redeemed as any other".to_owned())?;
            let url = t.mint_url.to_string();
            let taken = engine
                .wallet(url.trim_end_matches('/'))?
                .revoke_send(saga)
                .await
                .map_err(|e| e.to_string())?;
            Ok(u64::from(taken))
        })
        .await
    }

    /// The confirmations of the bitcoin transaction an onchain withdrawal broadcast: zero in
    /// the mempool, none if the chain does not show it (yet).
    pub async fn confirmations(&self, id: &str) -> Result<Option<u32>, String> {
        let (engine, id) = (self.clone(), id.to_owned());
        self.run(async move {
            let id = TransactionId::from_str(&id).map_err(|e| e.to_string())?;
            let t = engine
                .0
                .store
                .get_transaction(id)
                .await
                .map_err(|e| e.to_string())?
                .ok_or("this transaction is gone")?;
            // The payment proof of an onchain withdrawal is its outpoint, `txid:vout`.
            let (Some(address), Some(outpoint)) = (&t.payment_request, &t.payment_proof) else {
                return Ok(None);
            };
            let txid = outpoint.split(':').next().unwrap_or(outpoint);
            chain::transaction(address, txid).await
        })
        .await
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::engine::store::{CopSessionId, SessionMetadataId};

    const URI: &str = "cop://5f1c9d0a5f1c9d0a5f1c9d0a5f1c9d0a5f1c9d0a5f1c9d0a5f1c9d0a2e1f0a9b";

    fn paid(session: Option<&str>, peer: Option<&str>) -> CassisTx {
        CassisTx {
            peer: peer.map(str::to_owned),
            cop_session: session.map(|s| CopSessionId(s.to_owned())),
            ..CassisTx::pending(
                "ab".into(),
                "https://mint.example".into(),
                CassisDirection::Sent,
                21,
                0,
            )
        }
    }

    fn peers(contact: Option<Contact>) -> Peers {
        let session = CopSession {
            id: CopSessionId("s".into()),
            uri: URI.into(),
            name: Some("Old name".into()),
            last_opened: 0,
        };
        let metadata = SessionMetadata {
            session: SessionMetadataId("s".into()),
            name: Some("Luigi's".into()),
            description: None,
            icon: Some("https://luigi.example/icon.png".into()),
        };
        Peers {
            sessions: HashMap::from([("s".to_owned(), session)]),
            metadata: HashMap::from([("s".to_owned(), metadata)]),
            contacts: contact.map(|c| (c.uri.0.clone(), c)).into_iter().collect(),
        }
    }

    #[test]
    fn sent_tokens_are_asked_about_less_and_less() {
        assert_eq!(token_check_interval(0), 10);
        assert_eq!(token_check_interval(10), 10);
        assert!((7150..=7250).contains(&token_check_interval(24 * 3600)));
        assert_eq!(token_check_interval(60 * 24 * 3600), 24 * 3600);
        // Asked about some 44 times in the first day.
        let (mut age, mut asks) = (10, 0);
        while age <= 24 * 3600 {
            asks += 1;
            age += token_check_interval(age);
        }
        assert!((40..=48).contains(&asks), "{asks}");
    }

    #[test]
    fn a_search_finds_each_word_in_any_field() {
        let tx = TxView {
            id: "cassis:ab".into(),
            kind: TxKind::CassisSent,
            mint_url: "https://mint.example".into(),
            mint_name: "mint.example".into(),
            amount_sat: 1500,
            fee_sat: 2,
            description: "Two slices".into(),
            label: Some("Lunch".into()),
            note: Some("Extra cheese".into()),
            peer: Some("Luigi's".into()),
            icon: None,
            at: 0,
            status: TxStatus::Pending,
        };
        assert!(tx.matches(""));
        assert!(tx.matches("luigi lunch"));
        assert!(tx.matches("cheese"));
        assert!(tx.matches("SLICES mint.example"));
        assert!(tx.matches("1,500"));
        assert!(tx.matches("cassis sent pending"));
        assert!(tx.matches("1970"));
        assert!(!tx.matches("luigi coffee"));
    }

    #[test]
    fn a_payment_is_with_its_contact_then_its_session_then_its_peer() {
        let icon = Some("https://luigi.example/icon.png".to_owned());
        assert_eq!(
            peers(None).of(&paid(Some("s"), Some("Noted"))),
            (Some("Luigi's".into()), icon.clone())
        );
        let mut contact = Contact::new(&freya_cop::CopUri::parse(URI).unwrap());
        contact.own_name = Some("Pizza".into());
        assert_eq!(
            peers(Some(contact.clone())).of(&paid(Some("s"), None)),
            (Some("Pizza".into()), icon)
        );
        contact.hide_icon = true;
        assert_eq!(
            peers(Some(contact)).of(&paid(Some("s"), None)),
            (Some("Pizza".into()), None)
        );
        assert_eq!(
            peers(None).of(&paid(None, Some("Noted"))),
            (Some("Noted".into()), None)
        );
    }
}
