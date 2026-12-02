//! What the bitcoin chain shows of an address or a transaction, from a public Esplora server
//! (mempool.space): mints only tell of bitcoin once it has the confirmations they ask for.

use serde::{Deserialize, de::DeserializeOwned};

/// Testnet and signet addresses look alike, so a testnet address is looked for on each.
const MAINNET: &[&str] = &["https://mempool.space/api"];
const TESTNETS: &[&str] = &[
    "https://mempool.space/testnet4/api",
    "https://mempool.space/signet/api",
    "https://mempool.space/testnet/api",
];

/// Seconds to wait on the server.
const TIMEOUT: u64 = 15;

/// The servers that may know of `address`: none for regtest, or what is not an address.
fn servers(address: &str) -> &'static [&'static str] {
    let lower = address.to_ascii_lowercase();
    if lower.starts_with("bcrt1") {
        &[]
    } else if lower.starts_with("bc1") || address.starts_with(['1', '3']) {
        MAINNET
    } else if lower.starts_with("tb1") || address.starts_with(['m', 'n', '2']) {
        TESTNETS
    } else {
        &[]
    }
}

/// Bitcoin sent to an address, confirmed or not.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Seen {
    pub sats: u64,
    /// Those of the least confirmed transaction that paid it: zero while one is in the mempool.
    pub confirmations: u32,
}

#[derive(Deserialize)]
struct EsploraTx {
    vout: Vec<EsploraOutput>,
    status: EsploraStatus,
}

#[derive(Deserialize)]
struct EsploraOutput {
    scriptpubkey_address: Option<String>,
    value: u64,
}

#[derive(Deserialize)]
struct EsploraStatus {
    confirmed: bool,
    block_height: Option<u32>,
}

impl EsploraStatus {
    fn confirmations(&self, tip: u32) -> u32 {
        match (self.confirmed, self.block_height) {
            (true, Some(height)) => tip.saturating_sub(height) + 1,
            _ => 0,
        }
    }
}

/// `path` of `server`, or none if the server does not know of it.
async fn get(server: &str, path: &str) -> Result<Option<Vec<u8>>, String> {
    let response = bitreq::get(format!("{server}{path}"))
        .with_timeout(TIMEOUT)
        .send_async()
        .await
        .map_err(|e| format!("the block explorer does not answer: {e}"))?;
    match response.status_code {
        200 => Ok(Some(response.into_bytes())),
        400 | 404 => Ok(None),
        code => Err(format!("the block explorer answered {code}")),
    }
}

async fn get_json<T: DeserializeOwned>(server: &str, path: &str) -> Result<Option<T>, String> {
    get(server, path)
        .await?
        .map(|body| serde_json::from_slice(&body).map_err(|e| e.to_string()))
        .transpose()
}

async fn tip(server: &str) -> Result<u32, String> {
    let body = get(server, "/blocks/tip/height")
        .await?
        .ok_or("the block explorer has no tip")?;
    String::from_utf8_lossy(&body)
        .trim()
        .parse()
        .map_err(|e| format!("the block explorer's tip: {e}"))
}

/// What was sent to `address`, or none if nothing was, or no server knows of its network.
pub async fn address(address: &str) -> Result<Option<Seen>, String> {
    let mut failure = None;
    for server in servers(address) {
        let txs: Vec<EsploraTx> = match get_json(server, &format!("/address/{address}/txs")).await {
            Ok(txs) => txs.unwrap_or_default(),
            Err(error) => {
                failure = Some(error);
                continue;
            }
        };
        if txs.is_empty() {
            continue;
        }
        let tip = tip(server).await?;
        let paying = txs.iter().filter_map(|tx| {
            let sats: u64 = tx
                .vout
                .iter()
                .filter(|o| o.scriptpubkey_address.as_deref() == Some(address))
                .map(|o| o.value)
                .sum();
            (sats > 0).then(|| (sats, tx.status.confirmations(tip)))
        });
        let seen = paying.fold(None, |seen: Option<Seen>, (sats, confirmations)| {
            Some(match seen {
                Some(seen) => Seen {
                    sats: seen.sats + sats,
                    confirmations: seen.confirmations.min(confirmations),
                },
                None => Seen {
                    sats,
                    confirmations,
                },
            })
        });
        return Ok(seen);
    }
    failure.map_or(Ok(None), Err)
}

/// The confirmations of the transaction `txid` that paid `address`: zero in the mempool, none
/// if no server knows of it.
pub async fn transaction(address: &str, txid: &str) -> Result<Option<u32>, String> {
    let mut failure = None;
    for server in servers(address) {
        match get_json::<EsploraStatus>(server, &format!("/tx/{txid}/status")).await {
            Ok(Some(status)) => return Ok(Some(status.confirmations(tip(server).await?))),
            Ok(None) => {}
            Err(error) => failure = Some(error),
        }
    }
    failure.map_or(Ok(None), Err)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn picks_servers_by_address() {
        assert_eq!(servers("bc1qxyz"), MAINNET);
        assert_eq!(servers("BC1QXYZ"), MAINNET);
        assert_eq!(servers("1BoatSLRHtKNngkdXEeobR76b53LETtpyT"), MAINNET);
        assert_eq!(servers("tb1qabc"), TESTNETS);
        assert!(servers("bcrt1qabc").is_empty());
        assert!(servers("lnbc1...").is_empty());
    }

    /// Against mempool.space. Run with `cargo test --lib -- --ignored --nocapture chain_smoke`.
    #[test]
    #[ignore = "needs the network"]
    fn chain_smoke() {
        crate::install_crypto_provider();
        let runtime = tokio::runtime::Runtime::new().unwrap();
        // The address the genesis block paid, and the genesis coinbase.
        let genesis = "1A1zP1eP5QGefi2DMPTfTL5SLmv7DivfNa";
        let seen = runtime.block_on(address(genesis)).expect("address");
        println!("{seen:?}");
        assert!(seen.is_some_and(|s| s.sats > 0 && s.confirmations > 0));
        let coinbase = "4a5e1e4baab89f3a32518a88c31bc87f618f76673e2cc77ab2127b7afdeda33b";
        let confirmations = runtime
            .block_on(transaction(genesis, coinbase))
            .expect("transaction");
        println!("{confirmations:?}");
        assert!(confirmations.is_some_and(|c| c > 900_000));
    }

    #[test]
    fn counts_confirmations() {
        let status = |confirmed, block_height| EsploraStatus {
            confirmed,
            block_height,
        };
        assert_eq!(status(false, None).confirmations(100), 0);
        assert_eq!(status(true, Some(100)).confirmations(100), 1);
        assert_eq!(status(true, Some(98)).confirmations(100), 3);
    }
}
