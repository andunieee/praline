use freya::{icons::lucide, prelude::*, router::RouterContext};

use crate::{
    app::Route,
    back::OnBack,
    engine::{AddingStep, MintPreview, MintSuggestion, MintSummary, TEST_MONEY},
    fmt,
    screens::sheet_card,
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
        let adding_mint = use_state(|| None::<AddingMint>);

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
                        el.child(OnBack::new(move || {
                            let mut adding = adding;
                            adding.set(false)
                        }))
                        .child(AddMint {
                            adding,
                            sheet: adding_mint,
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
            .maybe_child(
                adding_mint
                    .read()
                    .as_ref()
                    .map(|mint| overlay(adding_card(mint, adding_mint), adding_mint)),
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
    /// The mint being added, shown over the screen as it goes.
    sheet: State<Option<AddingMint>>,
    /// The URLs of the mints held already, which are not suggested.
    held: Vec<String>,
}

impl Component for AddMint {
    fn render(&self) -> impl IntoElement {
        let engine = use_engine();
        let refresh = use_refresh();
        let url = use_state(String::new);
        let (adding, mut sheet) = (self.adding, self.sheet);
        let mut busy = use_state(|| false);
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
                sheet.set(Some(AddingMint::new(&address)));
                let (progress, steps) = async_channel::unbounded();
                spawn(async move {
                    while let Ok(step) = steps.recv().await {
                        if let Some(mint) = sheet.write().as_mut() {
                            mint.take(step);
                        }
                    }
                });
                let engine = engine.clone();
                let (mut url, mut adding) = (url, adding);
                spawn(async move {
                    let result = engine.add_mint_telling(&address, progress).await;
                    if let Some(mint) = sheet.write().as_mut() {
                        mint.outcome = Some(result.as_ref().map(|_| ()).map_err(Clone::clone));
                    }
                    busy.set(false);
                    if result.is_ok() {
                        url.set(String::new());
                        adding.set(false);
                        bump(refresh);
                    }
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
                .child(
                    wide_button(if busy() { "Adding…" } else { "Add mint" })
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

/// A mint being added, as far as it has come.
#[derive(Clone, PartialEq)]
struct AddingMint {
    /// Where it is reached, which names it until it says more of itself.
    host: String,
    preview: Option<MintPreview>,
    /// The step it is at after it answered.
    step: Option<AddingStep>,
    /// How it ended: added, or why not.
    outcome: Option<Result<(), String>>,
}

impl AddingMint {
    fn new(address: &str) -> Self {
        let host = address
            .split_once("://")
            .map_or(address, |(_, rest)| rest)
            .trim_end_matches('/');
        Self {
            host: host.to_owned(),
            preview: None,
            step: None,
            outcome: None,
        }
    }

    fn take(&mut self, step: AddingStep) {
        match step {
            AddingStep::Info(preview) => self.preview = Some(preview),
            step => self.step = Some(step),
        }
    }

    /// What is being done now.
    fn status(&self) -> String {
        match (&self.step, &self.preview) {
            (Some(AddingStep::Recovering), _) => "Looking for what this wallet held there…".into(),
            (Some(AddingStep::CheckingMoney), _) if TEST_MONEY => {
                "Checking that its sats are test money…".into()
            }
            (Some(AddingStep::CheckingMoney), _) => "Checking that its sats are real…".into(),
            (_, Some(_)) => "Checking that it deals in sats…".into(),
            (_, None) => format!("Connecting to {}…", self.host),
        }
    }
}

/// The mint being added: what it says of itself as it comes, and how far adding it has come.
fn adding_card(mint: &AddingMint, mut sheet: State<Option<AddingMint>>) -> Rect {
    let colors = palette();
    let preview = mint.preview.as_ref();
    let host = preview.map_or(mint.host.as_str(), |p| p.host.as_str());
    let name = preview.and_then(|p| p.name.as_deref());
    let methods = |lightning: bool, onchain: bool| {
        match (lightning, onchain) {
            (true, true) => "Lightning, on-chain",
            (true, false) => "Lightning",
            (false, true) => "On-chain",
            (false, false) => "None",
        }
    };
    let header = rect()
        .horizontal()
        .width(Size::fill())
        .content(Content::flex())
        .spacing(12.)
        .cross_align(Alignment::center())
        .child(avatar(
            preview.and_then(|p| p.icon_url.as_deref()),
            name.unwrap_or(host),
            48.,
        ))
        .child(
            rect()
                .width(Size::flex(1.))
                .spacing(2.)
                .child(
                    label()
                        .font_size(18.)
                        .font_weight(FontWeight::BOLD)
                        .max_lines(1)
                        .text_overflow(TextOverflow::Ellipsis)
                        .text(name.unwrap_or(host).to_owned()),
                )
                .maybe_child(name.map(|_| {
                    label()
                        .font_size(13.)
                        .color(colors.text_secondary)
                        .max_lines(1)
                        .text_overflow(TextOverflow::Ellipsis)
                        .text(host.to_owned())
                })),
        );
    let end = match &mint.outcome {
        None => rect()
            .horizontal()
            .width(Size::fill())
            .content(Content::flex())
            .spacing(10.)
            .cross_align(Alignment::center())
            .child(CircularLoader::new().size(20.))
            .child(
                label()
                    .width(Size::flex(1.))
                    .color(colors.text_secondary)
                    .text(mint.status()),
            ),
        Some(Ok(())) => rect()
            .width(Size::fill())
            .spacing(12.)
            .child(notice("Added.", POSITIVE))
            .child(
                wide_button("Done")
                    .filled()
                    .on_press(move |_| sheet.set(None)),
            ),
        Some(Err(error)) => rect()
            .width(Size::fill())
            .spacing(12.)
            .child(notice(error.clone(), NEGATIVE))
            .child(
                wide_button("Close")
                    .outline()
                    .on_press(move |_| sheet.set(None)),
            ),
    };
    sheet_card()
        .child(header)
        .map(preview, |el, preview| {
            el.maybe_child(preview.description.clone().map(|text| {
                label()
                    .width(Size::fill())
                    .color(colors.text_secondary)
                    .text(text)
            }))
            .maybe_child(preview.motd.clone().map(|motd| notice(motd, ACCENT)))
            .child(
                rect()
                    .width(Size::fill())
                    .child(kv_row(
                        "Deposits",
                        methods(preview.lightning_deposit, preview.onchain_deposit),
                    ))
                    .child(kv_row(
                        "Withdrawals",
                        methods(preview.lightning_withdraw, preview.onchain_withdraw),
                    ))
                    .maybe_child(
                        preview
                            .version
                            .clone()
                            .map(|version| kv_row("Software", version)),
                    ),
            )
        })
        .child(end)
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
