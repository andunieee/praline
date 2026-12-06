//! Cashu payment requests (NUT-18, and NUT-26's encoding of them), paid with a token made out of
//! one of the mints the payee takes. The token goes back the way the request came, as over NFC to
//! the terminal that offered it.

use std::str::FromStr;

use cdk::{
    Amount,
    nuts::{CurrencyUnit, Nut10Secret, PaymentRequest, SpendingConditions},
    wallet::SendOptions,
};

use super::{
    Engine, MintSummary,
    mints::{host_of, normalize_mint_url},
};

/// A payment request, as the wallet pays it.
#[derive(Clone, Debug, PartialEq)]
pub struct CashuRequest {
    pub amount_sat: u64,
    pub description: Option<String>,
    /// The mints the payee takes, as the wallet writes their URLs; none means any.
    pub mints: Vec<String>,
    request: PaymentRequest,
}

/// The mints a request can be paid from, and if there are none, those that could once funded.
#[derive(Clone, Debug, PartialEq)]
pub struct RequestOptions {
    /// The wallet's mints the payee takes that hold enough.
    pub payable: Vec<MintSummary>,
    /// The mints the payee takes, with what the wallet holds there if it knows them. When it
    /// takes any mint, the wallet's own.
    pub accepted: Vec<AcceptedMint>,
}

#[derive(Clone, Debug, PartialEq)]
pub struct AcceptedMint {
    pub url: String,
    pub title: String,
    /// What the wallet holds there, in sats, if the mint is one of the wallet's.
    pub held: Option<u64>,
}

/// The payment request in `text`, `creqA…` or `creqb1…`, if the wallet can pay it: in sats, and
/// for a set amount.
pub fn payment_request(text: &str) -> Result<CashuRequest, String> {
    let request =
        PaymentRequest::from_str(text.trim()).map_err(|e| format!("not a payment request: {e}"))?;
    if request
        .unit
        .as_ref()
        .is_some_and(|u| *u != CurrencyUnit::Sat)
    {
        return Err("this request is not in sats".into());
    }
    let amount_sat = request
        .amount
        .map(u64::from)
        .filter(|&a| a > 0)
        .ok_or("this request has no amount")?;
    let mints = request
        .mints
        .iter()
        .filter_map(|m| normalize_mint_url(&m.to_string()).ok())
        .collect();
    Ok(CashuRequest {
        amount_sat,
        description: request.description.clone().filter(|d| !d.trim().is_empty()),
        mints,
        request,
    })
}

impl CashuRequest {
    fn takes(&self, url: &str) -> bool {
        self.mints.is_empty() || self.mints.iter().any(|m| m == url)
    }
}

impl Engine {
    /// The mints `request` can be paid from, see [`RequestOptions`].
    pub async fn request_options(&self, request: &CashuRequest) -> Result<RequestOptions, String> {
        let mints = self.mints().await?;
        let payable = mints
            .iter()
            .filter(|m| request.takes(&m.url) && m.balance_sat >= request.amount_sat)
            .cloned()
            .collect();
        let held = |m: &MintSummary| AcceptedMint {
            url: m.url.clone(),
            title: m.title(),
            held: Some(m.balance_sat),
        };
        let accepted = if request.mints.is_empty() {
            mints.iter().map(held).collect()
        } else {
            request
                .mints
                .iter()
                .map(|url| match mints.iter().find(|m| m.url == *url) {
                    Some(mint) => held(mint),
                    None => AcceptedMint {
                        url: url.clone(),
                        title: host_of(url),
                        held: None,
                    },
                })
                .collect()
        };
        Ok(RequestOptions { payable, accepted })
    }

    /// The token that pays `request` out of the mint at `url`, locked as it asks. The payee's fee
    /// to redeem it is included.
    pub async fn pay_request(&self, request: &CashuRequest, url: &str) -> Result<String, String> {
        if !request.takes(url) {
            return Err("the payee does not take this mint".into());
        }
        let conditions = request
            .request
            .nut10
            .clone()
            .map(|lock| SpendingConditions::try_from(Nut10Secret::from(lock)))
            .transpose()
            .map_err(|e| format!("the request's lock: {e}"))?;
        let (engine, url, amount) = (self.clone(), url.to_owned(), request.amount_sat);
        self.run(async move {
            let options = SendOptions {
                conditions,
                include_fee: true,
                ..Default::default()
            };
            let wallet = engine.wallet(&url)?;
            let prepared = wallet
                .prepare_send(Amount::from(amount), options)
                .await
                .map_err(|e| e.to_string())?;
            let token = prepared.confirm(None).await.map_err(|e| e.to_string())?;
            Ok(token.to_string())
        })
        .await
    }
}

#[cfg(test)]
mod tests {
    use cdk::{mint_url::MintUrl, nuts::PaymentRequestBuilder};

    use super::*;

    fn encoded(builder: PaymentRequestBuilder) -> String {
        builder.build().to_string()
    }

    #[test]
    fn reads_requests() {
        let text = encoded(
            PaymentRequest::builder()
                .amount(21)
                .unit(CurrencyUnit::Sat)
                .mints(vec![
                    MintUrl::from_str("https://mint.example.com/").unwrap(),
                ])
                .description("Coffee"),
        );
        let request = payment_request(&text).unwrap();
        assert_eq!(request.amount_sat, 21);
        assert_eq!(request.description.as_deref(), Some("Coffee"));
        assert_eq!(request.mints, ["https://mint.example.com"]);
        assert!(request.takes("https://mint.example.com"));
        assert!(!request.takes("https://other.example.com"));

        let any = payment_request(&encoded(PaymentRequest::builder().amount(5))).unwrap();
        assert!(any.takes("https://other.example.com"));
    }

    #[test]
    fn refuses_what_it_cannot_pay() {
        let no_amount = encoded(PaymentRequest::builder().unit(CurrencyUnit::Sat));
        assert!(payment_request(&no_amount).is_err());
        let usd = encoded(PaymentRequest::builder().amount(5).unit(CurrencyUnit::Usd));
        assert!(payment_request(&usd).is_err());
        assert!(payment_request("cashuBo2F").is_err());
    }
}
