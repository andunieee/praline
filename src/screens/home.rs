use freya::{icons::lucide, prelude::*, router::RouterContext};

use crate::{
    app::Route,
    engine::{MintSuggestion, MintSummary},
    fmt,
    state::SelectedMint,
    ui::*,
};

#[derive(PartialEq)]
pub struct HomeScreen;

impl Component for HomeScreen {
    fn render(&self) -> impl IntoElement {
        let engine = use_engine();
        let refresh = use_refresh();
        let adding = use_state(|| false);

        // The last mints loaded, kept while they load again so the cards stay mounted.
        let mut last_held = use_state(|| None);
        let mints = use_future({
            let engine = engine.clone();
            move || {
                let _ = refresh();
                let engine = engine.clone();
                async move {
                    let held = engine.mints().await;
                    if let Ok(held) = &held {
                        last_held.set(Some(held.clone()));
                    }
                    held
                }
            }
        });

        let body: Element = match (&*mints.state().read(), &*last_held.read()) {
            (FutureState::Fulfilled(Err(error)), _) => {
                notice(error.clone(), NEGATIVE).into_element()
            }
            (_, Some(list)) => {
                let order: Vec<String> = list.iter().map(|m| m.url.clone()).collect();
                rect()
                    .width(Size::fill())
                    .spacing(24.)
                    .child(
                        rect()
                            .horizontal()
                            .width(Size::fill())
                            .content(Content::wrap_spacing(12.))
                            .spacing(12.)
                            .children(list.iter().map(|mint| {
                                rect()
                                    .key(mint.url.clone())
                                    .child(MintCard {
                                        mint: mint.clone(),
                                        order: order.clone(),
                                    })
                                    .into_element()
                            }))
                            .child(AddTile { adding }),
                    )
                    .maybe(list.is_empty(), |el| {
                        el.child(empty_state("No mints added yet."))
                    })
                    .maybe(adding(), |el| {
                        el.child(AddMint {
                            adding,
                            held: order.clone(),
                        })
                    })
                    .into_element()
            }
            _ => loading().into_element(),
        };

        ScrollView::new()
            .width(Size::fill())
            .height(Size::fill())
            .child(
                rect()
                    .width(Size::fill())
                    .padding((0., 16., 24., 16.))
                    .spacing(20.)
                    .child(top_bar())
                    .child(body),
            )
    }
}

fn top_bar() -> Rect {
    rect().width(Size::fill()).padding((14., 0., 0., 0.)).child(
        label()
            .font_size(22.)
            .font_weight(FontWeight::BOLD)
            .text("Mints"),
    )
}

pub(crate) const CARD: f32 = 148.;

/// A mint being dragged to another place in the list, by URL.
#[derive(Clone, PartialEq)]
struct DraggedMint(String);

/// `order` with `dragged` moved to where `target` is.
fn moved(order: &[String], dragged: &str, target: &str) -> Vec<String> {
    let mut order = order.to_vec();
    let (Some(from), Some(to)) = (
        order.iter().position(|u| u == dragged),
        order.iter().position(|u| u == target),
    ) else {
        return order;
    };
    let url = order.remove(from);
    order.insert(to, url);
    order
}

/// A mint as a small square card, so they sit side by side and wrap. Dropping another card on it
/// moves that one to its place.
#[derive(PartialEq)]
struct MintCard {
    mint: MintSummary,
    /// The URLs of the mints as they are listed.
    order: Vec<String>,
}

impl Component for MintCard {
    fn render(&self) -> impl IntoElement {
        let colors = palette();
        let engine = use_engine();
        let refresh = use_refresh();
        let selected = use_consume::<SelectedMint>().0;
        let mut over = use_state(|| false);
        let mint = self.mint.clone();
        let url = mint.url.clone();

        let on_drop = {
            let (order, target) = (self.order.clone(), url.clone());
            move |DraggedMint(dragged): DraggedMint| {
                over.set(false);
                if dragged == target {
                    return;
                }
                if engine
                    .set_mint_order(&moved(&order, &dragged, &target))
                    .is_ok()
                {
                    bump(refresh);
                }
            }
        };

        let face = |background: Color| {
            rect()
                .width(Size::px(CARD))
                .height(Size::px(CARD))
                .padding(14.)
                .corner_radius(18.)
                .background(background)
                .main_align(Alignment::space_between())
                .child(icon(lucide::landmark(), 22., ACCENT))
                .child(
                    rect()
                        .width(Size::fill())
                        .spacing(2.)
                        .child(
                            label()
                                .font_size(20.)
                                .font_weight(FontWeight::BOLD)
                                .max_lines(1)
                                .text(fmt::sats(mint.balance_sat)),
                        )
                        .child(
                            label()
                                .font_size(13.)
                                .font_weight(FontWeight::BOLD)
                                .max_lines(1)
                                .text_overflow(TextOverflow::Ellipsis)
                                .text(mint.host.clone()),
                        )
                        .maybe_child(mint.name.clone().map(|name| {
                            label()
                                .font_size(12.)
                                .color(colors.text_secondary)
                                .max_lines(1)
                                .text_overflow(TextOverflow::Ellipsis)
                                .text(name)
                        })),
                )
        };

        DropZone::new(on_drop)
            .on_drag_over(move |entered: bool| over.set(entered))
            .child(
                DragZone::new(DraggedMint(url.clone()))
                    .drag_element(face(colors.surface_primary))
                    .child(
                        face(colors.surface_secondary)
                            .maybe(over(), |el| {
                                el.border(
                                    Border::new()
                                        .fill(ACCENT)
                                        .width(2.)
                                        .alignment(BorderAlignment::Inner),
                                )
                            })
                            .cursor(CursorIcon::Pointer)
                            .on_press({
                                let mut selected = selected;
                                move |_| {
                                    selected.set(Some(url.clone()));
                                    let _ = RouterContext::get().push(Route::Mint);
                                }
                            }),
                    ),
            )
    }
}

#[derive(PartialEq)]
pub(crate) struct AddTile {
    pub adding: State<bool>,
}

impl Component for AddTile {
    fn render(&self) -> impl IntoElement {
        let colors = palette();
        let mut adding = self.adding;
        rect()
            .width(Size::px(CARD))
            .height(Size::px(CARD))
            .corner_radius(18.)
            .border(
                Border::new()
                    .fill(colors.border)
                    .width(1.)
                    .alignment(BorderAlignment::Inner),
            )
            .center()
            .cursor(CursorIcon::Pointer)
            .on_press(move |_| adding.set(!adding()))
            .child(icon(
                if adding() {
                    lucide::x()
                } else {
                    lucide::plus()
                },
                26.,
                colors.text_secondary,
            ))
    }
}

#[derive(PartialEq)]
struct AddMint {
    adding: State<bool>,
    /// The URLs of the mints held already, which are not suggested.
    held: Vec<String>,
}

impl Component for AddMint {
    fn render(&self) -> impl IntoElement {
        let engine = use_engine();
        let refresh = use_refresh();
        let url = use_state(String::new);
        let adding = self.adding;
        let mut busy = use_state(|| false);
        let mut error = use_state(|| None::<String>);
        let suggestions = use_future({
            let engine = engine.clone();
            move || {
                let engine = engine.clone();
                async move { engine.mint_suggestions().await }
            }
        });

        let add = {
            let engine = engine.clone();
            move |address: String| {
                let address = address.trim().to_owned();
                if address.is_empty() || busy() {
                    return;
                }
                busy.set(true);
                error.set(None);
                let engine = engine.clone();
                let (mut url, mut adding) = (url, adding);
                spawn(async move {
                    match engine.add_mint(&address).await {
                        Ok(_) => {
                            url.set(String::new());
                            adding.set(false);
                            bump(refresh);
                        }
                        Err(e) => error.set(Some(e)),
                    }
                    busy.set(false);
                });
            }
        };

        section(
            "Add mint",
            rect()
                .width(Size::fill())
                .padding((10., 0.))
                .spacing(10.)
                .child(
                    Input::new(url)
                        .width(Size::fill())
                        .placeholder("mint.example.com")
                        .on_submit({
                            let mut add = add.clone();
                            move |_: String| add(url.read().clone())
                        }),
                )
                .maybe_child(error.read().clone().map(|e| notice(e, NEGATIVE)))
                .child(
                    wide_button(if busy() { "Connecting…" } else { "Add mint" })
                        .filled()
                        .enabled(!busy() && !url.read().trim().is_empty())
                        .on_press({
                            let mut add = add.clone();
                            move |_| add(url.read().clone())
                        }),
                )
                .maybe_child(match &*suggestions.state().read() {
                    FutureState::Fulfilled(Ok(suggested)) => {
                        // Narrowed down to what is typed, if it is not one of them already.
                        let typed = url.read().trim().to_lowercase();
                        let shown: Vec<MintSuggestion> = suggested
                            .iter()
                            .filter(|mint| !self.held.contains(&mint.url))
                            .filter(|mint| {
                                let words =
                                    format!("{} {}", mint.url, mint.name.as_deref().unwrap_or(""));
                                words.to_lowercase().contains(&typed)
                            })
                            .cloned()
                            .collect();
                        (!shown.is_empty()).then(|| suggestion_list(shown, add.clone()))
                    }
                    FutureState::Fulfilled(Err(_)) => None,
                    _ => Some(
                        label()
                            .font_size(13.)
                            .color(palette().text_secondary)
                            .text("Looking for mints to suggest…")
                            .into(),
                    ),
                }),
        )
    }
}

/// The mints suggested to add, each added as it is pressed.
fn suggestion_list(
    mints: Vec<MintSuggestion>,
    add: impl FnMut(String) + Clone + 'static,
) -> Element {
    let colors = palette();
    rect()
        .width(Size::fill())
        .spacing(6.)
        .child(
            label()
                .font_size(13.)
                .color(colors.text_secondary)
                .text("Suggested"),
        )
        .children(mints.into_iter().map(|mint| {
            let title = mint.title();
            let mut add = add.clone();
            rect()
                .key(mint.url.clone())
                .horizontal()
                .content(Content::flex())
                .width(Size::fill())
                .padding((10., 12.))
                .spacing(10.)
                .cross_align(Alignment::center())
                .corner_radius(12.)
                .background(colors.surface_tertiary)
                .cursor(CursorIcon::Pointer)
                .on_press(move |_| add(mint.url.clone()))
                .child(
                    label()
                        .width(Size::flex(1.))
                        .max_lines(1)
                        .text_overflow(TextOverflow::Ellipsis)
                        .text(title),
                )
                .child(icon(lucide::plus(), 18., colors.text_secondary))
                .into_element()
        }))
        .into_element()
}

#[cfg(test)]
mod tests {
    use super::moved;

    #[test]
    fn a_dropped_mint_takes_the_place_of_the_one_it_is_dropped_on() {
        let order: Vec<String> = ["a", "b", "c", "d"].map(String::from).to_vec();
        assert_eq!(moved(&order, "a", "c"), ["b", "c", "a", "d"]);
        assert_eq!(moved(&order, "d", "b"), ["a", "d", "b", "c"]);
        assert_eq!(moved(&order, "x", "b"), order);
    }
}
