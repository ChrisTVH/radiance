//! Resolve the documented uBO preprocessor without running page scripts or
//! fetching nested includes. Keep unknown capability branches inactive.
//!
//! https://github.com/gorhill/uBlock/wiki/Static-filter-syntax

const MAX_EXPRESSION_BYTES: usize = 1024;
const MAX_DEPTH: usize = 32;

fn capability(token: &str) -> Option<bool> {
    match token {
        "true" => Some(true),
        // Linux desktop WebKit content-blocking JSON is not a browser
        // extension. We do not perform HTML filtering, user stylesheet
        // injection or IP address matching. Safari here means its legacy
        // extension API, not any engine derived from WebKit.
        "false"
        | "ext_abp"
        | "ext_ublock"
        | "ext_ubol"
        | "ext_devbuild"
        | "env_chromium"
        | "env_edge"
        | "env_firefox"
        | "env_mobile"
        | "env_safari"
        | "env_mv3"
        | "cap_html_filtering"
        | "cap_user_stylesheet"
        | "cap_ipaddress"
        | "adguard"
        | "adguard_app_android"
        | "adguard_app_ios"
        | "adguard_app_mac"
        | "adguard_app_windows"
        | "adguard_ext_android_cb"
        | "adguard_ext_chromium"
        | "adguard_ext_edge"
        | "adguard_ext_firefox"
        | "adguard_ext_opera"
        | "adguard_ext_safari" => Some(false),
        _ => None,
    }
}

// An unknown capability leaves the entire expression unknown, even through
// negation or Boolean combinations. Do not activate either branch based on
// an assumption about future upstream capabilities.
struct Expression<'a> {
    rest: &'a str,
}

impl<'a> Expression<'a> {
    fn consume(&mut self, prefix: &str) -> bool {
        self.rest = self.rest.trim_start();
        if let Some(rest) = self.rest.strip_prefix(prefix) {
            self.rest = rest;
            true
        } else {
            false
        }
    }

    fn evaluate(raw: &'a str) -> Result<Option<bool>, ()> {
        if raw.len() > MAX_EXPRESSION_BYTES {
            return Err(());
        }
        let mut parser = Self { rest: raw };
        let value = parser.or(0)?;
        if !parser.rest.trim().is_empty() {
            return Err(());
        }
        Ok(value)
    }

    fn or(&mut self, depth: usize) -> Result<Option<bool>, ()> {
        let mut value = self.and(depth)?;
        while self.consume("||") {
            let right = self.and(depth)?;
            value = value.zip(right).map(|(left, right)| left || right);
        }
        Ok(value)
    }

    fn and(&mut self, depth: usize) -> Result<Option<bool>, ()> {
        let mut value = self.unary(depth)?;
        while self.consume("&&") {
            let right = self.unary(depth)?;
            value = value.zip(right).map(|(left, right)| left && right);
        }
        Ok(value)
    }

    fn unary(&mut self, depth: usize) -> Result<Option<bool>, ()> {
        if depth >= MAX_DEPTH {
            return Err(());
        }
        if self.consume("!") {
            return Ok(self.unary(depth + 1)?.map(|value| !value));
        }
        if self.consume("(") {
            let value = self.or(depth + 1)?;
            return self.consume(")").then_some(value).ok_or(());
        }
        self.rest = self.rest.trim_start();
        let end = self
            .rest
            .bytes()
            .take_while(|b| b.is_ascii_alphanumeric() || *b == b'_')
            .count();
        if end == 0 {
            return Err(());
        }
        let (token, rest) = self.rest.split_at(end);
        self.rest = rest;
        Ok(capability(token))
    }
}

struct Branch {
    parent: bool,
    condition: Option<bool>,
    in_else: bool,
}

pub(super) fn resolve(body: &str) -> Result<String, ()> {
    let mut stack = Vec::<Branch>::new();
    let mut active = true;
    let mut output = String::with_capacity(body.len());
    for line in body.lines() {
        let trimmed = line.trim();
        if let Some(directive) = trimmed.strip_prefix("!#") {
            let (name, argument) = directive
                .split_once(char::is_whitespace)
                .unwrap_or((directive, ""));
            let argument = argument.trim();
            match name {
                "if" if stack.len() < MAX_DEPTH => {
                    let condition = Expression::evaluate(argument)?;
                    stack.push(Branch {
                        parent: active,
                        condition,
                        in_else: false,
                    });
                    active = active && condition == Some(true);
                }
                "else" if argument.is_empty() => {
                    let frame = stack.last_mut().ok_or(())?;
                    if frame.in_else {
                        return Err(());
                    }
                    frame.in_else = true;
                    active = frame.parent && frame.condition == Some(false);
                }
                "endif" if argument.is_empty() => {
                    active = stack.pop().ok_or(())?.parent;
                }
                // The upstream CDN provides consolidated lists. Includes and
                // unknown directives are not interpreted as plain comments.
                _ => return Err(()),
            }
        } else if active {
            output.push_str(line);
            output.push('\n');
        }
    }
    if !stack.is_empty() {
        return Err(());
    }
    Ok(output)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn nested_conditions_follow_radiance_capabilities_and_unknowns_are_inert() {
        let body = "head\n!#if (!env_firefox && !cap_html_filtering) || false\nselected\n!#if env_mobile\nwrong-mobile\n!#else\nselected-desktop\n!#endif\n!#else\nwrong-fallback\n!#endif\n!#if !future_capability\nunknown-true\n!#else\nunknown-false\n!#endif\n!#if ext_ublock || new_extension\nunknown-other\n!#endif\ntail\n";
        assert_eq!(
            resolve(body).unwrap(),
            "head\nselected\nselected-desktop\ntail\n"
        );
    }

    #[test]
    fn malformed_unbounded_or_nested_includes_are_rejected() {
        for body in [
            "!#if false\n",
            "!#else",
            "!#endif",
            "!#if false\n!#else\n!#else\n!#endif",
            "!#if false &&\n!#endif",
            "!#if false | true\n!#endif",
            "!#if (false\n!#endif",
            "!#include more.txt",
            "!#unknown",
        ] {
            assert!(resolve(body).is_err(), "{body}");
        }
        assert!(resolve(&format!("!#if {}false\n!#endif", "!".repeat(MAX_DEPTH))).is_err());
    }
}
