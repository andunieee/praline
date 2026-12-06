//! What a `bitcoin:` URI (BIP 21/321) leads to, besides an address: a Cassis order (`cassis=`, see
//! <https://cop.cassis.cash/spec>) or a Cashu payment request (`creq=`, NUT-18/26).

/// What a `bitcoin:` URI offers the wallet, in the order it is taken.
#[derive(Debug, PartialEq)]
pub enum BitcoinLink {
    /// The `cop://` URI of an order.
    Order(String),
    /// A Cashu payment request, `creqA…` or `creqb1…`.
    Request(String),
    /// Nothing the wallet pays with: an address, maybe a Lightning invoice.
    Other,
}

/// What `text` offers if it is a `bitcoin:` URI, else none.
pub fn bitcoin_link(text: &str) -> Option<BitcoinLink> {
    let text = text.trim();
    let scheme = text.get(..8)?;
    if !scheme.eq_ignore_ascii_case("bitcoin:") {
        return None;
    }
    let query = text[8..].split_once('?').map_or("", |(_, query)| query);
    let params = || {
        query.split('&').filter_map(|pair| {
            let (key, value) = pair.split_once('=')?;
            Some((key, percent_decode(value)?))
        })
    };
    let values = |name: &str| -> Vec<String> {
        params()
            .filter(|(key, _)| key.eq_ignore_ascii_case(name))
            .map(|(_, value)| value)
            .collect()
    };

    // A `cassis` that is not one valid `cop://` URI is ignored, as if it were not there.
    if let [order] = &values("cassis")[..]
        && freya_cop::CopUri::parse(order).is_ok()
    {
        return Some(BitcoinLink::Order(order.clone()));
    }
    let request = values("creq").into_iter().find(|r| is_payment_request(r));
    Some(request.map_or(BitcoinLink::Other, BitcoinLink::Request))
}

/// Whether `text` is a Cashu payment request, in either encoding.
pub fn is_payment_request(text: &str) -> bool {
    let lower = text.trim().to_ascii_lowercase();
    lower.starts_with("creqa") || lower.starts_with("creqb1")
}

/// `text` with each `%XX` turned into its byte, once; none if that is not UTF-8 or an escape is
/// cut short.
fn percent_decode(text: &str) -> Option<String> {
    let bytes = text.as_bytes();
    let mut out = Vec::with_capacity(bytes.len());
    let mut i = 0;
    while i < bytes.len() {
        if bytes[i] == b'%' {
            let hex = text.get(i + 1..i + 3)?;
            out.push(u8::from_str_radix(hex, 16).ok()?);
            i += 3;
        } else {
            out.push(bytes[i]);
            i += 1;
        }
    }
    String::from_utf8(out).ok()
}

#[cfg(test)]
mod tests {
    use super::*;

    const ID: &str = "5f1c9d0a27e4b6c38d2f71a09e4b5c6d8a3f2e1b0c9d8e7f6a5b4c3d2e1f0a9b";

    #[test]
    fn cassis_order() {
        let uri = format!(
            "bitcoin:bc1qar0srrr7xfkvy5l643lydnw9re59gtzzwf5mdq?amount=0.0001&cassis=cop%3A%2F%2F{ID}%23table%3D12%26name%3DLuigi%2527s%2520Pizza"
        );
        assert_eq!(
            bitcoin_link(&uri),
            Some(BitcoinLink::Order(format!(
                "cop://{ID}#table=12&name=Luigi%27s%20Pizza"
            )))
        );
        // The scheme and the key in any case.
        let upper = format!("BITCOIN:?CASSIS=cop%3A%2F%2F{ID}");
        assert_eq!(
            bitcoin_link(&upper),
            Some(BitcoinLink::Order(format!("cop://{ID}")))
        );
    }

    #[test]
    fn bad_cassis_is_ignored() {
        let twice = format!("bitcoin:?cassis=cop%3A%2F%2F{ID}&cassis=cop%3A%2F%2F{ID}");
        assert_eq!(bitcoin_link(&twice), Some(BitcoinLink::Other));
        let invalid = "bitcoin:?cassis=https%3A%2F%2Fexample.com&creq=creqA1234";
        assert_eq!(
            bitcoin_link(invalid),
            Some(BitcoinLink::Request("creqA1234".into()))
        );
    }

    #[test]
    fn payment_request() {
        assert_eq!(
            bitcoin_link("bitcoin:?creq=CREQB1QYQQ&lightning=lnbc1"),
            Some(BitcoinLink::Request("CREQB1QYQQ".into()))
        );
        assert_eq!(
            bitcoin_link("bitcoin:bc1q?lightning=lnbc1"),
            Some(BitcoinLink::Other)
        );
        assert_eq!(bitcoin_link("cop://abc"), None);
    }
}
