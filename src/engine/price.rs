//! Live BTC prices, for amounts in fiat, and the fiat currency of the settings.

use std::{
    collections::HashMap,
    fmt,
    sync::Mutex,
    time::{Duration, Instant},
};

use super::{
    Engine,
    store::{Blob, BlobKey},
};

const CURRENCY_KEY: &str = "setting/currency";
/// How long a price fetched for [`Engine::price`] is used for.
const FRESH_FOR: Duration = Duration::from_secs(60);
const TIMEOUT: u64 = 15;

/// The last prices fetched, and when.
static LATEST: Mutex<Option<(Instant, Prices)>> = Mutex::new(None);

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, serde::Serialize, serde::Deserialize)]
pub enum Currency {
    Usd,
    Eur,
    Gbp,
    Chf,
    Jpy,
    Brl,
}

impl Currency {
    pub const ALL: [Currency; 6] = [
        Currency::Usd,
        Currency::Eur,
        Currency::Gbp,
        Currency::Chf,
        Currency::Jpy,
        Currency::Brl,
    ];

    pub fn symbol(self) -> &'static str {
        match self {
            Currency::Usd => "$",
            Currency::Eur => "€",
            Currency::Gbp => "£",
            Currency::Chf => "CHF ",
            Currency::Jpy => "¥",
            Currency::Brl => "R$",
        }
    }

    /// The decimals an amount of it is typed with.
    pub fn decimals(self) -> usize {
        if self == Currency::Jpy { 0 } else { 2 }
    }

    pub fn code(self) -> &'static str {
        match self {
            Currency::Usd => "USD",
            Currency::Eur => "EUR",
            Currency::Gbp => "GBP",
            Currency::Chf => "CHF",
            Currency::Jpy => "JPY",
            Currency::Brl => "BRL",
        }
    }

    /// The currency a code names, in any case.
    pub fn from_code(code: &str) -> Option<Self> {
        Self::ALL
            .into_iter()
            .find(|c| c.code().eq_ignore_ascii_case(code))
    }
}

impl fmt::Display for Currency {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.code())
    }
}

#[derive(Clone, Default, PartialEq)]
struct Prices(HashMap<Currency, f64>);

/// The sats `value` of `currency` is worth at `price`, the price of a bitcoin in it: none for
/// less than a sat.
pub fn sats_at(value: f64, price: f64) -> Option<u64> {
    Some((value / price * 100_000_000.).round())
        .filter(|sats| sats.is_finite() && *sats >= 1.)
        .map(|sats| sats as u64)
}

impl Engine {
    /// The fiat currency amounts can be typed in.
    pub fn currency(&self) -> Currency {
        self.0
            .db
            .blobs()
            .get(BlobKey(CURRENCY_KEY.to_owned()))
            .ok()
            .flatten()
            .and_then(|blob| serde_json::from_slice(&blob.data).ok())
            .unwrap_or(Currency::Usd)
    }

    pub fn set_currency(&self, currency: Currency) -> Result<(), String> {
        let data = serde_json::to_vec(&currency).map_err(|e| e.to_string())?;
        self.0
            .db
            .blobs()
            .upsert(&Blob {
                key: BlobKey(CURRENCY_KEY.to_owned()),
                kind: "setting".to_owned(),
                group: String::new(),
                data,
            })
            .map(|_| ())
            .map_err(|e| e.to_string())
    }

    /// The price of a bitcoin in `currency` now, fetched again when the last one is over a minute
    /// old.
    pub async fn price(&self, currency: Currency) -> Result<f64, String> {
        let fresh = LATEST
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .as_ref()
            .filter(|(at, _)| at.elapsed() <= FRESH_FOR)
            .and_then(|(_, prices)| prices.0.get(&currency).copied());
        if let Some(price) = fresh {
            return Ok(price);
        }
        let prices = self.run(fetch()).await?;
        let price = prices.0.get(&currency).copied();
        *LATEST.lock().unwrap_or_else(|e| e.into_inner()) = Some((Instant::now(), prices));
        price.ok_or_else(|| format!("no price for {currency} right now"))
    }
}

fn lowercase(currency: Currency) -> String {
    currency.code().to_lowercase()
}

/// Fetches prices from CoinGecko, falling back to mempool.space (which has no BRL).
async fn fetch() -> Result<Prices, String> {
    match coingecko().await {
        Ok(prices) => Ok(prices),
        Err(e) => {
            tracing::warn!("coingecko prices failed: {e}");
            mempool().await
        }
    }
}

pub(super) async fn get_json(url: &str) -> Result<serde_json::Value, String> {
    let response = bitreq::get(url)
        .with_timeout(TIMEOUT)
        .send_async()
        .await
        .map_err(|e| e.to_string())?;
    match response.status_code {
        200 => serde_json::from_slice(response.as_bytes()).map_err(|e| e.to_string()),
        code => Err(format!("{url} answered {code}")),
    }
}

fn collect(object: &serde_json::Value, key: impl Fn(Currency) -> String) -> Result<Prices, String> {
    let prices: HashMap<_, _> = Currency::ALL
        .into_iter()
        .filter_map(|c| Some((c, object.get(key(c))?.as_f64()?)))
        .collect();
    if prices.is_empty() {
        return Err("no prices in response".to_owned());
    }
    Ok(Prices(prices))
}

async fn coingecko() -> Result<Prices, String> {
    let currencies = Currency::ALL.map(lowercase).join(",");
    let json = get_json(&format!(
        "https://api.coingecko.com/api/v3/simple/price?ids=bitcoin&vs_currencies={currencies}"
    ))
    .await?;
    collect(&json["bitcoin"], lowercase)
}

async fn mempool() -> Result<Prices, String> {
    let json = get_json("https://mempool.space/api/v1/prices").await?;
    collect(&json, |c| c.code().to_owned())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reads_codes() {
        assert_eq!(Currency::from_code("eur"), Some(Currency::Eur));
        assert_eq!(Currency::from_code("JPY"), Some(Currency::Jpy));
        assert_eq!(Currency::from_code("XYZ"), None);
    }

    #[test]
    fn converts_at_a_price() {
        assert_eq!(sats_at(1., 100_000.), Some(1000));
        assert_eq!(sats_at(0.000_000_1, 100_000.), None);
        assert_eq!(sats_at(1., 0.), None);
    }
}
