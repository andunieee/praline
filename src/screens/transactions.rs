use freya::{icons::lucide, prelude::*, router::RouterContext};

use crate::{app::Route, ui::*};

#[derive(PartialEq)]
pub struct TransactionsScreen;

impl Component for TransactionsScreen {
    fn render(&self) -> impl IntoElement {
        let engine = use_engine();
        let refresh = use_refresh();
        let search = use_state(String::new);
        let txs = use_future({
            let engine = engine.clone();
            move || {
                let _ = refresh();
                let engine = engine.clone();
                async move { engine.transactions(None).await }
            }
        });
        let colors = palette();

        let body: Element = match &*txs.state().read() {
            FutureState::Fulfilled(Ok(list)) if list.is_empty() => {
                empty_state("No transactions yet.").into_element()
            }
            FutureState::Fulfilled(Ok(list)) => {
                let query = search.read().trim().to_owned();
                let found: Vec<_> = list
                    .iter()
                    .filter(|tx| tx.matches(&query))
                    .cloned()
                    .collect();
                if found.is_empty() {
                    empty_state("Nothing matches the search.").into_element()
                } else {
                    rect()
                        .width(Size::fill())
                        .padding((4., 14.))
                        .corner_radius(16.)
                        .background(colors.surface_secondary)
                        .child(tx_list(&found, true))
                        .into_element()
                }
            }
            FutureState::Fulfilled(Err(error)) => notice(error.clone(), NEGATIVE).into_element(),
            _ => loading().into_element(),
        };

        // A new one starts where payments are made and asked for.
        let new = rect()
            .horizontal()
            .padding((6., 12.))
            .spacing(4.)
            .corner_radius(99.)
            .cross_align(Alignment::center())
            .background(ACCENT.with_a(36))
            .cursor(CursorIcon::Pointer)
            .on_press(|_| {
                let _ = RouterContext::get().replace(Route::Scan);
            })
            .child(icon(lucide::plus(), 16., ACCENT))
            .child(
                label()
                    .font_size(14.)
                    .font_weight(FontWeight::BOLD)
                    .color(ACCENT)
                    .text("New"),
            );

        ScrollView::new()
            .width(Size::fill())
            .height(Size::fill())
            .child(
                page_header("Activity", false)
                    .child(rect().width(Size::flex(1.)))
                    .child(new),
            )
            .child(
                rect()
                    .width(Size::fill())
                    .padding((4., 16., 24., 16.))
                    .spacing(16.)
                    .child(
                        Input::new(search)
                            .width(Size::fill())
                            .leading(icon(lucide::search(), 18., colors.text_secondary))
                            .placeholder("Search activity"),
                    )
                    .child(body),
            )
    }
}
