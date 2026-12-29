use std::time::Duration;

use freya::{icons::lucide, prelude::*, router::RouterContext};
use freya_cop::CopUri;

use crate::{
    app::Route,
    engine::{
        Asked, GatewayAccount, Providers, SUGGESTED_GATEWAY, SUGGESTED_PREIMAGE_SERVER,
        gateway_link, sats_at, store::unix_now,
    },
    fmt, keypad,
    state::{FlowRequest, PendingFlow},
    ui::*,
};

fn note(text: impl Into<String>) -> Paragraph {
    paragraph()
        .width(Size::fill())
        .font_size(12.)
        .color(palette().text_secondary)
        .span(text.into())
}

fn span_text(secs: u64) -> String {
    match secs / 86_400 {
        0 => format!("{} hours", secs / 3600),
        1 => "1 day".to_owned(),
        days => format!("{days} days"),
    }
}

/// Signing up with a gateway and its preimage servers, in the settings.
#[derive(PartialEq)]
pub struct GatewaySettings;

impl Component for GatewaySettings {
    fn render(&self) -> impl IntoElement {
        let engine = use_engine();
        let mut account = use_state({
            let engine = engine.clone();
            move || engine.gateway_account()
        });
        let mut editing = use_state(|| false);
        let typed = account.peek().as_ref().map(|a| a.providers.clone());
        let mut gateway = use_state({
            let typed = typed.clone();
            move || typed.map_or_else(|| SUGGESTED_GATEWAY.to_owned(), |t| t.gateway)
        });
        let mut first = use_state({
            let typed = typed.clone();
            move || {
                typed
                    .and_then(|t| t.preimage_servers.first().cloned())
                    .unwrap_or_else(|| SUGGESTED_PREIMAGE_SERVER.to_owned())
            }
        });
        let mut second = use_state(move || {
            typed
                .and_then(|t| t.preimage_servers.get(1).cloned())
                .unwrap_or_default()
        });
        let mut busy = use_state(|| false);
        let mut error = use_state(|| None::<String>);
        let mut pending = use_consume::<PendingFlow>().0;

        let failure = error.read().clone().map(|e| notice(e, NEGATIVE));
        let current = account.read().clone();
        if let Some(current) = current.filter(|_| !editing()) {
            let management = current.management.clone();
            let leave = {
                let engine = engine.clone();
                move |_| {
                    if busy() {
                        return;
                    }
                    busy.set(true);
                    let engine = engine.clone();
                    spawn(async move {
                        match engine.leave_gateway().await {
                            Ok(()) => {
                                error.set(None);
                                account.set(None);
                            }
                            Err(e) => error.set(Some(e)),
                        }
                        busy.set(false);
                    });
                }
            };
            return rect()
                .width(Size::fill())
                .padding((0., 0., 12., 0.))
                .spacing(10.)
                .child(field("Gateway", current.providers.gateway.clone()))
                .child(divider())
                .child(field(
                    "Preimage servers",
                    current.providers.preimage_servers.join(", "),
                ))
                .child(divider())
                .child(field("Paid on", current.networks.join(", ")))
                .child(note(format!(
                    "Open the wallet within {} of being paid: after that the gateway could take the \
                     payment back.",
                    span_text(current.max_offline_secs)
                )))
                .maybe_child(failure)
                .map(management, |el, link| match CopUri::parse(&link) {
                    Ok(uri) => el.child(
                        button()
                            .outline()
                            .on_press(move |_| {
                                pending.set(Some(FlowRequest {
                                    uri: uri.clone(),
                                    session: None,
                                }));
                                let _ = RouterContext::get().push(Route::Order);
                            })
                            .child("Manage the account"),
                    ),
                    Err(_) => el.child(CopyWideButton {
                        label: "Copy the private management link",
                        text: link,
                    }),
                })
                .child(
                    button()
                        .outline()
                        .on_press(move |_| editing.set(true))
                        .child("Change servers"),
                )
                .child(
                    button()
                        .outline()
                        .enabled(!busy())
                        .on_press(leave)
                        .child(if busy() { "Leaving…" } else { "Leave" }),
                );
        }

        let register = move |_| {
            if busy() {
                return;
            }
            let typed = |state: State<String>| state.peek().trim().to_owned();
            let providers = Providers {
                gateway: typed(gateway),
                preimage_servers: [typed(first), typed(second)]
                    .into_iter()
                    .filter(|server| !server.is_empty())
                    .collect(),
            };
            busy.set(true);
            error.set(None);
            let engine = engine.clone();
            spawn(async move {
                match engine.register_gateway(providers).await {
                    Ok(()) => {
                        account.set(engine.gateway_account());
                        editing.set(false);
                    }
                    Err(e) => error.set(Some(e)),
                }
                busy.set(false);
            });
        };
        let input = |title: &'static str, state: State<String>, placeholder: &'static str| {
            rect()
                .width(Size::fill())
                .spacing(4.)
                .child(note(title))
                .child(
                    Input::new(state)
                        .width(Size::fill())
                        .placeholder(placeholder),
                )
        };
        rect()
            .width(Size::fill())
            .padding((12., 0.))
            .spacing(10.)
            .child(note(
                "A gateway takes payments while this wallet is closed, and preimage servers check \
                 that it hands them over. With two, it takes both to cheat you.",
            ))
            .child(input("Gateway", gateway, SUGGESTED_GATEWAY))
            .child(input("Preimage server", first, SUGGESTED_PREIMAGE_SERVER))
            .child(input(
                "Second preimage server (optional)",
                second,
                "A web address or a key",
            ))
            .maybe_child(failure)
            .child(
                button()
                    .filled()
                    .enabled(!busy() && !gateway.read().trim().is_empty())
                    .on_press(register)
                    .child(if busy() { "Registering…" } else { "Register" }),
            )
            .child(
                button()
                    .outline()
                    .on_press(move |_| {
                        gateway.set(SUGGESTED_GATEWAY.to_owned());
                        first.set(SUGGESTED_PREIMAGE_SERVER.to_owned());
                        second.set(String::new());
                    })
                    .child("Use the suggested ones"),
            )
            .maybe_child(editing().then(|| {
                button()
                    .flat()
                    .on_press(move |_| {
                        editing.set(false);
                        error.set(None);
                    })
                    .child("Cancel")
            }))
    }
}

/// The link of the user's page at the gateway, which works while the wallet is closed.
#[derive(PartialEq)]
pub struct GatewayReceive {
    pub account: GatewayAccount,
    /// The codes of the currencies the gateway converts from.
    pub fiat: Vec<String>,
}

impl Component for GatewayReceive {
    fn render(&self) -> impl IntoElement {
        let engine = use_engine();
        let refresh = use_refresh();
        let currency = engine.currency();
        let amount = use_state(|| 0u64);
        let in_fiat = use_state(|| false);
        let fiat_text = use_state(String::new);
        let memo = use_state(String::new);
        let mut since = use_state(unix_now);
        let mut received = use_state(|| None::<u64>);

        use_future({
            let engine = engine.clone();
            move || {
                let (engine, since) = (engine.clone(), since());
                async move {
                    loop {
                        if let Ok(sats @ 1..) = engine.redeem_offline(since).await {
                            bump(refresh);
                            received.set(Some(sats));
                            return;
                        }
                        async_io::Timer::after(Duration::from_secs(5)).await;
                    }
                }
            }
        });
        let price = use_future({
            let engine = engine.clone();
            move || {
                let (engine, wanted) = (engine.clone(), in_fiat());
                async move {
                    match wanted {
                        true => engine.price(currency).await.ok(),
                        false => None,
                    }
                }
            }
        });

        if let Some(sats) = received() {
            return rect()
                .width(Size::fill())
                .padding((24., 0.))
                .spacing(14.)
                .center()
                .child(icon_badge(lucide::check(), 72., Color::WHITE, POSITIVE))
                .child(
                    label()
                        .font_size(24.)
                        .font_weight(FontWeight::BOLD)
                        .text(format!("Received {}", fmt::sats(sats))),
                )
                .child(wide_button("Done").filled().on_press(move |_| {
                    since.set(unix_now() + 1);
                    received.set(None);
                }));
        }

        let value = keypad::fiat(&fiat_text.read(), currency);
        let written = format!("{value:.0$}", currency.decimals());
        let code = currency.code();
        let asked = match (in_fiat(), amount()) {
            (true, _) if value > 0. => Asked::Fiat(&written, code),
            (true, _) => Asked::PayerChooses(Some(code)),
            (false, 0) => Asked::PayerChooses(None),
            (false, sats) => Asked::Sats(sats),
        };
        let approx = match &*price.state().read() {
            FutureState::Fulfilled(Some(price)) if in_fiat() => sats_at(value, *price),
            _ => None,
        };
        let description = memo.read().trim().to_owned();
        let description = (!description.is_empty()).then_some(description.as_str());

        rect()
            .width(Size::fill())
            .spacing(16.)
            .child(QrCard {
                data: gateway_link(&self.account.portal, asked, description),
            })
            .child(note(format!(
                "Works while this wallet is closed. Open it within {} of being paid.",
                span_text(self.account.max_offline_secs)
            )))
            .child(AmountKeypad {
                amount,
                presets: &[],
                variable: true,
                fiat: self.fiat.iter().any(|c| c == code).then_some(FiatAmount {
                    currency,
                    text: fiat_text,
                    on: in_fiat,
                }),
            })
            .maybe_child(approx.map(|sats| {
                note(format!("≈ {}, converted by the gateway", fmt::sats(sats)))
                    .text_align(TextAlign::Center)
            }))
            .child(
                Input::new(memo)
                    .width(Size::fill())
                    .placeholder("Description (optional)"),
            )
    }
}
