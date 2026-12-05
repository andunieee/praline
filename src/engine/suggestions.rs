//! Mints suggested on the screen that adds one: a few test mints in the build for test money,
//! and the best rated mints of [cashumints.space](https://cashumints.space) in the other.

use super::{
    Engine, TEST_MONEY,
    mints::{mint_title, normalize_mint_url},
    price::get_json,
};

/// A mint suggested to add.
#[derive(Clone, Debug, PartialEq)]
pub struct MintSuggestion {
    pub url: String,
    /// The name it is listed with, if any.
    pub name: Option<String>,
}

impl MintSuggestion {
    /// `host · name`, or the host alone, as the mints held are called.
    pub fn title(&self) -> String {
        let host = self
            .url
            .split_once("://")
            .map_or(&*self.url, |(_, host)| host);
        mint_title(host, self.name.as_deref())
    }
}

/// The mints of test money, with what they are.
const TEST_MINTS: &[(&str, &str)] = &[
    ("https://cashu.mutinynet.com", "Mutinynet faucet"),
    ("https://testnut.cashu.space", "Testnut"),
    ("https://testnut.cashudevkit.org", "CDK Testnut"),
];

/// The mints of cashumints.space, best rated first.
const DIRECTORY: &str = "https://cashumints.space/api/mints";

/// How many of the listed mints are asked whether they deal in sats.
const CANDIDATES: usize = 24;

/// How many mints are suggested.
const SUGGESTED: usize = 10;

/// Words of the mints listed that deal in test money, which the directory does not tell apart.
const TEST_WORDS: &[&str] = &["test", "signet", "mutinynet", "regtest", "fake"];

impl Engine {
    /// Mints to suggest adding: the test mints in the build for test money, and otherwise the
    /// best rated mints of the directory that are online and deal in sats.
    pub async fn mint_suggestions(&self) -> Result<Vec<MintSuggestion>, String> {
        if TEST_MONEY {
            return Ok(TEST_MINTS
                .iter()
                .map(|(url, name)| MintSuggestion {
                    url: (*url).to_owned(),
                    name: Some((*name).to_owned()),
                })
                .collect());
        }
        self.run(async move {
            let listed = listed(&get_json(DIRECTORY).await?);
            let mut checks = tokio::task::JoinSet::new();
            for (rank, mint) in listed.into_iter().take(CANDIDATES).enumerate() {
                checks.spawn(async move { deals_in_sats(&mint.url).await.then_some((rank, mint)) });
            }
            let mut suggested: Vec<_> = checks.join_all().await.into_iter().flatten().collect();
            suggested.sort_by_key(|(rank, _)| *rank);
            Ok(suggested
                .into_iter()
                .map(|(_, mint)| mint)
                .take(SUGGESTED)
                .collect())
        })
        .await
    }
}

/// The Cashu mints of the directory that are online and not of test money, in its order.
fn listed(directory: &serde_json::Value) -> Vec<MintSuggestion> {
    let Some(mints) = directory.as_array() else {
        return Vec::new();
    };
    mints
        .iter()
        .filter(|mint| mint["type"] == "cashu" && mint["status"] == "online")
        .filter_map(|mint| {
            let url = normalize_mint_url(mint["url"].as_str()?).ok()?;
            let name = mint["name"].as_str().map(str::to_owned);
            let words = format!("{url} {}", name.as_deref().unwrap_or("")).to_lowercase();
            (!TEST_WORDS.iter().any(|word| words.contains(word)))
                .then_some(MintSuggestion { url, name })
        })
        .collect()
}

/// Whether a mint has an active keyset in sats (NUT-02).
async fn deals_in_sats(url: &str) -> bool {
    let Ok(keysets) = get_json(&format!("{url}/v1/keysets")).await else {
        return false;
    };
    keysets["keysets"].as_array().is_some_and(|keysets| {
        keysets
            .iter()
            .any(|k| k["unit"] == "sat" && k["active"] == true)
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn lists_online_cashu_mints_of_real_sats() {
        let directory = serde_json::json!([
            {"url": "https://mint.minibits.cash/Bitcoin", "name": "Minibits mint", "type": "cashu", "status": "online"},
            {"url": "https://offline.example", "name": null, "type": "cashu", "status": "offline"},
            {"url": "fedimint:e053", "name": null, "type": "fedimint", "status": "online"},
            {"url": "https://testnut.cashu.space", "name": "Testnut mint", "type": "cashu", "status": "online"},
            {"url": "https://mint.example", "name": "Century Metadata Test Mint", "type": "cashu", "status": "online"},
            {"url": "https://kashu.me", "name": null, "type": "cashu", "status": "online"},
        ]);
        assert_eq!(
            listed(&directory),
            [
                MintSuggestion {
                    url: "https://mint.minibits.cash/Bitcoin".into(),
                    name: Some("Minibits mint".into()),
                },
                MintSuggestion {
                    url: "https://kashu.me".into(),
                    name: None,
                },
            ]
        );
    }

    /// Against cashumints.space and the mints it lists. Run with
    /// `cargo test --lib -- --ignored --nocapture suggestions_smoke`.
    #[test]
    #[ignore]
    fn suggestions_smoke() {
        crate::install_crypto_provider();
        let runtime = tokio::runtime::Runtime::new().unwrap();
        let listed = listed(&runtime.block_on(get_json(DIRECTORY)).unwrap());
        assert!(!listed.is_empty());
        for mint in listed.into_iter().take(CANDIDATES) {
            let sats = runtime.block_on(deals_in_sats(&mint.url));
            println!("{} {:?} sats={sats}", mint.url, mint.name);
        }
    }
}
