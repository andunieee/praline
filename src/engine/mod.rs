//! Everything the wallet does, without a UI: the mints and their cdk wallets, the Cassis node
//! that pays and receives invoices on their networks, and the database under both.
//!
//! The UI calls [`Engine`] methods from its own executor; the work runs on the engine's tokio
//! runtime (cdk, iroh and reqwest need one) through [`Engine::run`].

mod backup;
mod cassis;
mod chain;
mod contacts;
mod gateway;
mod hops;
mod htlc;
mod invoice;
mod mints;
mod offline;
mod portal;
mod price;
mod proofs;
mod request;
pub mod store;
mod suggestions;
mod transactions;
mod upgrade;

use std::{
    collections::{HashMap, HashSet},
    future::Future,
    path::{Path, PathBuf},
    sync::{Arc, Mutex, MutexGuard},
};

use cassis_node::{Node, NodeConfig};
use cassis_wallet::Home;
use cdk::wallet::Wallet;
use store::{CdkStore, Db};

pub use backup::{RestoreReport, wallet_exists, write_recovery_phrase};
pub use cassis::{DEFAULT_RELAYS, PaymentNotes, PaymentOffer, RouteChoice, normalize_relay};
pub use gateway::{Asked, GatewayAccount, Providers, link as gateway_link};
pub use hops::MintHop;
pub use mints::{
    AddingStep, DepositLookup, DepositStatus, DepositView, MintPreview, MintSummary, OnchainOption,
    TokenPreview, Withdrawal, token_proofs,
};
pub use offline::{SUGGESTED_GATEWAY, SUGGESTED_PREIMAGE_SERVER};
pub use portal::{Amount, ReceiveLink};
pub use price::{Currency, sats_at};
pub use proofs::{LockedProofView, ProofView};
pub use request::{AcceptedMint, CashuRequest, RequestOptions, payment_request};
pub use suggestions::MintSuggestion;
pub use transactions::{
    ClaimedToken, SentToken, TxDetail, TxKind, TxStatus, TxView, deposit_quote, deposit_row,
};

/// Whether this is the build for test money, the one without `--features real-money`: it takes
/// the mints of testnets, signet, regtest and fake backends, and refuses those of real sats. The
/// build for real money does the opposite.
pub const TEST_MONEY: bool = !cfg!(feature = "real-money");

/// A handle to the wallet. Cheap to clone.
#[derive(Clone)]
pub struct Engine(Arc<Inner>);

struct Inner {
    /// Not dropped in place: a runtime cannot be dropped from inside an async context.
    runtime: std::mem::ManuallyDrop<tokio::runtime::Runtime>,
    dir: PathBuf,
    db: Arc<Db>,
    store: CdkStore,
    seed: [u8; 64],
    home: Mutex<Home>,
    node: Node,
    /// The cdk wallet of each mint, by URL.
    wallets: Mutex<HashMap<String, Arc<Wallet>>>,
    /// The mints that pay and are paid with Cassis, by URL.
    cassis_mints: Mutex<HashSet<String>>,
    /// Held while a deposit is asked about, by quote, so that it is minted once.
    deposit_locks: Mutex<HashMap<String, Arc<tokio::sync::Mutex<()>>>>,
    /// The endpoint of the payment portal, once bound, see [`portal`].
    portal: tokio::sync::OnceCell<iroh::Endpoint>,
    /// The invoices the portal issued for each link of the receive screen, by its request.
    link_invoices: Mutex<HashMap<String, Vec<portal::LinkInvoice>>>,
    offline: offline::Offline,
    /// Told when the wallet changed on its own, see [`Engine::changes`].
    changes: (async_channel::Sender<()>, async_channel::Receiver<()>),
    /// When each sent token not claimed yet was last asked about, by transaction, see
    /// [`Engine::check_sent_tokens`].
    token_checks: Mutex<HashMap<String, u64>>,
    /// Keeps the backups of the mints in order, see [`backup`].
    backups: backup::Backups,
    /// Told of each sent token found claimed, see [`Engine::claimed_tokens`].
    claimed: (
        async_channel::Sender<ClaimedToken>,
        async_channel::Receiver<ClaimedToken>,
    ),
}

impl Inner {
    fn cassis_mints(&self) -> MutexGuard<'_, HashSet<String>> {
        self.cassis_mints.lock().unwrap_or_else(|e| e.into_inner())
    }

    fn deposit_locks(&self) -> MutexGuard<'_, HashMap<String, Arc<tokio::sync::Mutex<()>>>> {
        self.deposit_locks.lock().unwrap_or_else(|e| e.into_inner())
    }

    fn link_invoices(&self) -> MutexGuard<'_, HashMap<String, Vec<portal::LinkInvoice>>> {
        self.link_invoices.lock().unwrap_or_else(|e| e.into_inner())
    }

    fn token_checks(&self) -> MutexGuard<'_, HashMap<String, u64>> {
        self.token_checks.lock().unwrap_or_else(|e| e.into_inner())
    }
}

impl Drop for Inner {
    fn drop(&mut self) {
        // SAFETY: taken once, here, and the field is never used again.
        unsafe { std::mem::ManuallyDrop::take(&mut self.runtime) }.shutdown_background();
    }
}

impl PartialEq for Engine {
    fn eq(&self, other: &Self) -> bool {
        Arc::ptr_eq(&self.0, &other.0)
    }
}

impl Engine {
    /// Open the wallet in `dir`, creating it (with a new recovery phrase) on first use.
    pub fn start(dir: &Path) -> Result<Self, String> {
        crate::install_crypto_provider();
        std::fs::create_dir_all(dir).map_err(|e| format!("create {}: {e}", dir.display()))?;
        let runtime = tokio::runtime::Builder::new_multi_thread()
            .enable_all()
            .worker_threads(2)
            .thread_name("praline")
            .build()
            .map_err(|e| format!("start the runtime: {e}"))?;

        let db = store::open(&dir.join("praline.redb"))?;
        let cassis_dir = dir.join("cassis");
        upgrade::prepare(&cassis_dir)?;
        let home = Home::open(Some(cassis_dir.clone()))?;
        upgrade::finish(&cassis_dir, &home.db)?;
        let seed = bip39::Mnemonic::parse(&home.config.mnemonic)
            .map_err(|e| format!("recovery phrase: {e}"))?
            .to_seed("");
        let node = runtime.block_on(Node::start(
            NodeConfig {
                keys: home.keys.clone(),
                db: home.db.clone(),
                span: tracing::info_span!("praline"),
                serve: true,
                settle_interval: cassis_node::DEFAULT_SETTLE_INTERVAL,
            },
            Vec::new(),
        ))?;

        let engine = Self(Arc::new(Inner {
            runtime: std::mem::ManuallyDrop::new(runtime),
            dir: dir.to_path_buf(),
            store: CdkStore::new(db.clone()),
            db,
            seed,
            home: Mutex::new(home),
            node,
            wallets: Mutex::default(),
            cassis_mints: Mutex::default(),
            deposit_locks: Mutex::default(),
            portal: tokio::sync::OnceCell::new(),
            link_invoices: Mutex::default(),
            offline: offline::Offline::default(),
            // One is enough: what changed is read again whole.
            changes: async_channel::bounded(1),
            token_checks: Mutex::default(),
            backups: backup::Backups::default(),
            claimed: async_channel::bounded(16),
        }));
        engine
            .0
            .node
            .set_preimage_releaser(invoice::releaser(&engine.0));
        engine.run_blocking(engine.clone().reopen_networks());
        engine.0.runtime.spawn(engine.clone().open_portal());
        engine.0.runtime.spawn(engine.clone().offline_upkeep());
        engine.spawn_upkeep();
        engine.back_up_mints_if_due();
        Ok(engine)
    }

    pub fn db(&self) -> &Arc<Db> {
        &self.0.db
    }

    pub fn data_dir(&self) -> &Path {
        &self.0.dir
    }

    /// The twelve words that recover the wallet's keys.
    pub fn recovery_phrase(&self) -> String {
        self.0
            .home
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .config
            .mnemonic
            .clone()
    }

    /// The endpoint order flows to `server` (an iroh id) go out from: the one the node talks to
    /// it from, with the key it derives for that server.
    pub fn peer_endpoint(&self, server: &str) -> freya_cop::EndpointFuture {
        let node = self.0.node.clone();
        let server = server.to_string();
        Box::pin(async move {
            let peer = server
                .parse::<iroh::PublicKey>()
                .map_err(|e| format!("endpoint id: {e}"))?;
            Ok(node.peer_endpoint(&peer).await?.endpoint().clone())
        })
    }

    /// The runtime, for what needs one of its own (the order flows).
    pub fn handle(&self) -> tokio::runtime::Handle {
        self.0.runtime.handle().clone()
    }

    /// Run `future` on the engine's runtime. The returned future can be awaited from any
    /// executor, and the work goes on if it is dropped.
    pub async fn run<T: Send + 'static>(
        &self,
        future: impl Future<Output = Result<T, String>> + Send + 'static,
    ) -> Result<T, String> {
        self.0
            .runtime
            .spawn(future)
            .await
            .map_err(|e| format!("the task failed: {e}"))?
    }

    fn run_blocking<T>(&self, future: impl Future<Output = T>) -> T {
        self.0.runtime.block_on(future)
    }

    /// A message each time the wallet changes on its own, as when a deposit is paid with no
    /// screen waiting on it: what is shown should be read again.
    pub fn changes(&self) -> async_channel::Receiver<()> {
        self.0.changes.1.clone()
    }

    fn changed(&self) {
        let _ = self.0.changes.0.try_send(());
    }

    /// Housekeeping that goes on while the app is open: Cassis payments settling, sent tokens
    /// being claimed, paid deposits being claimed, withdrawals under way settling.
    fn spawn_upkeep(&self) {
        let engine = self.clone();
        self.0.runtime.spawn(async move {
            loop {
                engine.upkeep().await;
                tokio::time::sleep(std::time::Duration::from_secs(5)).await;
            }
        });
        let engine = self.clone();
        self.0.runtime.spawn(async move {
            engine.discard_failed_receives().await;
            engine.sweep_deposits(true).await;
            engine.forget_lapsed_withdrawals().await;
            engine.finalize_withdrawals().await;
            loop {
                tokio::time::sleep(std::time::Duration::from_secs(60)).await;
                engine.sweep_deposits(false).await;
                engine.finalize_withdrawals().await;
            }
        });
    }

    async fn upkeep(&self) {
        self.reconcile_cassis().await;
        self.check_sent_tokens().await;
    }

    /// Clear what receives that never reached their mint left behind, see
    /// [`htlc::discard_failed_receives`]. Those of the last minute may still be under way.
    async fn discard_failed_receives(&self) {
        let urls = cdk::cdk_database::WalletDatabase::get_mints(&self.0.store)
            .await
            .unwrap_or_default()
            .into_keys()
            .map(|url| url.to_string());
        let settled = store::unix_now().saturating_sub(60);
        for url in urls {
            let Ok(wallet) = self.wallet(url.trim_end_matches('/')) else {
                continue;
            };
            match htlc::discard_failed_receives(&wallet, |saga, _| saga.updated_at < settled).await
            {
                Ok(0) => {}
                Ok(n) => tracing::info!("discarded {n} failed receives at {url}"),
                Err(error) => tracing::warn!("discarding failed receives at {url}: {error}"),
            }
        }
    }
}

impl Engine {
    /// The wallet's identity on Cassis: the iroh key payers reach it by.
    pub fn node_id(&self) -> String {
        self.0.node.iroh_peer_id()
    }
}

#[cfg(test)]
mod tests {
    use super::{mints::DepositState, *};

    /// Against a public test mint, which pays its own invoices. Run with
    /// `cargo test --lib -- --ignored --nocapture engine_smoke`.
    #[test]
    #[ignore = "needs the network"]
    fn engine_smoke() {
        let dir = std::env::temp_dir().join(format!("praline-smoke-{}", store::unix_now()));
        let engine = Engine::start(&dir).expect("start");
        let url = "https://testnut.cashudevkit.org";
        let mint = engine.run_blocking(engine.add_mint(url)).expect("add mint");
        println!("added {mint:?}");

        let deposit = engine
            .run_blocking(engine.start_deposit(&mint.url, 100))
            .expect("quote");
        println!("pay {}", deposit.invoice);
        let got = wait_for_deposit(&engine, &mint.url, &deposit.quote_id);
        assert_eq!(got, 100);

        let token = engine
            .run_blocking(engine.send_token(&mint.url, 30, Some("hi".into())))
            .expect("send");
        println!("token {token}");
        let balance = engine.run_blocking(engine.balance(&mint.url)).unwrap();
        assert!(balance <= 70, "{balance}");
        let (_, back) = engine
            .run_blocking(engine.receive_token(&token))
            .expect("receive");
        assert!((29..=30).contains(&back), "{back}");

        let txs = engine.run_blocking(engine.transactions(None)).unwrap();
        for tx in &txs {
            println!("{:?}", tx);
        }
        assert!(txs.len() >= 2);
        let _ = std::fs::remove_dir_all(dir);
    }

    /// Ask about a deposit until it is received. Returns the sats.
    fn wait_for_deposit(engine: &Engine, url: &str, quote_id: &str) -> u64 {
        loop {
            match engine
                .run_blocking(engine.check_deposit(url, quote_id))
                .expect("deposit")
            {
                DepositState::Received(sats) => return sats,
                DepositState::Waiting => std::thread::sleep(std::time::Duration::from_secs(2)),
                DepositState::Expired => panic!("the invoice expired"),
            }
        }
    }

    /// A mint with a fake backend is test money, a mint of mainnet real sats: each build takes
    /// only its own. Run with `cargo test --lib [--features real-money] -- --ignored money_of_mints`.
    #[test]
    #[ignore = "needs the network"]
    fn money_of_mints() {
        let dir = std::env::temp_dir().join(format!("praline-money-{}", store::unix_now()));
        let engine = Engine::start(&dir).expect("start");
        let fake = engine.run_blocking(engine.add_mint("https://testnut.cashudevkit.org"));
        let real = engine.run_blocking(engine.add_mint("https://mint.minibits.cash/Bitcoin"));
        let _ = std::fs::remove_dir_all(dir);
        assert_eq!(fake.is_ok(), TEST_MONEY, "{fake:?}");
        assert_eq!(real.is_ok(), !TEST_MONEY, "{real:?}");
    }

    /// One fresh wallet pays another through the links of its portal: a simple one, then one
    /// whose page asks for the amount, typed on its keypad, and takes a note. Both are funded at the test mint.
    #[test]
    #[ignore = "needs the network"]
    fn portal_smoke() {
        use freya_cop::{CopEvent, CopSession, CopUri};
        use freya_hypereffect::HyperHost;

        let start = |name: &str| {
            let dir = std::env::temp_dir().join(format!("praline-{name}-{}", store::unix_now()));
            let engine = Engine::start(&dir).expect("start");
            let mint = engine
                .run_blocking(engine.add_mint("https://testnut.cashudevkit.org"))
                .expect("add mint");
            (engine, mint.url, dir)
        };
        let (payee, payee_mint, payee_dir) = start("payee");
        let (payer, payer_mint, payer_dir) = start("payer");
        let deposit = payer
            .run_blocking(payer.start_deposit(&payer_mint, 500))
            .unwrap();
        wait_for_deposit(&payer, &payer_mint, &deposit.quote_id);

        // Pay the first invoice the link's flow sends, doing `act` to the page until it does. The
        // payment hash of the invoice paid is kept in `received`.
        let received = std::cell::Cell::new(None::<String>);
        let pay_link = |amount: Option<Amount>, act: &dyn Fn(&mut CopSession)| -> u64 {
            let link = payee
                .run_blocking(payee.receive_link(
                    std::slice::from_ref(&payee_mint),
                    amount,
                    Currency::Usd,
                    false,
                    Some("A test".into()),
                ))
                .expect("link");
            println!("link {}", link.uri);
            let uri = CopUri::parse(&link.uri).unwrap();
            let endpoint = payer.peer_endpoint(&uri.endpoint);
            let mut session = CopSession::open_from(&payer.handle(), uri, None, endpoint);
            let incoming = session.incoming();
            let offer = 'wait: {
                for _ in 0..120 {
                    act(&mut session);
                    let next = payer.run_blocking(async {
                        tokio::time::timeout(std::time::Duration::from_millis(500), incoming.recv())
                            .await
                    });
                    if let Ok(Ok(event)) = next {
                        session.handle(event);
                        for event in session.take_events() {
                            match event {
                                CopEvent::Invoice(offer) => break 'wait offer,
                                CopEvent::Closed(reason) => panic!("closed: {reason:?}"),
                                CopEvent::InvoiceRequest(_) => {}
                            }
                        }
                    }
                }
                panic!("no invoice came");
            };
            let offer = payer
                .run_blocking(payer.offer(offer.invoice))
                .expect("offer");
            payer
                .run_blocking(payer.pay(&offer, &payer_mint, None, PaymentNotes::default()))
                .expect("pay");
            for _ in 0..30 {
                payee.run_blocking(payee.reconcile_cassis());
                let paid = payee
                    .link_invoices(&link.request)
                    .into_iter()
                    .find(|invoice| {
                        payee.payment_status(&invoice.payment_hash)
                            == Some(store::CassisStatus::Done)
                    });
                if let Some(invoice) = paid {
                    received.set(Some(invoice.payment_hash));
                    return invoice.amount_sat;
                }
                std::thread::sleep(std::time::Duration::from_secs(1));
            }
            panic!("the payee never got the payment");
        };

        assert_eq!(pay_link(Some(Amount::Sats(21)), &|_| {}), 21);
        // The payer types on the page's keypad, and leaves a note.
        let asked = std::cell::Cell::new(false);
        let sats = pay_link(None, &|session| {
            if !asked.get() && find(&session.tree(), "continue") {
                session.act("key-1", "onPress");
                session.act("key-3", "onPress");
                session.write("pay.note", "Thanks!".into());
                session.act("continue", "onPress");
                asked.set(true);
            }
        });
        assert_eq!(sats, 13);
        let hash = received.take().unwrap();
        let detail = payee.run_blocking(payee.transaction(&hash)).unwrap();
        assert_eq!(detail.view.note.as_deref(), Some("Thanks!"));
        let _ = std::fs::remove_dir_all(payee_dir);
        let _ = std::fs::remove_dir_all(payer_dir);
    }

    fn find(tree: &[hypereffect::client::ResolvedTree], id: &str) -> bool {
        tree.iter().any(|n| n.id == id || find(&n.children, id))
    }

    /// Pays an order of `cassis-wallet order-demo`, whose `cop://` URI is in `COP_URI`, from a
    /// fresh wallet funded at the test mint, then answers its refund offer.
    #[test]
    #[ignore = "needs the network and a running order-demo"]
    fn cop_smoke() {
        use freya_cop::{CopEvent, CopSession, CopUri};
        use freya_hypereffect::HyperHost;

        let uri = CopUri::parse(&std::env::var("COP_URI").expect("COP_URI")).expect("uri");
        let dir = std::env::temp_dir().join(format!("praline-cop-{}", store::unix_now()));
        let engine = Engine::start(&dir).expect("start");
        let mint = engine
            .run_blocking(engine.add_mint("https://testnut.cashudevkit.org"))
            .expect("add mint");
        let deposit = engine
            .run_blocking(engine.start_deposit(&mint.url, 3000))
            .unwrap();
        wait_for_deposit(&engine, &mint.url, &deposit.quote_id);

        let endpoint = engine.peer_endpoint(&uri.endpoint);
        let mut session = CopSession::open_from(&engine.handle(), uri, None, endpoint);
        let incoming = session.incoming();
        let mut events = Vec::new();
        let pump = |session: &mut CopSession,
                    events: &mut Vec<CopEvent>,
                    until: &dyn Fn(&CopSession, &[CopEvent]) -> bool| {
            for _ in 0..200 {
                if until(session, events) {
                    return;
                }
                let next = engine.run_blocking(async {
                    tokio::time::timeout(std::time::Duration::from_millis(500), incoming.recv())
                        .await
                });
                if let Ok(Ok(event)) = next {
                    session.handle(event);
                    events.extend(session.take_events());
                }
            }
            panic!("timed out; events so far: {events:?}");
        };

        pump(&mut session, &mut events, &|s, _| find(&s.tree(), "pay"));
        println!("page has a pay button; name = {:?}", session.name());
        session.act("add-espresso", "onPress");
        pump(&mut session, &mut events, &|s, _| {
            fn enabled(t: &[hypereffect::client::ResolvedTree]) -> bool {
                t.iter().any(|n| {
                    (n.id == "pay"
                        && n.attrs.get("disabled").and_then(|v| v.as_bool()) != Some(true))
                        || enabled(&n.children)
                })
            }
            enabled(&s.tree())
        });
        session.act("pay", "onPress");
        pump(&mut session, &mut events, &|_, events| {
            events.iter().any(|e| matches!(e, CopEvent::Invoice(_)))
        });
        let Some(CopEvent::Invoice(offer)) = events
            .iter()
            .find(|e| matches!(e, CopEvent::Invoice(_)))
            .cloned()
        else {
            unreachable!()
        };
        let offer = engine
            .run_blocking(engine.offer(offer.invoice))
            .expect("offer");
        println!(
            "offer: {} sat, options {:?}",
            offer.amount_sat, offer.options
        );
        let paid = engine
            .run_blocking(engine.pay(
                &offer,
                &offer.options[0].mint_url,
                None,
                PaymentNotes {
                    peer: Some("demo".into()),
                    ..PaymentNotes::default()
                },
            ))
            .expect("pay");
        println!("paid {paid:?}");

        let txs = engine.run_blocking(engine.transactions(None)).unwrap();
        for tx in &txs {
            println!("{tx:?}");
        }
        assert!(
            txs.iter()
                .any(|t| t.kind == TxKind::CassisSent && t.status == TxStatus::Done)
        );

        // The server then offers a refund when asked.
        pump(&mut session, &mut events, &|s, _| find(&s.tree(), "refund"));
        session.act("refund", "onPress");
        pump(&mut session, &mut events, &|_, events| {
            events
                .iter()
                .any(|e| matches!(e, CopEvent::InvoiceRequest(_)))
        });
        let Some(CopEvent::InvoiceRequest(request)) = events
            .iter()
            .find(|e| matches!(e, CopEvent::InvoiceRequest(_)))
            .cloned()
        else {
            unreachable!()
        };
        println!("refund offered: {request:?}");
        let mints = engine.run_blocking(engine.receivable_mints()).unwrap();
        let invoice = engine
            .run_blocking(engine.invoice_for_offer(
                &[mints[0].0.clone()],
                request.amount_sat,
                None,
                PaymentNotes {
                    memo: request.description.clone(),
                    peer: Some("demo".into()),
                    cop_session: Some(session.session().to_owned()),
                    payer: None,
                    note: None,
                },
            ))
            .expect("invoice");
        session.send_invoice(invoice);
        for _ in 0..30 {
            engine.run_blocking(engine.reconcile_cassis());
            let txs = engine.run_blocking(engine.transactions(None)).unwrap();
            if txs
                .iter()
                .any(|t| t.kind == TxKind::CassisReceived && t.status == TxStatus::Done)
            {
                println!("refund received");
                let _ = std::fs::remove_dir_all(dir);
                return;
            }
            std::thread::sleep(std::time::Duration::from_secs(1));
        }
        panic!("the refund never arrived");
    }
}
