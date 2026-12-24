//! Shared geometry for native GTK scrollbars within the browser panel.

use radiance_desktop::theme::Colors;

pub(super) fn css(c: Colors, scale: u16) -> String {
    let rgb = |[r, g, b]: [u8; 3]| format!("#{r:02x}{g:02x}{b:02x}");
    let (panel, rule, action) = (rgb(c.panel), rgb(c.rule), rgb(c.action));
    let [thickness, length] = [6, 24].map(|v| super::chrome::scaled(v, scale));
    // Some native themes emulate overlay scrollbars with negative margins.
    // Reset the entire box model before GTK measures a hidden or resized slider.
    format!(
        ".radiance-browser scrollbar,
         .radiance-browser scrollbar trough {{
             background:{panel}; border:0; border-radius:0; box-shadow:none;
             margin:0; padding:0; min-width:0; min-height:0;
             transition:none;
         }}
         .radiance-browser scrollbar slider {{
             background:{rule}; border:0; border-radius:0; box-shadow:none;
             margin:0; padding:0; min-width:{thickness}px; min-height:{length}px;
             transition:none;
         }}
         .radiance-browser scrollbar.horizontal slider {{
             min-width:{length}px; min-height:{thickness}px;
         }}
         .radiance-browser scrollbar slider:hover,
         .radiance-browser scrollbar slider:active {{
             background:{action}; box-shadow:none;
         }}"
    )
}

#[cfg(test)]
mod tests {
    use super::*;
    use radiance_desktop::theme::Appearance;

    #[test]
    fn native_scrollbar_geometry_is_positive_and_scaled_in_both_orientations() {
        let css = css(*Appearance::Dark.colors(), 1500);
        assert!(css.contains("margin:0; padding:0; min-width:9px; min-height:36px"));
        assert!(css.contains("min-width:36px; min-height:9px"));
        assert!(css.contains("transition:none"));
    }
}
