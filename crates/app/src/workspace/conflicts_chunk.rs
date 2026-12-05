//! One conflict chunk of the merge panel: Yours | Theirs cards that are picked by a
//! click, tinted per side, plus "keep both" choices.

use gpui_kit::component::button::{Button, ButtonCustomVariant, ButtonVariants as _};
use gpui_kit::component::{ActiveTheme as _, Sizable as _, h_flex, v_flex};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::*;
use vcs::{ConflictChunk, Resolution, Side};

use super::Workspace;
use crate::style::lucide;

/// Whether `choice` keeps the text of `side`.
fn keeps(choice: Option<Resolution>, side: Side) -> bool {
    matches!(
        (choice, side),
        (Some(Resolution::Ours), Side::Ours)
            | (Some(Resolution::Theirs), Side::Theirs)
            | (Some(Resolution::OursThenTheirs | Resolution::TheirsThenOurs), _)
    )
}

/// A button filled with a light `tint`, so the choice stands out from the code.
pub(super) fn tinted_button(id: impl Into<ElementId>, tint: Hsla, cx: &App) -> Button {
    Button::new(id).outline().custom(
        ButtonCustomVariant::new(cx)
            .color(tint)
            .foreground(tint)
            .hover(tint.opacity(0.28))
            .active(tint.opacity(0.4)),
    )
}

struct SideView<'a> {
    side: Side,
    title: &'static str,
    label: &'a str,
    text: &'a str,
    tint: Hsla,
}

impl Workspace {
    pub(super) fn render_chunk(
        &self,
        ix: usize,
        total: usize,
        chunk: &ConflictChunk,
        choice: Option<Resolution>,
        titles: (&'static str, &'static str),
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let (ours_label, theirs_label) = chunk.labels();
        let (primary, green) = (cx.theme().primary, cx.theme().green);
        let ours = SideView {
            side: Side::Ours,
            title: titles.0,
            label: ours_label,
            text: &chunk.ours,
            tint: primary,
        };
        let theirs = SideView {
            side: Side::Theirs,
            title: titles.1,
            label: theirs_label,
            text: &chunk.theirs,
            tint: green,
        };
        let sides = [
            self.render_chunk_side(ix, ours, choice, cx),
            self.render_chunk_side(ix, theirs, choice, cx),
        ];
        let theme = cx.theme();
        let resolved = choice.is_some();
        let status_color = if resolved { theme.green } else { theme.warning };
        let status = h_flex()
            .gap_1()
            .text_xs()
            .text_color(status_color)
            .child(
                lucide(if resolved { "circle-check" } else { "circle-alert" })
                    .size_3p5()
                    .text_color(status_color),
            )
            .child(match choice {
                None => "Choose a version to keep",
                Some(Resolution::Ours) => "Keeping yours",
                Some(Resolution::Theirs) => "Keeping theirs",
                Some(Resolution::OursThenTheirs) => "Keeping both, yours first",
                Some(Resolution::TheirsThenOurs) => "Keeping both, theirs first",
            });
        let both = |id: &'static str, label: &'static str, resolution: Resolution| {
            let chosen = choice == Some(resolution);
            Button::new((id, ix))
                .xsmall()
                .ghost()
                .when(chosen, |b| b.icon(lucide("undo-2")))
                .label(if chosen { "Undo" } else { label })
                .on_click(cx.listener(move |ws, _, _, cx| ws.choose_resolution(ix, resolution, cx)))
        };
        v_flex()
            .id(("conflict-chunk", ix))
            .gap_1p5()
            .p_2()
            .rounded(theme.radius)
            .border_1()
            .border_color(status_color.opacity(if resolved { 0.35 } else { 0.6 }))
            .bg(status_color.opacity(0.04))
            .child(
                h_flex()
                    .gap_2()
                    .text_xs()
                    .child(
                        div()
                            .text_color(theme.muted_foreground)
                            .child(format!("Conflict {} of {total}", ix + 1)),
                    )
                    .child(status),
            )
            .child(h_flex().items_start().gap_2().children(sides))
            .child(
                h_flex()
                    .gap_1()
                    .text_xs()
                    .text_color(theme.muted_foreground)
                    .child("Keep both:")
                    .child(both(
                        "both-ours-first",
                        "Yours, then theirs",
                        Resolution::OursThenTheirs,
                    ))
                    .child(both(
                        "both-theirs-first",
                        "Theirs, then yours",
                        Resolution::TheirsThenOurs,
                    )),
            )
            .into_any_element()
    }

    /// A side's card: clicking anywhere on it (or its button) keeps that side.
    fn render_chunk_side(
        &self,
        ix: usize,
        view: SideView,
        choice: Option<Resolution>,
        cx: &mut Context<Self>,
    ) -> Stateful<Div> {
        let theme = cx.theme();
        let SideView {
            side,
            title,
            label,
            text,
            tint,
        } = view;
        let key = ix * 2 + usize::from(side == Side::Theirs);
        let kept = keeps(choice, side);
        let dropped = choice.is_some() && !kept;
        let resolution = if side == Side::Ours {
            Resolution::Ours
        } else {
            Resolution::Theirs
        };
        let chosen = choice == Some(resolution);
        let short = if side == Side::Ours { "Yours" } else { "Theirs" };
        let button = if chosen {
            Button::new(("take", key))
                .xsmall()
                .ghost()
                .icon(lucide("undo-2"))
                .label("Undo")
                .tooltip("Clear the choice for this conflict")
        } else {
            tinted_button(("take", key), tint, cx)
                .xsmall()
                .icon(lucide("check"))
                .label(format!("Keep {short}"))
        };
        v_flex()
            .id(("chunk-side", key))
            .flex_1()
            .min_w_0()
            .rounded(theme.radius)
            .border_1()
            .border_color(if kept { tint } else { tint.opacity(0.35) })
            .bg(tint.opacity(if kept {
                0.14
            } else if dropped {
                0.02
            } else {
                0.07
            }))
            .when(kept, |el| el.shadow(crate::style::glow(tint, 0.5)))
            .when(dropped, |el| el.opacity(0.45))
            // Only an undecided (or other) side is clickable: clicking the kept card
            // would fight its own Undo button, whose click bubbles up to the card.
            .when(!chosen, |el| {
                el.cursor_pointer()
                    .hover(move |s| s.border_color(tint).bg(tint.opacity(0.12)))
                    .on_click(cx.listener(move |ws, _, _, cx| ws.set_resolution(ix, resolution, cx)))
            })
            .child(
                h_flex()
                    .px_2()
                    .py_1()
                    .gap_2()
                    .text_xs()
                    .border_b_1()
                    .border_color(tint.opacity(0.25))
                    .when(kept, |el| el.child(lucide("check").size_3p5().text_color(tint)))
                    .child(div().text_color(tint).child(title))
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .overflow_hidden()
                            .text_ellipsis()
                            .whitespace_nowrap()
                            .text_color(theme.muted_foreground)
                            .child(label.to_string()),
                    )
                    .child(
                        button.on_click(
                            cx.listener(move |ws, _, _, cx| ws.choose_resolution(ix, resolution, cx)),
                        ),
                    ),
            )
            .child(
                div()
                    .id(("chunk-text", key))
                    .p_2()
                    .overflow_x_scroll()
                    .font_family(theme.mono_font_family.clone())
                    .text_xs()
                    .whitespace_nowrap()
                    .when(dropped, Styled::line_through)
                    .child(if text.is_empty() {
                        "(nothing)".to_string()
                    } else {
                        text.trim_end_matches('\n').to_string()
                    }),
            )
    }
}

#[cfg(test)]
mod tests {
    use super::keeps;
    use vcs::{Resolution, Side};

    #[test]
    fn knows_which_sides_a_choice_keeps() {
        assert!(!keeps(None, Side::Ours));
        assert!(keeps(Some(Resolution::Ours), Side::Ours));
        assert!(!keeps(Some(Resolution::Ours), Side::Theirs));
        assert!(keeps(Some(Resolution::TheirsThenOurs), Side::Ours));
        assert!(keeps(Some(Resolution::OursThenTheirs), Side::Theirs));
    }
}
