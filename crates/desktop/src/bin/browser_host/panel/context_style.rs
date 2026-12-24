//! Apply the Radiance palette to GTK's native browser context menus without
//! replacing their actions, accessibility, clipboard handling or keybindings.

use radiance_desktop::theme::Colors;

pub(super) fn css(c: Colors, scale: u16) -> String {
    let rgb = |[r, g, b]: [u8; 3]| format!("#{r:02x}{g:02x}{b:02x}");
    let (panel, rule, text, muted, selected, on_selected) = (
        rgb(c.panel),
        rgb(c.rule),
        rgb(c.text),
        rgb(c.muted),
        rgb(c.selected),
        rgb(c.on_selected),
    );

    // GtkText and WebKitGTK use GtkPopoverMenu. Its native surface remains
    // in the widget's CSS ancestry even when the compositor displays it
    // outside the panel. Leave other GTK popovers and the system theme alone.
    let [p1, p3, p4, p8, p13, p30] = [1, 3, 4, 8, 13, 30].map(|v| super::chrome::scaled(v, scale));
    format!(
        ".radiance-browser popover.menu {{padding:0; background:transparent;}}
         .radiance-browser popover.menu > contents {{
             color:{text}; background:{panel}; border:{p1}px solid {rule};
             border-radius:0; box-shadow:none; padding:{p4}px;
         }}
         .radiance-browser popover.menu > arrow {{
             background:transparent; border:0; box-shadow:none;
         }}
         .radiance-browser popover.menu modelbutton {{
             color:{text}; background:transparent; border:0; border-radius:0;
             box-shadow:none; text-shadow:none; outline:none; margin:0;
             min-height:{p30}px; padding:0 {p8}px; font-size:{p13}px; opacity:1;
         }}
         .radiance-browser popover.menu modelbutton:hover,
         .radiance-browser popover.menu modelbutton:selected,
         .radiance-browser popover.menu modelbutton:focus-visible {{
             color:{on_selected}; background:{selected}; border:0; border-radius:0;
         }}
         .radiance-browser popover.menu modelbutton label,
         .radiance-browser popover.menu modelbutton accelerator {{
             color:inherit; opacity:1; font-size:{p13}px; text-shadow:none;
         }}
         .radiance-browser popover.menu modelbutton:disabled,
         .radiance-browser popover.menu modelbutton:disabled label,
         .radiance-browser popover.menu modelbutton:disabled accelerator,
         .radiance-browser popover.menu modelbutton:disabled image {{
             color:{muted}; background:transparent; opacity:1;
         }}
         .radiance-browser popover.menu separator {{
             color:{rule}; background:{rule}; min-height:{p1}px;
             border:0; margin:{p3}px 0;
         }}"
    )
}

#[cfg(test)]
mod tests {
    use super::*;
    use radiance_desktop::theme::Appearance;

    #[test]
    fn enlarged_context_preserves_font_and_control_proportions() {
        let colors = *Appearance::Dark.colors();
        let enlarged = css(colors, 1500);
        assert!(enlarged.contains("font-size:19.5px"));
        assert!(enlarged.contains("min-height:45px; padding:0 12px"));
    }

    #[test]
    fn context_menus_use_the_active_palette_and_browser_scope() {
        for appearance in [Appearance::Dark, Appearance::Light] {
            let colors = *appearance.colors();
            let stylesheet = css(colors, 1000);
            let rgb = |[r, g, b]: [u8; 3]| format!("#{r:02x}{g:02x}{b:02x}");
            assert!(stylesheet.contains(&format!("background:{}", rgb(colors.panel))));
            assert!(stylesheet.contains(&format!("color:{}", rgb(colors.on_selected))));
            assert!(stylesheet.contains(&format!("color:{}", rgb(colors.muted))));
            assert!(stylesheet.contains("modelbutton:disabled label"));
            assert!(stylesheet.contains("modelbutton:disabled accelerator"));
            assert!(stylesheet.contains("font-size:13px; opacity:1"));
            for rule in stylesheet
                .split('}')
                .map(str::trim)
                .filter(|s| !s.is_empty())
            {
                let (selector, _) = rule.split_once('{').unwrap();
                assert!(selector.split(',').all(|selector| {
                    selector
                        .trim_start()
                        .starts_with(".radiance-browser popover.menu")
                }));
            }
        }
    }
}
