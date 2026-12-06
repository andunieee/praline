use freya::{prelude::*, router::RouterContext};

use crate::{
    app::Route,
    engine::{MintHop, MintSummary},
    fmt,
    screens::{HeldProofs, LockedProofs},
    state::SelectedMint,
    ui::*,
};

/// The mint the mint screens are about, or a way back if there is none.
pub fn use_selected_mint() -> Option<String> {
    use_consume::<SelectedMint>().0.read().clone()
}

#[derive(PartialEq)]
pub struct MintScreen;

impl Component for MintScreen {
    fn render(&self) -> impl IntoElement {
        let Some(url) = use_selected_mint() else {
            return rect()
                .expanded()
                .child(page_header("Mint", true))
                .into_element();
        };
        let engine = use_engine();
        let refresh = use_refresh();

        let data = use_future({
            let (engine, url) = (engine.clone(), url.clone());
            move || {
                let _ = refresh();
                let (engine, url) = (engine.clone(), url.clone());
                async move {
                    let mints = engine.mints().await?;
                    let summary = mints
                        .into_iter()
                        .find(|m| m.url == url)
                        .ok_or_else(|| "this mint was removed".to_owned())?;
                    let txs = engine.transactions(Some(&url)).await?;
                    let proofs = engine.proofs(&url).await?;
                    Ok::<_, String>((summary, txs, proofs))
                }
            }
        });

        let body: Element = match &*data.state().read() {
            FutureState::Fulfilled(Ok((summary, txs, proofs))) => rect()
                .width(Size::fill())
                .spacing(18.)
                .child(Header {
                    mint: summary.clone(),
                })
                .maybe_child((!proofs.locked.is_empty()).then(|| LockedProofs {
                    proofs: proofs.locked.clone(),
                    link: true,
                }))
                .child(HeldProofs {
                    proofs: proofs.held.clone(),
                })
                .child(MintRoutes { url: url.clone() })
                .child(
                    rect()
                        .width(Size::fill())
                        .spacing(8.)
                        .child(heading("Transactions"))
                        .child(if txs.is_empty() {
                            empty_state("No transactions yet.").into_element()
                        } else {
                            rect()
                                .width(Size::fill())
                                .padding((4., 14.))
                                .corner_radius(16.)
                                .background(palette().surface_secondary)
                                .child(tx_list(txs, false))
                                .into_element()
                        }),
                )
                .child(RemoveMint {
                    url: url.clone(),
                    empty: summary.balance_sat == 0,
                })
                .into_element(),
            FutureState::Fulfilled(Err(error)) => notice(error.clone(), NEGATIVE).into_element(),
            _ => loading().into_element(),
        };

        let title = match &*data.state().read() {
            FutureState::Fulfilled(Ok((summary, _, _))) => summary.host.clone(),
            _ => "Mint".to_owned(),
        };

        ScrollView::new()
            .width(Size::fill())
            .height(Size::fill())
            .child(page_header(title, true))
            .child(
                rect()
                    .width(Size::fill())
                    .padding((4., 16., 24., 16.))
                    .child(body),
            )
            .into_element()
    }
}

#[derive(PartialEq)]
struct Header {
    mint: MintSummary,
}

impl Component for Header {
    fn render(&self) -> impl IntoElement {
        let colors = palette();
        let action = |name: &'static str, route: Route| {
            rect()
                .width(Size::flex(1.))
                .padding((16., 4.))
                .center()
                .corner_radius(16.)
                .background(colors.surface_secondary)
                .cursor(CursorIcon::Pointer)
                .on_press(move |_| {
                    let _ = RouterContext::get().push(route.clone());
                })
                .child(
                    label()
                        .font_size(14.)
                        .font_weight(FontWeight::BOLD)
                        .text(name),
                )
        };
        rect()
            .width(Size::fill())
            .spacing(16.)
            .child(
                rect()
                    .width(Size::fill())
                    .spacing(4.)
                    .center()
                    .child(
                        label()
                            .font_size(36.)
                            .font_weight(FontWeight::BOLD)
                            .text(fmt::sats(self.mint.balance_sat)),
                    )
                    .maybe_child(self.mint.name.clone().map(|name| {
                        label()
                            .font_size(14.)
                            .text_align(TextAlign::Center)
                            .text(name)
                    }))
                    .child(
                        label()
                            .font_size(12.)
                            .color(colors.text_secondary)
                            .text(self.mint.url.clone()),
                    ),
            )
            .child(
                rect()
                    .width(Size::fill())
                    .spacing(8.)
                    .child(row([
                        Some(action("Send token", Route::SendToken)),
                        Some(action("Redeem token", Route::ReceiveToken)),
                    ]))
                    .maybe_child(
                        (self.mint.lightning_deposit || self.mint.lightning_withdraw).then(|| {
                            row([
                                self.mint
                                    .lightning_deposit
                                    .then(|| action("Lightning deposit", Route::Deposit)),
                                self.mint
                                    .lightning_withdraw
                                    .then(|| action("Lightning withdraw", Route::Withdraw)),
                            ])
                        }),
                    )
                    .maybe_child(
                        (self.mint.onchain_deposit || self.mint.onchain_withdraw).then(|| {
                            row([
                                self.mint
                                    .onchain_deposit
                                    .then(|| action("Onchain deposit", Route::OnchainDeposit)),
                                self.mint
                                    .onchain_withdraw
                                    .then(|| action("Onchain withdraw", Route::OnchainWithdraw)),
                            ])
                        }),
                    ),
            )
    }
}

/// The routers that connect the mint to others, both ways, as they announce on the relays.
#[derive(PartialEq)]
struct MintRoutes {
    url: String,
}

impl Component for MintRoutes {
    fn render(&self) -> impl IntoElement {
        let engine = use_engine();
        let hops = use_future({
            let url = self.url.clone();
            move || {
                let (engine, url) = (engine.clone(), url.clone());
                async move { engine.mint_hops(&url).await }
            }
        });
        let colors = palette();
        let note = |text: String| {
            label()
                .font_size(13.)
                .color(colors.text_secondary)
                .margin((0., 4.))
                .text(text)
        };
        let body: Element = match &*hops.state().read() {
            // Only mints at the root of their host are on Cassis.
            FutureState::Fulfilled(Ok(None)) => return rect().into_element(),
            FutureState::Fulfilled(Ok(Some(hops))) => {
                let (routers, others) = hops.counts();
                rect()
                    .width(Size::fill())
                    .spacing(8.)
                    .child(note(if routers == 0 {
                        "No router connects this mint yet.".to_owned()
                    } else {
                        format!(
                            "{routers} router{} to {others} other mint{}.",
                            if routers == 1 { "" } else { "s" },
                            if others == 1 { "" } else { "s" },
                        )
                    }))
                    .maybe_child((routers > 0).then(|| {
                        rect()
                            .width(Size::fill())
                            .spacing(8.)
                            .child(hop_group("Pays out to", &hops.outgoing))
                            .child(hop_group("Is paid from", &hops.incoming))
                    }))
                    .into_element()
            }
            FutureState::Fulfilled(Err(error)) => {
                note(format!("Could not read the routes: {error}")).into_element()
            }
            _ => note("Looking for routers…".to_owned()).into_element(),
        };
        rect()
            .width(Size::fill())
            .spacing(8.)
            .child(heading("Routes"))
            .child(body)
            .into_element()
    }
}

/// The hops one way, under what they do for the mint.
fn hop_group(title: &'static str, hops: &[MintHop]) -> Rect {
    let colors = palette();
    rect()
        .width(Size::fill())
        .spacing(6.)
        .child(
            label()
                .font_size(13.)
                .color(colors.text_secondary)
                .margin((0., 4.))
                .text(title),
        )
        .child(if hops.is_empty() {
            card(vec![
                rect().padding((10., 0.)).child(
                    label()
                        .font_size(13.)
                        .color(colors.text_secondary)
                        .text("No router."),
                ),
            ])
        } else {
            card(hops.iter().map(hop_row).collect())
        })
}

/// A hop: the other mint and the fee, then the router and what else it asks.
fn hop_row(hop: &MintHop) -> Rect {
    let colors = palette();
    let mut details = vec![fmt::about(hop.wait_secs)];
    if hop.min_msat > 1000 {
        details.push(format!("min {}", fmt::msat(hop.min_msat)));
    }
    rect()
        .width(Size::fill())
        .padding((10., 0.))
        .spacing(4.)
        .child(
            rect()
                .horizontal()
                .width(Size::fill())
                .content(Content::flex())
                .spacing(8.)
                .child(
                    label()
                        .width(Size::flex(1.))
                        .max_lines(1)
                        .text_overflow(TextOverflow::Ellipsis)
                        .text(hop.other.clone()),
                )
                .child(
                    label()
                        .color(colors.text_secondary)
                        .text(fmt::hop_fee(hop.fee_base_msat, hop.fee_ppm)),
                ),
        )
        .child(
            rect()
                .horizontal()
                .width(Size::fill())
                .content(Content::flex())
                .spacing(6.)
                .cross_align(Alignment::center())
                .child(
                    rect()
                        .width(Size::px(8.))
                        .height(Size::px(8.))
                        .corner_radius(99.)
                        .background(Color::from_hsv(hop.router_hue as f32, 0.55, 0.85)),
                )
                .child(
                    label()
                        .width(Size::flex(1.))
                        .font_size(12.)
                        .color(colors.text_secondary)
                        .max_lines(1)
                        .text_overflow(TextOverflow::Ellipsis)
                        .text(hop.router.clone()),
                )
                .child(
                    label()
                        .font_size(12.)
                        .color(colors.text_secondary)
                        .text(details.join(" · ")),
                ),
        )
}

/// A row of actions, each taking an equal share of the width.
fn row(actions: impl IntoIterator<Item = Option<Rect>>) -> Rect {
    rect()
        .horizontal()
        .width(Size::fill())
        .content(Content::flex())
        .spacing(8.)
        .children(actions.into_iter().flatten().map(IntoElement::into_element))
}

#[derive(PartialEq)]
struct RemoveMint {
    url: String,
    empty: bool,
}

impl Component for RemoveMint {
    fn render(&self) -> impl IntoElement {
        let engine = use_engine();
        let refresh = use_refresh();
        let mut error = use_state(|| None::<String>);
        let url = self.url.clone();
        rect()
            .width(Size::fill())
            .spacing(8.)
            .maybe_child(error.read().clone().map(|e| notice(e, NEGATIVE)))
            .child(
                wide_button(if self.empty {
                    "Remove mint"
                } else {
                    "Remove mint (empty balance first)"
                })
                .flat()
                .enabled(self.empty)
                .on_press(move |_| {
                    let (engine, url) = (engine.clone(), url.clone());
                    spawn(async move {
                        match engine.remove_mint(&url).await {
                            Ok(()) => {
                                bump(refresh);
                                RouterContext::get().go_back();
                            }
                            Err(e) => error.set(Some(e)),
                        }
                    });
                }),
            )
    }
}
