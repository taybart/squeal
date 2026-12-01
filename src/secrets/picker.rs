//! The connection form's 1Password picker: item titles and field labels from
//! `op`, never values. `op item get` does print values; they're dropped here
//! as soon as the JSON is read.

use serde_json::Value;

#[derive(Clone, Debug, PartialEq)]
pub struct OpItem {
    pub id: String,
    pub title: String,
    pub vault: String,
}

#[derive(Clone, Debug, PartialEq)]
pub struct OpField {
    /// "password", or "section › label".
    pub label: String,
    /// `op://vault/item/field`, as op gives it.
    pub reference: String,
}

fn run(program: &str, args: &[&str]) -> Result<String, String> {
    let out = std::process::Command::new(program)
        .args(args)
        .stdin(std::process::Stdio::null())
        .output()
        .map_err(|e| format!("couldn't run 1Password's `op` ({e}); is the CLI installed?"))?;
    if !out.status.success() {
        let err = String::from_utf8_lossy(&out.stderr);
        let line = err.lines().find(|l| !l.trim().is_empty()).unwrap_or("failed").trim();
        return Err(format!("op {}: {line}", args[..2].join(" ")));
    }
    String::from_utf8(out.stdout).map_err(|_| "op: output isn't text".into())
}

/// Every item, databases and logins first, then by title.
pub fn items(program: &str) -> Result<Vec<OpItem>, String> {
    parse_items(&run(program, &["item", "list", "--format", "json"])?)
}

pub fn fields(program: &str, id: &str) -> Result<Vec<OpField>, String> {
    parse_fields(&run(program, &["item", "get", id, "--format", "json"])?)
}

fn s(v: &Value, k: &str) -> String {
    v.get(k).and_then(Value::as_str).unwrap_or_default().to_string()
}

fn parse_items(json: &str) -> Result<Vec<OpItem>, String> {
    let v: Value = serde_json::from_str(json).map_err(|e| format!("op item list: {e}"))?;
    let rank = |cat: &str| match cat {
        "DATABASE" => 0,
        "SERVER" => 1,
        "LOGIN" | "PASSWORD" => 2,
        _ => 3,
    };
    let mut items: Vec<(i32, OpItem)> = v
        .as_array()
        .ok_or("op item list: expected a list")?
        .iter()
        .map(|i| {
            let vault = i.get("vault").map(|v| s(v, "name")).unwrap_or_default();
            (rank(&s(i, "category")), OpItem { id: s(i, "id"), title: s(i, "title"), vault })
        })
        .filter(|(_, i)| !i.id.is_empty())
        .collect();
    items.sort_by_key(|(rank, i)| (*rank, i.title.to_lowercase()));
    Ok(items.into_iter().map(|(_, i)| i).collect())
}

fn parse_fields(json: &str) -> Result<Vec<OpField>, String> {
    let v: Value = serde_json::from_str(json).map_err(|e| format!("op item get: {e}"))?;
    let mut out: Vec<(bool, OpField)> = v
        .get("fields")
        .and_then(Value::as_array)
        .map(|fs| {
            fs.iter()
                .filter_map(|f| {
                    let reference = s(f, "reference");
                    let label = s(f, "label");
                    if reference.is_empty() || label.is_empty() || s(f, "purpose") == "NOTES" {
                        return None;
                    }
                    let section = f.get("section").map(|x| s(x, "label")).unwrap_or_default();
                    let label = if section.is_empty() { label } else { format!("{section} › {label}") };
                    // Concealed (passwords) first.
                    Some((s(f, "type") != "CONCEALED", OpField { label, reference }))
                })
                .collect()
        })
        .unwrap_or_default();
    out.sort_by_key(|(plain, _)| *plain);
    Ok(out.into_iter().map(|(_, f)| f).collect())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn items_sorted_databases_first() {
        let json = r#"[
          {"id":"a1","title":"github","category":"LOGIN","vault":{"id":"v","name":"Private"}},
          {"id":"b2","title":"prod db","category":"DATABASE","vault":{"id":"v","name":"Eng"}},
          {"id":"c3","title":"Wifi","category":"WIRELESS_ROUTER","vault":{"id":"v","name":"Private"}}
        ]"#;
        let items = parse_items(json).unwrap();
        assert_eq!(items.iter().map(|i| i.title.as_str()).collect::<Vec<_>>(), ["prod db", "github", "Wifi"]);
        assert_eq!(items[0].vault, "Eng");
        assert!(parse_items("{}").is_err());
    }

    #[test]
    fn fields_have_labels_and_references_never_values() {
        let json = r#"{"id":"b2","fields":[
          {"id":"notesPlain","type":"STRING","purpose":"NOTES","label":"notesPlain","value":"x","reference":"op://Eng/prod db/notesPlain"},
          {"id":"username","type":"STRING","label":"username","value":"deploy","reference":"op://Eng/prod db/username"},
          {"id":"password","type":"CONCEALED","label":"password","value":"hunter2","reference":"op://Eng/prod db/password"},
          {"id":"h","type":"STRING","label":"host","section":{"id":"s","label":"server"},"value":"db","reference":"op://Eng/prod db/server/host"}
        ]}"#;
        let fs = parse_fields(json).unwrap();
        assert_eq!(fs[0], OpField { label: "password".into(), reference: "op://Eng/prod db/password".into() });
        assert_eq!(fs.iter().map(|f| f.label.as_str()).collect::<Vec<_>>(), ["password", "username", "server › host"]);
        assert!(!format!("{fs:?}").contains("hunter2"));
    }
}
