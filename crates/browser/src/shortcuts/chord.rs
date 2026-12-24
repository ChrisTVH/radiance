//! Normalize shortcut spellings and protect editing and system input.
pub(super) fn normalize_chord(raw: &str) -> Option<String> {
    let mut segments = raw.split('+').map(str::trim);
    let mut ctrl = false;
    let mut alt = false;
    let mut shift = false;
    let mut key = segments.next()?;
    for next in segments {
        match key.to_ascii_lowercase().as_str() {
            "ctrl" | "control" if !ctrl => ctrl = true,
            "alt" if !alt => alt = true,
            "shift" if !shift => shift = true,
            _ => return None,
        }
        key = next;
    }
    make_chord(ctrl, alt, shift, key)
}

pub(super) fn make_chord(ctrl: bool, alt: bool, shift: bool, key: &str) -> Option<String> {
    // Reject ordinary typing and AltGr before allocating on the input path.
    if ctrl && alt || (!ctrl && !alt && !is_function_key(key)) {
        return None;
    }
    let lower = key.to_ascii_lowercase();
    let key = match lower.as_str() {
        "tab" => "Tab".to_owned(),
        "pageup" => "PageUp".to_owned(),
        "pagedown" => "PageDown".to_owned(),
        "left" | "arrowleft" => "Left".to_owned(),
        "right" | "arrowright" => "Right".to_owned(),
        "up" | "arrowup" => "Up".to_owned(),
        "down" | "arrowdown" => "Down".to_owned(),
        "home" => "Home".to_owned(),
        "end" => "End".to_owned(),
        "insert" => "Insert".to_owned(),
        "delete" => "Delete".to_owned(),
        "backspace" => "Backspace".to_owned(),
        "enter" => "Enter".to_owned(),
        "escape" | "esc" => "Escape".to_owned(),
        key if key.len() == 1 && key.as_bytes()[0].is_ascii_alphanumeric() => {
            key.to_ascii_uppercase()
        }
        key if is_function_key(key) => key.to_ascii_uppercase(),
        _ => return None,
    };
    // Leave text editing, Unicode input (Ctrl+Shift+U), and the keyboard
    // context menu (Shift+F10) available to the focused widget.
    if (shift && ((ctrl && key == "U") || (!ctrl && !alt && key == "F10")))
        || (ctrl
            && matches!(
                key.as_str(),
                "Q" | "A"
                    | "C"
                    | "X"
                    | "V"
                    | "Z"
                    | "Y"
                    | "Insert"
                    | "Left"
                    | "Right"
                    | "Up"
                    | "Down"
                    | "Home"
                    | "End"
                    | "Delete"
                    | "Backspace"
            ))
        || (alt && matches!(key.as_str(), "Tab" | "F4"))
    {
        return None;
    }
    let mut chord = String::new();
    if ctrl {
        chord.push_str("Ctrl+");
    }
    if alt {
        chord.push_str("Alt+");
    }
    if shift {
        chord.push_str("Shift+");
    }
    chord.push_str(&key);
    Some(chord)
}

fn is_function_key(key: &str) -> bool {
    matches!(
        key.as_bytes(),
        [b'f' | b'F', b'1'..=b'9'] | [b'f' | b'F', b'1', b'0'..=b'2']
    )
}
