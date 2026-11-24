use freya::{clipboard::Clipboard, icons::lucide, prelude::*, router::RouterContext};

use crate::{
    engine::OnchainOption,
    fmt,
    scan::{VIEWFINDER, Viewfinder},
    screens::use_selected_mint,
    ui::*,
};

const PRESETS: &[u64] = &[10_000, 50_000, 100_000, 500_000];

#[derive(Clone, PartialEq)]
enum Stage {
    Details,
    Options(Vec<OnchainOption>),
    Done(Option<u64>),
    Failed(String),
}

/// Bitcoin out: ecash melted to pay an address.
#[derive(PartialEq)]
pub struct OnchainWithdrawScreen;

impl Component for OnchainWithdrawScreen {
    fn render(&self) -> impl IntoElement {
        let Some(url) = use_selected_mint() else {
            return page_header("Onchain withdraw", true).into_element();
        };
        let engine = use_engine();
        let refresh = use_refresh();
        let mut address = use_state(String::new);
        let amount = use_state(|| 0u64);
        let mut chosen = use_state(|| 0usize);
        let mut stage = use_state(|| Stage::Details);
        let mut busy = use_state(|| false);
        let live = use_state(|| false);

        #[cfg(target_os = "android")]
        {
            let mut scan = crate::scanner::use_scan_result();
            let (mut live, mut amount) = (live, amount);
            use_side_effect(move || {
                let scanned = scan.read().clone();
                if let Some(contents) = scanned {
                    scan.set(None);
                    live.set(false);
                    let (scanned, sats) = bitcoin_uri(&contents);
                    address.set(scanned);
                    if let Some(sats) = sats {
                        amount.set(sats);
                    }
                }
            });
        }

        let quote = {
            let (engine, url) = (engine.clone(), url.clone());
            move |_| {
                let text = address
                    .read()
                    .trim()
                    .trim_start_matches("bitcoin:")
                    .to_owned();
                if text.is_empty() || amount() == 0 || busy() {
                    return;
                }
                busy.set(true);
                let (engine, url, sats) = (engine.clone(), url.clone(), amount());
                spawn(async move {
                    match engine.quote_onchain_withdrawal(&url, &text, sats).await {
                        Ok(options) => {
                            chosen.set(0);
                            stage.set(Stage::Options(options));
                        }
                        Err(e) => stage.set(Stage::Failed(e)),
                    }
                    busy.set(false);
                });
            }
        };

        let colors = palette();
        let body: Element = match stage.read().clone() {
            Stage::Details => rect()
                .width(Size::fill())
                .spacing(12.)
                .cross_align(Alignment::center())
                .child(Viewfinder {
                    size: VIEWFINDER,
                    live: live(),
                    toggle: Some(live),
                })
                .child(
                    Input::new(address)
                        .width(Size::fill())
                        .placeholder("Bitcoin address"),
                )
                .child(
                    button()
                        .width(Size::fill())
                        .outline()
                        .on_press(move |_| {
                            if let Ok(text) = Clipboard::get() {
                                address.set(text.trim().to_owned());
                            }
                        })
                        .child("Paste"),
                )
                .child(AmountKeypad {
                    amount,
                    presets: PRESETS,
                    variable: false,
                })
                .child(
                    wide_button(if busy() {
                        "Asking the mint…"
                    } else {
                        "Continue"
                    })
                    .filled()
                    .enabled(!address.read().trim().is_empty() && amount() > 0 && !busy())
                    .on_press(quote),
                )
                .into_element(),
            Stage::Options(options) => {
                let selected = options.get(chosen()).cloned();
                let (engine, url) = (engine.clone(), url.clone());
                rect()
                    .width(Size::fill())
                    .spacing(14.)
                    .child(
                        label()
                            .font_size(13.)
                            .font_weight(FontWeight::BOLD)
                            .color(colors.text_secondary)
                            .text("FEE"),
                    )
                    .children(options.iter().enumerate().map(|(i, option)| {
                        let active = i == chosen();
                        let eta = option
                            .estimated_blocks
                            .map(|b| format!("~{b} block{}", if b == 1 { "" } else { "s" }))
                            .unwrap_or_else(|| "Network fee".to_owned());
                        rect()
                            .horizontal()
                            .width(Size::fill())
                            .content(Content::flex())
                            .cross_align(Alignment::center())
                            .padding((12., 14.))
                            .corner_radius(14.)
                            .background(colors.surface_secondary)
                            .border(
                                Border::new()
                                    .fill(if active { ACCENT } else { colors.border })
                                    .width(if active { 2. } else { 1. })
                                    .alignment(BorderAlignment::Inner),
                            )
                            .cursor(CursorIcon::Pointer)
                            .on_press(move |_| chosen.set(i))
                            .child(label().width(Size::flex(1.)).text(eta))
                            .child(
                                label()
                                    .font_weight(FontWeight::BOLD)
                                    .text(format!("up to {}", fmt::sats(option.fee_reserve_sat))),
                            )
                            .into_element()
                    }))
                    .maybe_child(selected.clone().map(|option| {
                        rect()
                            .width(Size::fill())
                            .padding((4., 14.))
                            .corner_radius(16.)
                            .background(colors.surface_secondary)
                            .child(kv_row("Pays", fmt::sats(option.amount_sat)))
                            .child(divider())
                            .child(kv_row(
                                "Network fee, at most",
                                fmt::sats(option.fee_reserve_sat),
                            ))
                            .child(divider())
                            .child(kv_row(
                                "Total, at most",
                                fmt::sats(option.amount_sat + option.fee_reserve_sat),
                            ))
                    }))
                    .child(
                        wide_button(if busy() { "Paying…" } else { "Send bitcoin" })
                            .filled()
                            .enabled(selected.is_some() && !busy())
                            .on_press(move |_| {
                                let Some(option) = selected.clone() else {
                                    return;
                                };
                                busy.set(true);
                                let (engine, url) = (engine.clone(), url.clone());
                                spawn(async move {
                                    match engine.confirm_onchain_withdrawal(&url, &option).await {
                                        Ok(fee) => {
                                            bump(refresh);
                                            stage.set(Stage::Done(fee));
                                        }
                                        Err(e) => stage.set(Stage::Failed(e)),
                                    }
                                    busy.set(false);
                                });
                            }),
                    )
                    .child(
                        wide_button("Cancel")
                            .flat()
                            .on_press(move |_| stage.set(Stage::Details)),
                    )
                    .into_element()
            }
            Stage::Done(fee) => rect()
                .width(Size::fill())
                .padding((24., 0.))
                .spacing(14.)
                .center()
                .child(icon_badge(lucide::check(), 72., Color::WHITE, POSITIVE))
                .child(
                    label()
                        .font_size(24.)
                        .font_weight(FontWeight::BOLD)
                        .text(if fee.is_some() { "Sent" } else { "Sending" }),
                )
                .child(label().color(colors.text_secondary).text(match fee {
                    Some(fee) => format!("Network fee: {}", fmt::sats(fee)),
                    None => "The mint is broadcasting the transaction.".to_owned(),
                }))
                .child(wide_button("Done").filled().on_press(|_| {
                    RouterContext::get().go_back();
                }))
                .into_element(),
            Stage::Failed(error) => rect()
                .width(Size::fill())
                .spacing(12.)
                .child(notice(error, NEGATIVE))
                .child(
                    wide_button("Try again")
                        .outline()
                        .on_press(move |_| stage.set(Stage::Details)),
                )
                .into_element(),
        };

        ScrollView::new()
            .width(Size::fill())
            .height(Size::fill())
            .child(page_header("Onchain withdraw", true))
            .child(
                rect()
                    .width(Size::fill())
                    .padding((4., 16., 24., 16.))
                    .child(body),
            )
            .into_element()
    }
}

/// The address of a scanned `bitcoin:` URI (BIP-21), and the amount it asks for in sats.
#[cfg_attr(not(target_os = "android"), allow(dead_code))]
fn bitcoin_uri(scanned: &str) -> (String, Option<u64>) {
    let text = scanned.trim();
    let text = match text.get(..8) {
        Some(scheme) if scheme.eq_ignore_ascii_case("bitcoin:") => &text[8..],
        _ => text,
    };
    let (address, query) = text.split_once('?').unwrap_or((text, ""));
    // QR codes carry bech32 addresses in capitals; base58 ones are mixed case and kept as they are.
    let address = if address.chars().all(|c| !c.is_ascii_lowercase()) {
        address.to_lowercase()
    } else {
        address.to_owned()
    };
    let sats = query
        .split('&')
        .find_map(|pair| pair.strip_prefix("amount="))
        .and_then(btc_to_sats);
    (address, sats)
}

/// `0.0015` bitcoin in sats.
fn btc_to_sats(btc: &str) -> Option<u64> {
    let (whole, fraction) = btc.split_once('.').unwrap_or((btc, ""));
    if fraction.len() > 8 || !fraction.chars().all(|c| c.is_ascii_digit()) {
        return None;
    }
    let whole: u64 = if whole.is_empty() {
        0
    } else {
        whole.parse().ok()?
    };
    let fraction: u64 = format!("{fraction:0<8}").parse().ok()?;
    whole.checked_mul(100_000_000)?.checked_add(fraction)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reads_bitcoin_uris() {
        assert_eq!(bitcoin_uri("bc1qxyz"), ("bc1qxyz".into(), None));
        assert_eq!(bitcoin_uri("BITCOIN:BC1QXYZ"), ("bc1qxyz".into(), None));
        assert_eq!(
            bitcoin_uri("bitcoin:1BoatSLRHtKNngkdXEeobR76b53LETtpyT?amount=0.0015&label=x"),
            ("1BoatSLRHtKNngkdXEeobR76b53LETtpyT".into(), Some(150_000))
        );
        assert_eq!(
            bitcoin_uri("bitcoin:tb1qabc?amount=2"),
            ("tb1qabc".into(), Some(200_000_000))
        );
        assert_eq!(bitcoin_uri("bitcoin:tb1qabc?amount=0.123456789").1, None);
    }
}
