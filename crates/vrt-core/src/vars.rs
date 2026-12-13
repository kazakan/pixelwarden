//! `${name}` substitution in step strings, and project variables.
//!
//! Variables come from layers, later ones winning: project (`vrt.yaml` `vars:`
//! and `vars.yaml`), case (`vars:` in the case file), run (`vrt run --var`),
//! instance (`parallel.instances` in `vrt.yaml`, for the worker running the case).
//! Built-in variables (`run_id`, `case_id`, ...) are set by the runner and
//! cannot be defined by the user. A value may refer to other variables; the
//! layers are merged first and the references resolved afterwards, so a case
//! that changes `port` also changes a project `server: "${host}:${port}"`.

use std::collections::{BTreeMap, BTreeSet};

/// Variables the runner sets itself. Defining one of them is an error.
pub const BUILTIN_VARS: &[&str] = &["run_id", "case_id", "artifact_dir", "project_dir", "instance", "instances", "instance_dir", "pid", "window"];

/// Built-ins known when a case starts (`pid` and `window` only exist after `launch`).
pub const CASE_START_VARS: &[&str] = &["run_id", "case_id", "artifact_dir", "project_dir", "instance", "instances", "instance_dir"];

pub fn is_builtin(name: &str) -> bool {
    BUILTIN_VARS.contains(&name)
}

/// Rule for variable names: letters, digits, `_`, `-`, `.`, not starting with
/// a digit, `-` or `.`.
pub fn valid_var_name(s: &str) -> bool {
    let mut chars = s.chars();
    match chars.next() {
        Some(c) if c.is_ascii_alphabetic() || c == '_' => {}
        _ => return false,
    }
    chars.all(|c| c.is_ascii_alphanumeric() || c == '_' || c == '-' || c == '.')
}

/// Replace `${name}` with its value. Unknown names are an error so typos
/// don't silently send wrong packets. `$${` escapes a literal `${`.
pub fn expand(s: &str, vars: &BTreeMap<String, String>) -> Result<String, String> {
    expand_with(s, &mut |name| vars.get(name).cloned().ok_or_else(|| format!("unknown variable ${{{name}}}")))
}

/// [`expand`] with a lookup function. Looked-up values are inserted as they
/// are (not expanded again).
fn expand_with(s: &str, lookup: &mut dyn FnMut(&str) -> Result<String, String>) -> Result<String, String> {
    let mut out = String::with_capacity(s.len());
    let mut rest = s;
    while let Some(i) = rest.find('$') {
        out.push_str(&rest[..i]);
        let tail = &rest[i..];
        if let Some(after) = tail.strip_prefix("$${") {
            out.push_str("${");
            rest = after;
        } else if let Some(body) = tail.strip_prefix("${") {
            let end = body.find('}').ok_or_else(|| format!("unclosed ${{ in {s:?}"))?;
            out.push_str(&lookup(&body[..end])?);
            rest = &body[end + 1..];
        } else {
            out.push('$');
            rest = &tail[1..];
        }
    }
    out.push_str(rest);
    Ok(out)
}

/// Merge variable layers (later layers win) and resolve the references
/// between their values. `builtins` are taken literally and win over every
/// layer. Unknown references and cycles are errors that name the variable.
pub fn resolve(layers: &[&BTreeMap<String, String>], builtins: &BTreeMap<String, String>) -> Result<BTreeMap<String, String>, String> {
    resolve_impl(layers, builtins, false)
}

/// `lenient`: unknown references become empty strings instead of errors.
fn resolve_impl(layers: &[&BTreeMap<String, String>], builtins: &BTreeMap<String, String>, lenient: bool) -> Result<BTreeMap<String, String>, String> {
    let mut raw: BTreeMap<String, String> = BTreeMap::new();
    for l in layers {
        for (k, v) in l.iter() {
            raw.insert(k.clone(), v.clone());
        }
    }
    for k in builtins.keys() {
        raw.remove(k);
    }
    let mut done: BTreeMap<String, String> = builtins.clone();
    let names: Vec<String> = raw.keys().cloned().collect();
    for name in names {
        let mut stack = Vec::new();
        resolve_one(&name, &raw, &mut done, &mut stack, lenient)?;
    }
    Ok(done)
}

fn resolve_one(name: &str, raw: &BTreeMap<String, String>, done: &mut BTreeMap<String, String>, stack: &mut Vec<String>, lenient: bool) -> Result<String, String> {
    if let Some(v) = done.get(name) {
        return Ok(v.clone());
    }
    if let Some(pos) = stack.iter().position(|n| n == name) {
        let mut cycle: Vec<String> = stack[pos..].to_vec();
        cycle.push(name.to_string());
        return Err(format!("variables refer to each other in a cycle: {}", cycle.join(" -> ")));
    }
    let Some(value) = raw.get(name) else {
        if lenient {
            return Ok(String::new());
        }
        return Err(format!("unknown variable ${{{name}}}"));
    };
    stack.push(name.to_string());
    let r = expand_with(value, &mut |n| resolve_one(n, raw, done, stack, lenient));
    stack.pop();
    let v = r.map_err(|e| if e.starts_with("variables refer") { e } else { format!("variable `{name}`: {e}") })?;
    done.insert(name.to_string(), v.clone());
    Ok(v)
}

/// Static check of variable definitions: names, built-in clashes, unknown
/// references and cycles. `layers` as for [`resolve`]. Built-ins known at
/// case start get placeholder values. With `allow_unknown` (project
/// variables, which may refer to names that each case defines) unknown
/// references are not reported.
pub fn check_definitions(layers: &[&BTreeMap<String, String>], allow_unknown: bool) -> Vec<String> {
    let mut out = Vec::new();
    let mut names = BTreeSet::new();
    for l in layers {
        for k in l.keys() {
            if !names.insert(k.clone()) {
                continue;
            }
            if is_builtin(k) {
                out.push(format!("variable `{k}` is built in and cannot be defined"));
            } else if !valid_var_name(k) {
                out.push(format!("variable name {k:?} may only contain A-Z a-z 0-9 _ - . and must start with a letter or _"));
            }
        }
    }
    let builtins: BTreeMap<String, String> = CASE_START_VARS.iter().map(|n| (n.to_string(), String::new())).collect();
    if let Err(e) = resolve_impl(layers, &builtins, allow_unknown) {
        out.push(e);
    }
    out
}

/// Parse `NAME=VALUE` (from `--var`).
pub fn parse_assignment(s: &str) -> Result<(String, String), String> {
    let (k, v) = s.split_once('=').ok_or_else(|| format!("expected NAME=VALUE, got {s:?}"))?;
    let k = k.trim();
    if !valid_var_name(k) {
        return Err(format!("invalid variable name {k:?}"));
    }
    if is_builtin(k) {
        return Err(format!("variable `{k}` is built in and cannot be set"));
    }
    Ok((k.to_string(), v.to_string()))
}

/// Parse the last non-empty stdout line as a JSON object and return its
/// scalar fields as strings.
pub fn vars_from_output(stdout: &str) -> BTreeMap<String, String> {
    let mut out = BTreeMap::new();
    let Some(last) = stdout.lines().rev().find(|l| !l.trim().is_empty()) else { return out };
    let Ok(serde_json::Value::Object(map)) = serde_json::from_str::<serde_json::Value>(last.trim()) else { return out };
    for (k, v) in map {
        let s = match v {
            serde_json::Value::String(s) => s,
            serde_json::Value::Number(n) => n.to_string(),
            serde_json::Value::Bool(b) => b.to_string(),
            _ => continue,
        };
        out.insert(k, s);
    }
    out
}

/// Serde helper: a `name: value` map whose values may be written as YAML
/// strings, numbers or booleans (`port: 47001`); all are kept as strings.
pub mod scalar_map {
    use serde::{de::Error, Deserialize, Deserializer};
    use std::collections::BTreeMap;

    pub fn deserialize<'de, D: Deserializer<'de>>(d: D) -> Result<BTreeMap<String, String>, D::Error> {
        let raw: Option<BTreeMap<String, serde_yaml::Value>> = Option::deserialize(d)?;
        let mut out = BTreeMap::new();
        for (k, v) in raw.unwrap_or_default() {
            let s = match v {
                serde_yaml::Value::String(s) => s,
                serde_yaml::Value::Number(n) => n.to_string(),
                serde_yaml::Value::Bool(b) => b.to_string(),
                serde_yaml::Value::Null => String::new(),
                _ => return Err(D::Error::custom(format!("variable `{k}` must be a string, number or boolean"))),
            };
            out.insert(k, s);
        }
        Ok(out)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn m(pairs: &[(&str, &str)]) -> BTreeMap<String, String> {
        pairs.iter().map(|(k, v)| (k.to_string(), v.to_string())).collect()
    }

    #[test]
    fn expands() {
        let v = m(&[("a", "1")]);
        assert_eq!(expand("x${a}y$z $${a}", &v).unwrap(), "x1y$z ${a}");
        assert!(expand("${b}", &v).is_err());
        assert!(expand("${a", &v).is_err());
    }

    #[test]
    fn later_layers_win_and_references_follow_overrides() {
        let project = m(&[("host", "127.0.0.1"), ("port", "1"), ("server", "${host}:${port}")]);
        let case = m(&[("port", "2")]);
        let run = m(&[("host", "10.0.0.1")]);
        let r = resolve(&[&project, &case], &BTreeMap::new()).unwrap();
        assert_eq!(r["server"], "127.0.0.1:2");
        let r = resolve(&[&project, &case, &run], &BTreeMap::new()).unwrap();
        assert_eq!(r["server"], "10.0.0.1:2");
    }

    #[test]
    fn builtins_are_literal_and_win() {
        let project = m(&[("log", "${artifact_dir}/app.log"), ("run_id", "mine")]);
        let b = m(&[("run_id", "r1"), ("artifact_dir", "/a/${x}")]);
        let r = resolve(&[&project], &b).unwrap();
        assert_eq!(r["run_id"], "r1");
        assert_eq!(r["log"], "/a/${x}/app.log");
    }

    #[test]
    fn escapes_are_kept_literal_through_references() {
        let r = resolve(&[&m(&[("a", "$${b}"), ("c", "<${a}>")])], &BTreeMap::new()).unwrap();
        assert_eq!(r["a"], "${b}");
        assert_eq!(r["c"], "<${b}>");
        // Using the value in a step does not expand it again.
        assert_eq!(expand("${c}", &r).unwrap(), "<${b}>");
    }

    #[test]
    fn cycles_and_unknown_references_are_errors() {
        let e = resolve(&[&m(&[("a", "${b}"), ("b", "${a}")])], &BTreeMap::new()).unwrap_err();
        assert!(e.contains("cycle") && e.contains("a -> b -> a"), "{e}");
        let e = resolve(&[&m(&[("a", "${a}")])], &BTreeMap::new()).unwrap_err();
        assert!(e.contains("cycle"), "{e}");
        let e = resolve(&[&m(&[("a", "${nope}")])], &BTreeMap::new()).unwrap_err();
        assert!(e.contains("variable `a`") && e.contains("${nope}"), "{e}");
    }

    #[test]
    fn checks_definitions() {
        assert!(check_definitions(&[&m(&[("ok", "${case_id}-${project_dir}")])], false).is_empty());
        // Project variables may refer to names only cases define.
        assert!(check_definitions(&[&m(&[("s", "${host}")])], true).is_empty());
        assert_eq!(check_definitions(&[&m(&[("s", "${s}")])], true).len(), 1);
        let issues = check_definitions(&[&m(&[("run_id", "x"), ("1bad", "y"), ("p", "${pid}")])], false);
        assert_eq!(issues.len(), 3, "{issues:?}");
        assert!(issues.iter().any(|i| i.contains("built in")));
        assert!(issues.iter().any(|i| i.contains("1bad")));
        assert!(issues.iter().any(|i| i.contains("${pid}")));
    }

    #[test]
    fn parses_assignments() {
        assert_eq!(parse_assignment("a=b=c").unwrap(), ("a".into(), "b=c".into()));
        assert_eq!(parse_assignment("a=").unwrap(), ("a".into(), "".into()));
        assert!(parse_assignment("a").is_err());
        assert!(parse_assignment("case_id=1").is_err());
        assert!(parse_assignment("a b=1").is_err());
    }

    #[test]
    fn scalar_values() {
        #[derive(serde::Deserialize)]
        struct T {
            #[serde(default, deserialize_with = "scalar_map::deserialize")]
            vars: BTreeMap<String, String>,
        }
        let t: T = serde_yaml::from_str("vars: { port: 47001, on: true, s: x, e: ~ }").unwrap();
        assert_eq!(t.vars["port"], "47001");
        assert_eq!(t.vars["on"], "true");
        assert_eq!(t.vars["e"], "");
        let t: T = serde_yaml::from_str("vars:\n").unwrap();
        assert!(t.vars.is_empty());
        assert!(serde_yaml::from_str::<T>("vars: { l: [1] }").is_err());
    }

    #[test]
    fn parses_output() {
        let v = vars_from_output("log line\n{\"session\": \"abc\", \"n\": 3, \"x\": [1]}\n\n");
        assert_eq!(v.get("session").unwrap(), "abc");
        assert_eq!(v.get("n").unwrap(), "3");
        assert!(!v.contains_key("x"));
        assert!(vars_from_output("not json").is_empty());
    }
}
