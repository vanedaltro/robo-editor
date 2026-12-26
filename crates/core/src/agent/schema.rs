//! Checks arguments against the part of JSON Schema that our tools use, so
//! that each tool can rely on them and all of them complain alike.

use anyhow::{Result, bail};
use serde_json::Value;

pub fn validate(schema: &Value, value: &Value, at: &str) -> Result<()> {
    let place = if at.is_empty() { "The arguments" } else { at };
    let types: Vec<&str> = match &schema["type"] {
        Value::Array(a) => a.iter().filter_map(Value::as_str).collect(),
        t => t.as_str().into_iter().collect(),
    };
    let fits = |t: &str| match t {
        "object" => value.is_object(),
        "array" => value.is_array(),
        "string" => value.is_string(),
        "number" => value.is_number(),
        "integer" => value.as_f64().is_some_and(|n| n.fract() == 0. && n.abs() < 1e9),
        "boolean" => value.is_boolean(),
        _ => false,
    };
    if !types.iter().any(|t| fits(t)) {
        bail!("{place} must be {}.", types.join(" or "));
    }
    if let Some(allowed) = schema["enum"].as_array().filter(|a| !a.contains(value)) {
        bail!("{place} must be one of {}.", allowed.iter().map(Value::to_string).collect::<Vec<_>>().join(", "));
    }
    if let Some(n) = value.as_f64() {
        let limit = |name: &str| schema[name].as_f64();
        if limit("minimum").is_some_and(|m| n < m) || limit("maximum").is_some_and(|m| n > m) {
            let end = |name| limit(name).map_or("any".into(), |m| m.to_string());
            bail!("{place} must lie between {} and {}.", end("minimum"), end("maximum"));
        }
    }
    if let Some(items) = value.as_array() {
        if schema["maxItems"].as_u64().is_some_and(|m| items.len() as u64 > m) {
            bail!("{place} can have {} entries at most.", schema["maxItems"]);
        }
        if schema["minItems"].as_u64().is_some_and(|m| (items.len() as u64) < m) {
            bail!("{place} needs {} entries at least.", schema["minItems"]);
        }
        for (i, v) in items.iter().enumerate() {
            validate(&schema["items"], v, &format!("{at}[{i}]"))?;
        }
    }
    if let Some(fields) = value.as_object() {
        let known = &schema["properties"];
        let name = |k: &str| if at.is_empty() { k.to_string() } else { format!("{at}.{k}") };
        for (k, v) in fields {
            // Names that are not fixed, such as those of numbers to set.
            if known[k].is_null() && schema["additionalProperties"].is_object() {
                validate(&schema["additionalProperties"], v, &name(k))?;
                continue;
            }
            if known[k].is_null() {
                let names: Vec<&str> = known.as_object().into_iter().flatten().map(|p| p.0.as_str()).collect();
                bail!("{} is not known here. Use: {}.", name(k), if names.is_empty() { "no arguments".into() } else { names.join(", ") });
            }
            validate(&known[k], v, &name(k))?;
        }
        for k in schema["required"].as_array().into_iter().flatten().filter_map(Value::as_str) {
            if !fields.contains_key(k) {
                bail!("{} is missing.", name(k));
            }
        }
    }
    Ok(())
}
