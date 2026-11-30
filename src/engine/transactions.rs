use std::{
    collections::{HashMap, HashSet},
    str::FromStr,
};

use cdk::{
    cdk_database::WalletDatabase,
    mint_url::MintUrl,
    nuts::Proof,
    wallet::types::{Transaction, TransactionDirection, TransactionId},
};

use super::{
    Engine,
    mints::host_of,
    proofs::LockedProofView,
    store::{CassisDirection, CassisStatus, CassisTx, CassisTxHash, CopSession, RouteHop},
};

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
    pub at: u64,
    pub status: TxStatus,
}

/// A transaction with everything the wallet knows of it, for its own screen.
#[derive(Clone, Debug, PartialEq)]
pub struct TxDetail {
    pub view: TxView,
    /// The Lightning invoice or bitcoin address it paid or was paid at.
    pub payment_request: Option<String>,
    /// What proves a withdrawal was paid: the preimage of its invoice.
    pub payment_proof: Option<String>,
    /// The merchant or server of a Cassis payment, as it called itself.
    pub peer: Option<String>,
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
        at: t.timestamp,
        status: TxStatus::Done,
    }
}

fn cassis_view(t: &CassisTx) -> TxView {
    let kind = match t.direction {
        CassisDirection::Sent => TxKind::CassisSent,
        CassisDirection::Received => TxKind::CassisReceived,
    };
    let description = match (&t.description, &t.peer) {
        (Some(d), Some(p)) if !d.is_empty() => format!("{p}: {d}"),
        (Some(d), None) if !d.is_empty() => d.clone(),
        (_, Some(p)) => p.clone(),
        _ => "Cassis payment".to_owned(),
    };
    TxView {
        id: t.payment_hash.0.clone(),
        kind,
        mint_name: host_of(&t.mint_url),
        mint_url: t.mint_url.clone(),
        amount_sat: t.amount_sat,
        fee_sat: t.fee_sat,
        description,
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
                .list_transactions(mint_filter, None, None)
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
            views.extend(cassis.iter().map(cassis_view));
            views.sort_by_key(|v| std::cmp::Reverse(v.at));
            Ok(views)
        })
        .await
    }

    /// The transaction `id` of a list, with all there is to know of it.
    pub async fn transaction(&self, id: &str) -> Result<TxDetail, String> {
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
                    view: cassis_view(&t),
                    payment_request: None,
                    payment_proof: None,
                    peer: t.peer,
                    error: t.error.or(t.hop_error),
                    route: t.route,
                    failed_hop: t.failed_hop,
                    expires_at: Some(t.expires_at),
                    cop_session,
                    pending_htlcs,
                    claimed_proofs,
                    cashu,
                });
            }

            let tx_id =
                TransactionId::from_str(&id).map_err(|_| "this transaction is gone".to_owned())?;
            let t = engine
                .0
                .store
                .get_transaction(tx_id)
                .await
                .map_err(|e| e.to_string())?
                .ok_or("this transaction is gone")?;
            Ok(TxDetail {
                view: cdk_view(&t),
                payment_request: t.payment_request.clone(),
                payment_proof: t.payment_proof.clone(),
                peer: None,
                error: None,
                route: Vec::new(),
                failed_hop: None,
                expires_at: None,
                cop_session: None,
                pending_htlcs: Vec::new(),
                claimed_proofs: Vec::new(),
                cashu: Vec::new(),
            })
        })
        .await
    }
}
