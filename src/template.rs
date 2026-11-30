//! `{{variable}}` substitution.
//!
//! Deliberately one-pass: a value that itself contains `{{...}}` is inserted
//! literally instead of being expanded again, so a variable can never feed
//! itself into an endless expansion.
//!
//! `$`-prefixed names are dynamic variables generated at send time, mirroring
//! the handful of Postman dynamic variables people actually use.

use crate::model::Environment;

#[derive(Debug, thiserror::Error)]
#[error("unresolved template variable(s): {}", self.names.join(", "))]
pub struct Unresolved {
    pub names: Vec<String>,
}

pub type Result<T> = std::result::Result<T, Unresolved>;

pub fn render(input: &str, env: &Environment) -> Result<String> {
    let mut out = String::with_capacity(input.len());
    let mut missing: Vec<String> = Vec::new();
    let mut rest = input;

    while let Some(start) = rest.find("{{") {
        out.push_str(&rest[..start]);
        let after = &rest[start + 2..];
        let Some(end) = after.find("}}") else {
            // Unterminated: treat the braces as literal text.
            out.push_str("{{");
            rest = after;
            continue;
        };
        let raw = &after[..end];
        let name = raw.trim();
        if name.is_empty() || !is_valid_name(name) {
            out.push_str("{{");
            out.push_str(raw);
            out.push_str("}}");
        } else if let Some(value) = resolve(name, env) {
            out.push_str(&value);
        } else if !missing.iter().any(|m| m == name) {
            missing.push(name.to_string());
        }
        rest = &after[end + 2..];
    }
    out.push_str(rest);

    if missing.is_empty() {
        Ok(out)
    } else {
        Err(Unresolved { names: missing })
    }
}

/// Classification of the inner text of a `{{...}}` placeholder for UI highlighting.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum VarStatus {
    /// Resolves against the environment or a built-in `$dynamic` variable.
    Valid,
    /// Valid variable name, but missing from the environment (or unknown `$dynamic`).
    Unresolved,
    /// Empty or malformed syntax inside `{{...}}`.
    Invalid,
}

/// Classify the raw text inside a `{{...}}` placeholder against `env`.
pub fn classify(raw: &str, env: &Environment) -> VarStatus {
    let name = raw.trim();
    if name.is_empty() || !is_valid_name(name) {
        return VarStatus::Invalid;
    }
    if let Some(dyn_name) = name.strip_prefix('$') {
        if is_known_dynamic(dyn_name) {
            VarStatus::Valid
        } else {
            VarStatus::Unresolved
        }
    } else if env.get(name).is_some() {
        VarStatus::Valid
    } else {
        VarStatus::Unresolved
    }
}

fn is_valid_name(name: &str) -> bool {
    // a leading `$` marks a dynamic variable; the name after it must be sane
    let body = name.strip_prefix('$').unwrap_or(name);
    let mut chars = body.chars();
    let Some(first) = chars.next() else {
        return false;
    };
    (first.is_alphabetic() || first == '_')
        && body
            .chars()
            .all(|c| c.is_alphanumeric() || c == '_' || c == '-' || c == '.')
}

fn is_known_dynamic(name: &str) -> bool {
    matches!(name, "uuid" | "timestamp" | "isoTimestamp" | "randomInt")
}

fn resolve(name: &str, env: &Environment) -> Option<String> {
    if let Some(dyn_name) = name.strip_prefix('$') {
        return dynamic(dyn_name);
    }
    env.get(name).map(str::to_owned)
}

fn dynamic(name: &str) -> Option<String> {
    match name {
        "uuid" => Some(uuid::Uuid::new_v4().simple().to_string()),
        "timestamp" => Some(chrono::Utc::now().timestamp().to_string()),
        "isoTimestamp" => {
            Some(chrono::Utc::now().to_rfc3339_opts(chrono::SecondsFormat::Secs, true))
        }
        "randomInt" => {
            // No rand dependency: nanosecond clock bits are plenty for this.
            let nanos = chrono::Utc::now().timestamp_subsec_nanos();
            Some((nanos % 1000).to_string())
        }
        _ => None,
    }
}

/// Renders a whole request and collects every unresolved name instead of
/// stopping at the first one, so fixing an environment is a one-round trip.
#[derive(Default)]
pub struct Holes {
    names: Vec<String>,
}

impl Holes {
    /// The rendered text, or empty when the value could not be resolved.
    pub fn render(&mut self, input: &str, env: &Environment) -> String {
        match render(input, env) {
            Ok(value) => value,
            Err(err) => {
                for name in err.names {
                    if !self.names.contains(&name) {
                        self.names.push(name);
                    }
                }
                String::new()
            }
        }
    }

    pub fn pairs(
        &mut self,
        pairs: &[(String, String)],
        env: &Environment,
    ) -> Vec<(String, String)> {
        pairs
            .iter()
            .map(|(key, value)| (self.render(key, env), self.render(value, env)))
            .collect()
    }

    /// Ok only if nothing was left unresolved.
    pub fn finish(&self) -> Result<()> {
        if self.names.is_empty() {
            Ok(())
        } else {
            Err(Unresolved {
                names: self.names.clone(),
            })
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn env(pairs: &[(&str, &str)]) -> Environment {
        let mut e = Environment::new("test");
        for (k, v) in pairs {
            e.set(k, v);
        }
        e
    }

    #[test]
    fn substitutes_known_variables() {
        let e = env(&[("base_url", "https://example.com"), ("token", "s3cret")]);
        assert_eq!(
            render("{{base_url}}/users?a={{ token }}", &e).unwrap(),
            "https://example.com/users?a=s3cret"
        );
    }

    #[test]
    fn reports_every_missing_variable_at_once() {
        let e = env(&[]);
        let err = render("{{a}}/{{b}}/{{a}}/{{c}}", &e).unwrap_err();
        assert_eq!(err.names, vec!["a", "b", "c"]);
        assert!(
            err.to_string()
                .contains("unresolved template variable(s): a, b, c")
        );
    }

    #[test]
    fn does_not_recurse_into_values() {
        let e = env(&[("a", "{{b}}"), ("b", "c")]);
        assert_eq!(render("{{a}}", &e).unwrap(), "{{b}}");
    }

    #[test]
    fn leaves_unbalanced_or_odd_braces_alone() {
        let e = env(&[("x", "1")]);
        assert_eq!(render("{{ x", &e).unwrap(), "{{ x");
        // nested braces are ambiguous, so we leave them exactly as written
        assert_eq!(render("{{}} and {{{{x}}", &e).unwrap(), "{{}} and {{{{x}}");
    }

    #[test]
    fn dynamic_variables_expand() {
        let e = env(&[]);
        let ts = render("{{$timestamp}}", &e).unwrap();
        assert!(ts.parse::<i64>().unwrap() > 1_700_000_000);
        let iso = render("{{$isoTimestamp}}", &e).unwrap();
        assert!(iso.ends_with('Z') && iso.matches('-').count() == 2);
        let uuid = render("{{$uuid}}", &e).unwrap();
        assert_eq!(uuid.len(), 32);
        assert_ne!(uuid, render("{{$uuid}}", &e).unwrap());
        let n: u32 = render("{{$randomInt}}", &e).unwrap().parse().unwrap();
        assert!(n < 1000);
        // a `$` name that is not a known dynamic variable is an error, not a silent hole
        assert!(render("{{$nope}}", &e).unwrap_err().names == vec!["$nope"]);
    }

    #[test]
    fn env_value_wins_over_dynamic_name_and_weird_names_stay_literal() {
        let e = env(&[("a.b", "dotted")]);
        assert_eq!(render("{{a.b}}", &e).unwrap(), "dotted");
        assert_eq!(
            render("{{ not a name! }}", &e).unwrap(),
            "{{ not a name! }}"
        );
    }

    #[test]
    fn holes_collects_across_fields_and_reports_each_once() {
        let e = env(&[("token", "t1")]);
        let mut holes = Holes::default();
        let pairs = vec![
            ("Authorization".to_string(), "Bearer {{token}}".to_string()),
            ("X-Run".to_string(), "{{$uuid}}".to_string()),
        ];
        let out = holes.pairs(&pairs, &e);
        assert_eq!(out[0].1, "Bearer t1");
        assert_eq!(out[1].0, "X-Run");
        assert_eq!(out[1].1.len(), 32);

        holes.render("{{a}} {{b}} {{a}}", &e);
        assert!(holes.finish().is_err());
        assert_eq!(holes.finish().unwrap_err().names, vec!["a", "b"]);
    }

    #[test]
    fn classifies_valid_unresolved_and_invalid_variables() {
        let e = env(&[("base_url", "https://example.com")]);
        assert_eq!(classify("base_url", &e), VarStatus::Valid);
        assert_eq!(classify(" base_url ", &e), VarStatus::Valid);
        assert_eq!(classify("$uuid", &e), VarStatus::Valid);
        assert_eq!(classify("$timestamp", &e), VarStatus::Valid);
        assert_eq!(classify("$isoTimestamp", &e), VarStatus::Valid);
        assert_eq!(classify("$randomInt", &e), VarStatus::Valid);

        assert_eq!(classify("missing", &e), VarStatus::Unresolved);
        assert_eq!(classify("$bogus", &e), VarStatus::Unresolved);

        assert_eq!(classify("", &e), VarStatus::Invalid);
        assert_eq!(classify("   ", &e), VarStatus::Invalid);
        assert_eq!(classify("123", &e), VarStatus::Invalid);
        assert_eq!(classify("bad name", &e), VarStatus::Invalid);
    }
}
