//! A fully local new tab: rendering, focus and text edits never open a session.
use super::*;
use crate::ui::dialogs::picker_icons::Glyph;
use iced::widget::column;
use iced::widget::image;

pub(super) fn view<'a>(state: &'a State, v: View<'a>) -> Element<'a, Event> {
    responsive(move |size| {
        let c = v.colors;
        let l = v.language.catalog();
        let compact = size.height < 340.;
        let tiny = size.height < 225.;
        let inset = if v.regular { 19 } else { 3 };
        let mut center = iced::widget::Column::new()
            .align_x(Alignment::Center)
            .spacing(if compact { 4 } else { 16 });
        // The search stays reachable without scrolling at double text scale.
        // Decoration yields space before the input or essential controls.
        if !tiny {
            let side = if compact { 48 } else { 112 };
            center = center.push(image(mark_handle(c.action)).width(side).height(side));
        }
        if size.height >= 105. {
            center = center.push(
                text(l.browser_ui_navigation.as_ref())
                    .size(if compact { 21 } else { 34 })
                    .font(ui::views::HEADING),
            );
        }
        if !tiny {
            center = center.push(
                text(if v.awaiting_inventory() {
                    l.browser_loading.as_ref()
                } else {
                    l.browser_ui_address_prompt.as_ref()
                })
                .size(if compact { 14 } else { 16 })
                .center()
                .color(color(c.muted)),
            );
        }
        if let Some(t) = v.active() {
            center = center.push(controls::field(state, v, t, true, true));
        } else if v.awaiting_inventory() {
            center = center.push(controls::pending_field(v));
        }
        let main = container(
            center
                .max_width(
                    v.history_search
                        .map_or(720., |(w, _)| w.clamp(1, 8192) as f32),
                )
                .width(Length::Fill),
        )
        .center_x(Length::Fill);
        // Navigation waits for the helper's protection gate. Availability of
        // a browser session is not evidence that its rule list is active.
        let protection = l.browser_ui_protection_on_navigation.as_ref();
        let labels_width =
            l.browser_ui_integrated_navigation.chars().count() + protection.chars().count();
        let icon_size = if compact { 16. } else { 22. };
        let item = |icon: Glyph, label: &'a str| {
            row![
                icon.text(icon_size).color(color(c.action)),
                text(label).size(13)
            ]
            .spacing(8)
            .align_y(Alignment::Center)
        };
        let integrated = item(Glyph::Layers, l.browser_ui_integrated_navigation.as_ref());
        let protection = item(Glyph::ShieldCheck, protection);
        // The footer wraps before localized labels lose their available width.
        let footer: Element<_> = if size.width < (labels_width as f32 * 7. + 100.).max(350.) {
            column![integrated, protection]
                .spacing(2)
                .align_x(Alignment::Center)
                .into()
        } else {
            row![
                integrated,
                controls::swatch(c.rule, 1., if compact { 18. } else { 24. }),
                protection
            ]
            .spacing(18)
            .align_y(Alignment::Center)
            .into()
        };
        let footer = column![controls::hatch(c), container(footer).center_x(Length::Fill)]
            .spacing(if compact { 4 } else { 16 });
        let main = container(main).center_y(Length::Fill);
        let items = if size.height >= 180. {
            column![main, footer]
        } else {
            column![main]
        };
        container(items)
            .padding(iced::Padding {
                top: 0.,
                right: inset as f32,
                bottom: if compact { 8. } else { 28. },
                left: inset as f32,
            })
            .width(Length::Fill)
            .height(Length::Fill)
            .style(move |_| {
                container::Style::default()
                    .background(color(c.panel))
                    .color(color(c.text))
            })
            .into()
    })
    .into()
}

// Cache the monochrome ray mark at twice its logical size for fractional scaling.
// The alpha mask is independent of the active palette; no GTK or SVG codec is loaded.
fn mark_handle(rgb: [u8; 3]) -> image::Handle {
    use std::{cell::RefCell, sync::OnceLock};
    const N: usize = 224;
    static MASK: OnceLock<Vec<u8>> = OnceLock::new();
    thread_local! {static IMAGE:RefCell<Option<([u8;3],image::Handle)>>=const{RefCell::new(None)};}
    IMAGE.with(|cell| {
        let mut cached = cell.borrow_mut();
        if let Some((old, h)) = &*cached
            && *old == rgb
        {
            return h.clone();
        }
        let alpha = MASK.get_or_init(|| {
            (0..N * N)
                .map(|i| {
                    let x = ((i % N) as f32 + 0.5) * 128. / N as f32 - 64.;
                    let y = ((i / N) as f32 + 0.5) * 128. / N as f32 - 64.;
                    let step = std::f32::consts::TAU / 16.;
                    let n = (y.atan2(x) / step).round();
                    let angle = n * step;
                    let along = (x * angle.cos() + y * angle.sin())
                        .clamp(17., if n as i32 % 2 == 0 { 62. } else { 48. });
                    let distance = (x - along * angle.cos()).hypot(y - along * angle.sin());
                    ((0.8 - distance) * N as f32 / 128. + 0.5)
                        .clamp(0., 1.)
                        .mul_add(255., 0.) as u8
                })
                .collect()
        });
        let pixels = alpha
            .iter()
            .flat_map(|a| [rgb[0], rgb[1], rgb[2], *a])
            .collect::<Vec<_>>();
        let h = image::Handle::from_rgba(N as u32, N as u32, pixels);
        *cached = Some((rgb, h.clone()));
        h
    })
}
