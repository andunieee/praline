use freya::{clipboard::Clipboard, icons::lucide, prelude::*, router::RouterContext};
use freya_cop::CopUri;

use super::home::{AddTile, CARD};
use crate::{
    app::Route,
    engine::store::Contact,
    screens::sheet_card,
    state::{AddingContact, FlowRequest, PendingFlow},
    ui::*,
};

/// How many of the servers opened last are suggested.
const SUGGESTIONS: usize = 12;

/// The servers kept as contacts, a way to add one by its address, and the reusable pages opened
/// last as suggestions to keep.
#[derive(PartialEq)]
pub struct ContactsScreen;

impl Component for ContactsScreen {
    fn render(&self) -> impl IntoElement {
        let engine = use_engine();
        let refresh = use_refresh();
        let adding = use_consume::<AddingContact>().0;
        let editing = use_state(|| None::<Contact>);
        let error = use_state(|| None::<String>);

        let contacts = use_future({
            let engine = engine.clone();
            move || {
                let _ = refresh();
                let engine = engine.clone();
                async move { engine.contacts() }
            }
        });

        let body: Element = match &*contacts.state().read() {
            FutureState::Fulfilled(Err(e)) => notice(e.clone(), NEGATIVE).into_element(),
            FutureState::Fulfilled(Ok(all)) => {
                let (saved, suggested): (Vec<&Contact>, Vec<&Contact>) =
                    all.iter().partition(|c| c.saved);
                let cards = |contacts: Vec<&Contact>, suggested: bool| {
                    contacts
                        .into_iter()
                        .map(|contact| {
                            rect()
                                .key(contact.uri.0.clone())
                                .child(ContactCard {
                                    contact: contact.clone(),
                                    suggested,
                                    editing,
                                    error,
                                })
                                .into_element()
                        })
                        .collect::<Vec<_>>()
                };
                let empty = saved.is_empty();
                let suggestions = cards(suggested.into_iter().take(SUGGESTIONS).collect(), true);

                rect()
                    .width(Size::fill())
                    .spacing(20.)
                    .child(wrap(cards(saved, false)).child(AddTile { adding }))
                    .maybe(empty && !adding(), |el| {
                        el.child(empty_state(
                            "Add a contact by its cop:// address, or keep a suggestion.",
                        ))
                    })
                    .maybe(adding(), |el| el.child(AddContact { adding }))
                    .maybe(!suggestions.is_empty(), |el| {
                        el.child(
                            rect()
                                .width(Size::fill())
                                .spacing(10.)
                                .child(heading("Suggestions"))
                                .child(
                                    label()
                                        .font_size(13.)
                                        .color(palette().text_secondary)
                                        .margin((0., 4.))
                                        .text("The pages you opened last."),
                                )
                                .child(wrap(suggestions)),
                        )
                    })
                    .into_element()
            }
            _ => loading().into_element(),
        };

        ScrollView::new()
            .width(Size::fill())
            .height(Size::fill())
            .child(page_header("Contacts", true))
            .child(
                rect()
                    .width(Size::fill())
                    .padding((4., 16., 24., 16.))
                    .spacing(16.)
                    .maybe_child(error.read().clone().map(|e| notice(e, NEGATIVE)))
                    .child(body),
            )
            .maybe_child(editing.read().clone().map(|contact| {
                overlay(
                    sheet_card().child(EditContact {
                        contact,
                        state: editing,
                    }),
                    editing,
                )
            }))
    }
}

/// Cards side by side, wrapping.
fn wrap(cards: Vec<Element>) -> Rect {
    rect()
        .horizontal()
        .width(Size::fill())
        .content(Content::wrap_spacing(12.))
        .spacing(12.)
        .children(cards)
}

/// A contact, or a suggestion of one, as a small square card that opens its page.
#[derive(PartialEq)]
struct ContactCard {
    contact: Contact,
    /// Only suggested: it can be kept or dismissed, not edited.
    suggested: bool,
    editing: State<Option<Contact>>,
    error: State<Option<String>>,
}

impl Component for ContactCard {
    fn render(&self) -> impl IntoElement {
        let engine = use_engine();
        let refresh = use_refresh();
        let mut pending = use_consume::<PendingFlow>().0;
        let colors = palette();
        let contact = self.contact.clone();
        let (mut editing, mut error) = (self.editing, self.error);
        let name = contact.shown_name();
        let uri = contact.uri.0.clone();

        let actions = if self.suggested {
            let (keep, forget) = (engine.clone(), engine.clone());
            let (keep_uri, forget_uri) = (uri.clone(), uri.clone());
            rect()
                .horizontal()
                .spacing(6.)
                .child(card_action(lucide::user_plus(), move || {
                    let outcome = CopUri::parse(&keep_uri)
                        .map_err(|e| e.to_string())
                        .and_then(|uri| keep.add_contact(&uri));
                    error.set(outcome.err());
                    bump(refresh);
                }))
                .child(card_action(lucide::x(), move || {
                    error.set(forget.forget_contact(&forget_uri).err());
                    bump(refresh);
                }))
        } else {
            let contact = contact.clone();
            rect().child(card_action(lucide::pencil(), move || {
                editing.set(Some(contact.clone()))
            }))
        };

        rect()
            .width(Size::px(CARD))
            .height(Size::px(CARD))
            .padding(14.)
            .corner_radius(18.)
            .background(colors.surface_secondary)
            .main_align(Alignment::space_between())
            .cursor(CursorIcon::Pointer)
            .on_press(move |_| match CopUri::parse(&uri) {
                Ok(uri) => {
                    pending.set(Some(FlowRequest { uri, session: None }));
                    let _ = RouterContext::get().push(Route::Order);
                }
                Err(e) => error.set(Some(e.to_string())),
            })
            .child(
                rect()
                    .horizontal()
                    .width(Size::fill())
                    .main_align(Alignment::space_between())
                    .child(avatar(contact.shown_icon().as_deref(), &name, 38.))
                    .child(actions),
            )
            .child(
                rect()
                    .width(Size::fill())
                    .spacing(2.)
                    .child(
                        label()
                            .font_size(15.)
                            .font_weight(FontWeight::BOLD)
                            .max_lines(1)
                            .text_overflow(TextOverflow::Ellipsis)
                            .text(name),
                    )
                    .maybe_child(contact.shown_description().map(|description| {
                        label()
                            .font_size(12.)
                            .color(colors.text_secondary)
                            .max_lines(2)
                            .text_overflow(TextOverflow::Ellipsis)
                            .text(description)
                    })),
            )
    }
}

/// A small round button on a card, which presses it without opening the card.
fn card_action(svg: Bytes, mut action: impl FnMut() + 'static) -> Rect {
    let colors = palette();
    rect()
        .padding(6.)
        .corner_radius(99.)
        .background(colors.surface_primary)
        .cursor(CursorIcon::Pointer)
        .on_press(move |e: Event<PressEventData>| {
            e.stop_propagation();
            action();
        })
        .child(icon(svg, 16., colors.text_secondary))
}

/// Paste a `cop://` address (or a web address that leads to one) to keep it as a contact.
#[derive(PartialEq)]
struct AddContact {
    adding: State<bool>,
}

impl Component for AddContact {
    fn render(&self) -> impl IntoElement {
        let engine = use_engine();
        let refresh = use_refresh();
        let mut address = use_state(String::new);
        let mut adding = self.adding;
        let mut busy = use_state(|| false);
        let mut error = use_state(|| None::<String>);

        let mut add = {
            let engine = engine.clone();
            move || {
                let text = address.read().trim().to_owned();
                if text.is_empty() || busy() {
                    return;
                }
                busy.set(true);
                error.set(None);
                let engine = engine.clone();
                spawn(async move {
                    let resolved =
                        engine
                            .run(async move {
                                freya_cop::resolve(&text).await.map_err(|e| e.to_string())
                            })
                            .await;
                    match resolved.and_then(|uri| engine.add_contact(&uri)) {
                        Ok(()) => {
                            address.set(String::new());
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
            "Add a contact",
            rect()
                .width(Size::fill())
                .padding((10., 0.))
                .spacing(10.)
                .child(
                    Input::new(address)
                        .width(Size::fill())
                        .placeholder("cop://… · example.com/order")
                        .on_submit({
                            let mut add = add.clone();
                            move |_: String| add()
                        }),
                )
                .maybe_child(error.read().clone().map(|e| notice(e, NEGATIVE)))
                .child(
                    rect()
                        .horizontal()
                        .width(Size::fill())
                        .content(Content::flex())
                        .spacing(8.)
                        .child(
                            button()
                                .width(Size::flex(1.))
                                .outline()
                                .on_press(move |_| {
                                    spawn(async move {
                                        if let Ok(text) = Clipboard::get_text().await {
                                            address.set(text.trim().to_owned());
                                        }
                                    });
                                })
                                .child("Paste"),
                        )
                        .child(
                            button()
                                .width(Size::flex(2.))
                                .filled()
                                .enabled(!busy() && !address.read().trim().is_empty())
                                .on_press(move |_| add())
                                .child(if busy() { "Adding…" } else { "Add contact" }),
                        ),
                ),
        )
    }
}

/// What the user calls a contact, over what it says of itself: each can go back to the
/// contact's own.
#[derive(PartialEq)]
struct EditContact {
    contact: Contact,
    state: State<Option<Contact>>,
}

impl Component for EditContact {
    fn render(&self) -> impl IntoElement {
        let engine = use_engine();
        let refresh = use_refresh();
        let colors = palette();
        let contact = self.contact.clone();
        let mut state = self.state;
        let name = use_state({
            let contact = contact.clone();
            move || contact.shown_name()
        });
        let description = use_state({
            let contact = contact.clone();
            move || contact.shown_description().unwrap_or_default()
        });
        let show_icon = use_state(|| !contact.hide_icon);
        let mut error = use_state(|| None::<String>);

        let default_name = contact.default_name();
        let default_description = contact.default_description().unwrap_or_default();
        let their_icon = contact.icon.clone().filter(|i| !i.trim().is_empty());
        let typed_name = name.read().trim().to_owned();
        let shown_name = if typed_name.is_empty() {
            default_name.clone()
        } else {
            typed_name
        };

        let save = {
            let (engine, uri) = (engine.clone(), contact.uri.0.clone());
            let (default_name, default_description) =
                (default_name.clone(), default_description.clone());
            move |_| {
                let typed = name.read().trim().to_owned();
                let own_name = (!typed.is_empty() && typed != default_name).then_some(typed);
                let typed = description.read().trim().to_owned();
                let own_description = (typed != default_description).then_some(typed);
                match engine.edit_contact(&uri, own_name, own_description, !show_icon()) {
                    Ok(()) => {
                        bump(refresh);
                        state.set(None);
                    }
                    Err(e) => error.set(Some(e)),
                }
            }
        };
        let forget = {
            let (engine, uri) = (engine.clone(), contact.uri.0.clone());
            move |_| match engine.forget_contact(&uri) {
                Ok(()) => {
                    bump(refresh);
                    state.set(None);
                }
                Err(e) => error.set(Some(e)),
            }
        };

        let caption = |text: &'static str| {
            label()
                .font_size(13.)
                .color(colors.text_secondary)
                .text(text)
        };
        // A field's caption, with a way back to the contact's own value once it differs.
        let field_head = |text: &'static str, mut value: State<String>, default: String| {
            let changed = value.read().trim() != default;
            rect()
                .horizontal()
                .width(Size::fill())
                .main_align(Alignment::space_between())
                .cross_align(Alignment::center())
                .child(caption(text))
                .maybe(changed, |el| {
                    el.child(
                        rect()
                            .horizontal()
                            .spacing(4.)
                            .cross_align(Alignment::center())
                            .cursor(CursorIcon::Pointer)
                            .on_press(move |_| value.set(default.clone()))
                            .child(icon(lucide::rotate_ccw(), 13., ACCENT))
                            .child(label().font_size(13.).color(ACCENT).text("Their own")),
                    )
                })
        };

        rect()
            .width(Size::fill())
            .spacing(14.)
            .child(
                rect()
                    .horizontal()
                    .width(Size::fill())
                    .spacing(12.)
                    .cross_align(Alignment::center())
                    .child(avatar(
                        their_icon.as_deref().filter(|_| show_icon()),
                        &shown_name,
                        52.,
                    ))
                    .child(
                        rect()
                            .width(Size::flex(1.))
                            .child(
                                label()
                                    .font_size(18.)
                                    .font_weight(FontWeight::BOLD)
                                    .max_lines(1)
                                    .text_overflow(TextOverflow::Ellipsis)
                                    .text(shown_name.clone()),
                            )
                            .child(
                                label()
                                    .font_size(12.)
                                    .color(colors.text_secondary)
                                    .max_lines(1)
                                    .text(format!(
                                        "Server {}",
                                        crate::fmt::short(&contact.endpoint())
                                    )),
                            ),
                    ),
            )
            .child(
                rect()
                    .width(Size::fill())
                    .spacing(6.)
                    .child(field_head("Name", name, default_name.clone()))
                    .child(
                        Input::new(name)
                            .width(Size::fill())
                            .placeholder(default_name.clone()),
                    ),
            )
            .child(
                rect()
                    .width(Size::fill())
                    .spacing(6.)
                    .child(field_head(
                        "Description",
                        description,
                        default_description.clone(),
                    ))
                    .child(
                        Input::new(description)
                            .width(Size::fill())
                            .placeholder("No description"),
                    ),
            )
            .maybe(their_icon.is_some(), |el| {
                el.child(
                    rect()
                        .horizontal()
                        .width(Size::fill())
                        .main_align(Alignment::space_between())
                        .cross_align(Alignment::center())
                        .child(label().text("Show their picture"))
                        .child(Switch::new(show_icon)),
                )
            })
            .maybe_child(error.read().clone().map(|e| notice(e, NEGATIVE)))
            .child(action_rows(vec![
                wide_button("Save").filled().on_press(save).into_element(),
                wide_button("Cancel")
                    .flat()
                    .on_press(move |_| state.set(None))
                    .into_element(),
            ]))
            .child(
                rect()
                    .width(Size::fill())
                    .padding(10.)
                    .center()
                    .cursor(CursorIcon::Pointer)
                    .on_press(forget)
                    .child(label().color(NEGATIVE).text("Remove contact")),
            )
    }
}
