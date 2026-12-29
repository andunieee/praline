use freya::prelude::*;

use crate::{
    engine::{Currency, DEFAULT_RELAYS, TEST_MONEY, normalize_relay},
    screens::GatewaySettings,
    ui::*,
};

#[derive(PartialEq)]
pub struct SettingsScreen;

impl Component for SettingsScreen {
    fn render(&self) -> impl IntoElement {
        let engine = use_engine();
        let mut show_phrase = use_state(|| false);
        let relays = use_state({
            let engine = engine.clone();
            move || engine.relays().join(", ")
        });
        let mut relay_message = use_state(|| None::<Result<String, String>>);
        let mut currency = use_state({
            let engine = engine.clone();
            move || engine.currency()
        });
        let mut currency_error = use_state(|| None::<String>);

        let phrase = if show_phrase() {
            engine.recovery_phrase()
        } else {
            "•••• •••• •••• •••• •••• •••• •••• •••• •••• •••• •••• ••••".to_owned()
        };

        ScrollView::new()
            .width(Size::fill())
            .height(Size::fill())
            .child(page_header("Settings", false))
            .child(
                rect()
                    .width(Size::fill())
                    .padding((4., 16., 24., 16.))
                    .spacing(20.)
                    .child(section(
                        "Fiat currency",
                        rect()
                            .width(Size::fill())
                            .padding((12., 0.))
                            .spacing(10.)
                            .child(
                                rect()
                                    .horizontal()
                                    .content(Content::wrap_spacing(8.))
                                    .spacing(8.)
                                    .children(Currency::ALL.map(|option| {
                                        let engine = engine.clone();
                                        Chip::new()
                                            .cursor(CursorIcon::Pointer)
                                            .selected(currency() == option)
                                            .on_press(move |_| match engine.set_currency(option) {
                                                Ok(()) => {
                                                    currency.set(option);
                                                    currency_error.set(None);
                                                }
                                                Err(e) => currency_error.set(Some(e)),
                                            })
                                            .child(option.code())
                                            .into_element()
                                    })),
                            )
                            .maybe_child(
                                currency_error.read().clone().map(|e| notice(e, NEGATIVE)),
                            ),
                    ))
                    .child(section("Get paid while closed", GatewaySettings))
                    .child(section(
                        "Route relays",
                        rect()
                            .width(Size::fill())
                            .padding((12., 0.))
                            .spacing(10.)
                            .child(
                                Input::new(relays)
                                    .width(Size::fill())
                                    .placeholder("nos.lol, relay.primal.net"),
                            )
                            .maybe_child(relay_message.read().clone().map(|m| match m {
                                Ok(text) => notice(text, POSITIVE),
                                Err(text) => notice(text, NEGATIVE),
                            }))
                            .child(
                                button()
                                    .outline()
                                    .on_press({
                                        let engine = engine.clone();
                                        move |_| {
                                            let list: Vec<String> = relays
                                                .read()
                                                .split(|c: char| {
                                                    c == '\n' || c == ',' || c.is_whitespace()
                                                })
                                                .filter_map(normalize_relay)
                                                .collect();
                                            relay_message.set(Some(
                                                engine
                                                    .set_relays(list)
                                                    .map(|_| "Saved.".to_owned()),
                                            ));
                                        }
                                    })
                                    .child("Save relays"),
                            )
                            .child(
                                button()
                                    .outline()
                                    .on_press({
                                        let mut relays = relays;
                                        move |_| {
                                            relays.set(DEFAULT_RELAYS.join(", "));
                                            relay_message.set(None);
                                        }
                                    })
                                    .child("Reset to defaults"),
                            ),
                    ))
                    .child(section(
                        "Recovery phrase",
                        rect()
                            .width(Size::fill())
                            .padding((12., 0.))
                            .spacing(10.)
                            .child(if show_phrase() {
                                SelectableText::new().span(phrase.clone()).into_element()
                            } else {
                                label().text(phrase.clone()).into_element()
                            })
                            .maybe_child(show_phrase().then(|| CopyWideButton {
                                label: "Copy",
                                text: phrase,
                            }))
                            .child(
                                button()
                                    .outline()
                                    .on_press(move |_| show_phrase.set(!show_phrase()))
                                    .child(if show_phrase() { "Hide" } else { "Show" }),
                            ),
                    ))
                    .child(section(
                        "About this wallet",
                        rect()
                            .width(Size::fill())
                            .maybe_child(TEST_MONEY.then(|| {
                                rect()
                                    .width(Size::fill())
                                    .child(field("Money", "Test sats, worth nothing"))
                                    .child(divider())
                            }))
                            .child(field("Cassis node", engine.node_id()))
                            .child(divider())
                            .child(field("Data", engine.data_dir().display().to_string())),
                    )),
            )
    }
}
