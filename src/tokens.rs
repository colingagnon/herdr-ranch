//! Tokens: `{namespace.name}` replacement in commands, env values and
//! `.env.local` templates.
//!
//! Only known namespaces are tokens. Any other text in braces stays as it
//! is, so `${HOME}`, JSON and shell code are safe. A known namespace with an
//! unknown name is an error, so a typo such as `{port.wbe}` fails loudly.

use std::collections::BTreeMap;

use anyhow::{Result, bail};

/// The namespaces that are tokens.
const NAMESPACES: &[&str] = &["port", "workspace", "repo", "var"];

/// The agent session token. Left in place here; `ranch run` replaces it.
pub const SESSION_ID: &str = "{session_id}";

/// A workspace's token values, by token name without braces (for example
/// `port.web` -> `3000`).
pub type Tokens = BTreeMap<String, String>;

/// Replace every known token in `text` with its value.
pub fn render(text: &str, tokens: &Tokens) -> Result<String> {
    let mut out = String::with_capacity(text.len());
    let mut rest = text;
    while let Some(open) = rest.find('{') {
        out.push_str(&rest[..open]);
        let after = &rest[open + 1..];
        let Some(close) = after.find('}') else {
            out.push_str(&rest[open..]);
            return Ok(out);
        };
        let inner = &after[..close];
        if is_token(inner) {
            match tokens.get(inner) {
                Some(value) => out.push_str(value),
                None => bail!("unknown token {{{inner}}}"),
            }
        } else {
            out.push('{');
            out.push_str(inner);
            out.push('}');
        }
        rest = &after[close + 1..];
    }
    out.push_str(rest);
    Ok(out)
}

/// Whether `inner` (the text between braces) is a token: a known
/// namespace, a dot, and a name of letters, digits, `_`, `-` and `.`.
fn is_token(inner: &str) -> bool {
    let Some((namespace, name)) = inner.split_once('.') else {
        return false;
    };
    NAMESPACES.contains(&namespace)
        && !name.is_empty()
        && name
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b"_-.".contains(&b))
}

/// Render every string of an argv.
pub fn render_all(items: &[String], tokens: &Tokens) -> Result<Vec<String>> {
    items.iter().map(|s| render(s, tokens)).collect()
}

/// Render every value of an env map.
pub fn render_env(
    env: &BTreeMap<String, String>,
    tokens: &Tokens,
) -> Result<BTreeMap<String, String>> {
    env.iter()
        .map(|(k, v)| Ok((k.clone(), render(v, tokens)?)))
        .collect()
}

#[cfg(test)]
mod tests {
    use super::{Tokens, render};

    /// A token table for the tests.
    fn tokens() -> Tokens {
        [
            ("port.web", "3000"),
            ("workspace.id", "web"),
            ("repo.app.path", "/w/app"),
        ]
        .into_iter()
        .map(|(k, v)| (k.to_owned(), v.to_owned()))
        .collect()
    }

    #[test]
    fn known_tokens_are_replaced() {
        assert_eq!(
            render("http://localhost:{port.web}/{workspace.id}", &tokens()).unwrap(),
            "http://localhost:3000/web"
        );
        assert_eq!(
            render("{repo.app.path}/bin", &tokens()).unwrap(),
            "/w/app/bin"
        );
    }

    #[test]
    fn other_braces_stay() {
        for text in [
            "${HOME}/x",
            r#"{"a": 1}"#,
            "{session_id}",
            "{}",
            "a { b",
            "{nope.x}",
        ] {
            assert_eq!(render(text, &tokens()).unwrap(), text);
        }
    }

    #[test]
    fn a_typo_in_a_known_namespace_is_an_error() {
        let err = render("{port.wbe}", &tokens()).unwrap_err().to_string();
        assert!(err.contains("unknown token {port.wbe}"), "{err}");
    }
}
