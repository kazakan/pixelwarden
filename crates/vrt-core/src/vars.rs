//! `${name}` substitution in step strings.

use std::collections::BTreeMap;

/// Replace `${name}` with its value. Unknown names are an error so typos
/// don't silently send wrong packets. `$${` escapes a literal `${`.
pub fn expand(s: &str, vars: &BTreeMap<String, String>) -> Result<String, String> {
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
            let name = &body[..end];
            let v = vars.get(name).ok_or_else(|| format!("unknown variable ${{{name}}}"))?;
            out.push_str(v);
            rest = &body[end + 1..];
        } else {
            out.push('$');
            rest = &tail[1..];
        }
    }
    out.push_str(rest);
    Ok(out)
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

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn expands() {
        let mut v = BTreeMap::new();
        v.insert("a".to_string(), "1".to_string());
        assert_eq!(expand("x${a}y$z $${a}", &v).unwrap(), "x1y$z ${a}");
        assert!(expand("${b}", &v).is_err());
        assert!(expand("${a", &v).is_err());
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
