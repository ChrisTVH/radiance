//! Apply the browser palette to GTK's emoji chooser and its nested variants.

use radiance_desktop::theme::Colors;

pub(super) fn css(c: Colors, scale: u16) -> String {
    let rgb = |[r, g, b]: [u8; 3]| format!("#{r:02x}{g:02x}{b:02x}");
    let (bg, panel, rule, text, muted, action, hover, selected, on_selected) = (
        rgb(c.background),
        rgb(c.panel),
        rgb(c.rule),
        rgb(c.text),
        rgb(c.muted),
        rgb(c.action),
        rgb(c.action_hover),
        rgb(c.selected),
        rgb(c.on_selected),
    );
    let [p1, p3, p4, p6, p13, p16, p24] =
        [1, 3, 4, 6, 13, 16, 24].map(|v| super::chrome::scaled(v, scale));
    // GtkEmojiChooser owns the search, scrolling, categories and native
    // variant popovers. Only style their nodes; preserve GTK's actions.
    format!(
        ".radiance-browser popover.emoji-picker,
         .radiance-browser popover.emoji-picker popover {{
             background:transparent; border:0; border-radius:0; box-shadow:none; padding:0;
         }}
         .radiance-browser popover.emoji-picker > contents,
         .radiance-browser popover.emoji-picker popover > contents {{
             color:{text}; background:{panel}; border:{p1}px solid {rule};
             border-radius:0; box-shadow:none; padding:{p4}px;
         }}
         .radiance-browser popover.emoji-picker > arrow,
         .radiance-browser popover.emoji-picker popover > arrow {{
             background:transparent; border:0; box-shadow:none;
         }}
         .radiance-browser popover.emoji-picker .view,
         .radiance-browser popover.emoji-picker viewport,
         .radiance-browser popover.emoji-picker flowbox {{
             color:{text}; background:{panel}; border:0; border-radius:0; box-shadow:none;
         }}
         .radiance-browser popover.emoji-picker label,
         .radiance-browser popover.emoji-picker label:backdrop {{
             color:{text}; text-shadow:none; opacity:1; font-size:{p13}px;
         }}
         .radiance-browser popover.emoji-picker .dim-label {{
             color:{muted}; opacity:1;
         }}
         .radiance-browser popover.emoji-picker .emoji-searchbar {{
             padding:{p3}px; background:{panel}; border:0;
             border-bottom:{p1}px solid {rule};
         }}
         .radiance-browser popover.emoji-picker entry {{
             background:{bg}; color:{text}; border:{p1}px solid {rule};
             border-radius:0; box-shadow:none; outline:none;
             font-size:{p16}px; padding:{p3}px {p6}px;
         }}
         .radiance-browser popover.emoji-picker entry:focus-within {{
             border-color:{action};
         }}
         .radiance-browser popover.emoji-picker entry image {{color:{muted};}}
         .radiance-browser popover.emoji-picker .emoji-toolbar {{
             background:{panel}; padding:{p3}px;
             border:0; border-top:{p1}px solid {rule};
         }}
         .radiance-browser popover.emoji-picker button.emoji-section {{
             color:{action}; background:transparent; border:{p1}px solid transparent;
             border-radius:0; box-shadow:none; text-shadow:none; outline:none;
             padding:{p3}px; min-width:{p24}px; min-height:{p24}px;
         }}
         .radiance-browser popover.emoji-picker button.emoji-section image {{
             color:{action}; opacity:1;
         }}
         .radiance-browser popover.emoji-picker button.emoji-section:hover {{
             color:{hover}; border-color:{rule};
         }}
         .radiance-browser popover.emoji-picker button.emoji-section:hover image {{
             color:{hover};
         }}
         .radiance-browser popover.emoji-picker button.emoji-section:checked,
         .radiance-browser popover.emoji-picker button.emoji-section:focus-visible {{
             color:{on_selected}; background:{selected}; border-color:{selected};
         }}
         .radiance-browser popover.emoji-picker button.emoji-section:checked image,
         .radiance-browser popover.emoji-picker button.emoji-section:focus-visible image {{
             color:{on_selected};
         }}
         .radiance-browser popover.emoji-picker button.emoji-section:disabled {{
             color:{muted}; background:transparent; border-color:transparent;
         }}
         .radiance-browser popover.emoji-picker button.emoji-section:disabled image {{
             color:{muted};
         }}
         .radiance-browser popover.emoji-picker emoji {{
             color:{text}; background:transparent; border:{p1}px solid transparent;
             border-radius:0; box-shadow:none; outline:none; padding:{p3}px;
         }}
         .radiance-browser popover.emoji-picker emoji label {{
             color:inherit; font-size:{p16}px;
         }}
         .radiance-browser popover.emoji-picker emoji:hover,
         .radiance-browser popover.emoji-picker emoji:focus,
         .radiance-browser popover.emoji-picker emoji:selected {{
             color:{on_selected}; background:{selected}; border-color:{selected};
             border-radius:0; box-shadow:none; outline:none;
         }}
         .radiance-browser popover.emoji-picker emoji:hover label,
         .radiance-browser popover.emoji-picker emoji:focus label,
         .radiance-browser popover.emoji-picker emoji:selected label {{
             color:{on_selected};
         }}"
    )
}

#[cfg(test)]
mod tests {
    use super::*;
    use radiance_desktop::theme::Appearance;

    #[test]
    fn emoji_styles_are_scoped_scaled_and_palette_driven() {
        for appearance in [Appearance::Dark, Appearance::Light] {
            let colors = *appearance.colors();
            let sheet = css(colors, 1500);
            let rgb = |[r, g, b]: [u8; 3]| format!("#{r:02x}{g:02x}{b:02x}");
            for color in [
                colors.panel,
                colors.text,
                colors.selected,
                colors.on_selected,
            ] {
                assert!(sheet.contains(&rgb(color)));
            }
            assert!(sheet.contains("font-size:24px"));
            assert!(sheet.contains("min-width:36px"));
            assert!(sheet.contains("popover > contents"));
            assert!(sheet.contains("emoji:focus"));
            for rule in sheet.split('}').map(str::trim).filter(|s| !s.is_empty()) {
                let (selector, _) = rule.split_once('{').unwrap();
                assert!(selector.split(',').all(|s| {
                    s.trim_start()
                        .starts_with(".radiance-browser popover.emoji-picker")
                }));
            }
        }
    }
}
