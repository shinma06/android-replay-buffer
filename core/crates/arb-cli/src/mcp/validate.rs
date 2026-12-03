use serde_json::{Value, json};

/// A validation failure carries the public field names, machine-readable evidence and a remedy.
#[derive(Debug)]
pub(super) struct Violation {
    pub(super) message: String,
    pub(super) details: Value,
    pub(super) hint: String,
}

impl std::fmt::Display for Violation {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "{}", self.message)
    }
}

impl Violation {
    pub(super) fn new(message: String, details: Value, hint: String) -> Self {
        Self {
            message,
            details,
            hint,
        }
    }
    /// Names that exclude each other were supplied together.
    pub(super) fn conflicts(names: &[&str]) -> Self {
        let fields = names.join(", ");
        Self::new(
            format!("{fields} cannot be combined."),
            json!({"conflicts":names}),
            format!("Pass {} of {fields}.", one_of(names)),
        )
    }
    fn missing(field: &str) -> Self {
        Self::new(
            format!("{field} is required."),
            json!({"field":field,"missing":field}),
            format!("Pass {field}."),
        )
    }
    fn range(field: &str, got: &Value, min: &Value, max: &Value) -> Self {
        Self::bounds(field, got, min, max, "value", "")
    }
    fn count(field: &str, got: &Value, min: &Value, max: &Value) -> Self {
        Self::bounds(field, got, min, max, "item count", " items")
    }
    fn beyond_64_bits(field: &str, got: &Value, min: &Value, max: &Value) -> Self {
        let min = if min.is_null() {
            json!(i64::MIN)
        } else {
            min.clone()
        };
        let max = if max.is_null() {
            json!(u64::MAX)
        } else {
            max.clone()
        };
        let range = format!("{min}..={max}");
        Self::new(
            format!(
                "{field} is an integer beyond the 64-bit range (received as {got}), outside {range}."
            ),
            json!({"field":field,"got":got,"min":min,"max":max}),
            format!("Pass {field} within {range}."),
        )
    }
    fn bounds(field: &str, got: &Value, min: &Value, max: &Value, noun: &str, unit: &str) -> Self {
        let range = match (min.is_null(), max.is_null()) {
            (false, false) => format!("{min}..={max}{unit}"),
            (true, _) => format!("<= {max}{unit}"),
            _ => format!(">= {min}{unit}"),
        };
        let mut details = json!({"field":field,"got":got});
        if !min.is_null() {
            details["min"] = min.clone();
        }
        if !max.is_null() {
            details["max"] = max.clone();
        }
        Self::new(
            format!("{field} {noun} {got} is outside {range}."),
            details,
            format!("Pass {field} within {range}."),
        )
    }
}

/// How many of `names` may be supplied, as a phrase.
pub(super) fn one_of(names: &[&str]) -> &'static str {
    if names.len() > 2 { "only one" } else { "one" }
}

fn value_type(v: &Value) -> &'static str {
    match v {
        Value::Object(_) => "object",
        Value::Array(_) => "array",
        Value::String(_) => "string",
        Value::Bool(_) => "boolean",
        Value::Null => "null",
        Value::Number(n) if n.is_i64() || n.is_u64() => "integer",
        Value::Number(_) => "number",
    }
}

fn matches_type(kind: &str, v: &Value) -> bool {
    match kind {
        "object" => v.is_object(),
        "array" => v.is_array(),
        "null" => v.is_null(),
        "string" => v.is_string(),
        "integer" => v.is_i64() || v.is_u64(),
        "number" => v.is_number(),
        "boolean" => v.is_boolean(),
        _ => false,
    }
}

pub(super) fn validate(schema: &Value, v: &Value, path: &str) -> Result<(), Violation> {
    validate_node(schema, v, path, schema)
}

fn validate_node(schema: &Value, v: &Value, path: &str, root: &Value) -> Result<(), Violation> {
    let field = path.strip_prefix("arguments.").unwrap_or(path);
    if let Some(reference) = schema["$ref"].as_str() {
        let definition = reference
            .strip_prefix('#')
            .and_then(|pointer| root.pointer(pointer))
            .expect("catalog references must resolve locally");
        validate_node(definition, v, path, root)?;
    }
    validate_value(schema, v, field)?;
    validate_object(schema, v, path, root)?;
    if let Some(a) = v.as_array() {
        let len = u64::try_from(a.len()).unwrap_or(u64::MAX);
        if schema["minItems"].as_u64().is_some_and(|n| len < n)
            || schema["maxItems"].as_u64().is_some_and(|n| len > n)
        {
            return Err(Violation::count(
                field,
                &json!(len),
                &schema["minItems"],
                &schema["maxItems"],
            ));
        }
        if let Some(items) = schema.get("items") {
            for (i, x) in a.iter().enumerate() {
                validate_node(items, x, &format!("{path}[{i}]"), root)?;
            }
        }
    }
    validate_combinations(schema, v, path, root)
}

fn required_names(schema: &Value) -> impl Iterator<Item = &str> {
    schema["required"]
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(Value::as_str)
}

fn validate_combinations(
    schema: &Value,
    v: &Value,
    path: &str,
    root: &Value,
) -> Result<(), Violation> {
    for part in schema["allOf"].as_array().into_iter().flatten() {
        validate_node(part, v, path, root)?;
    }
    for key in ["anyOf", "oneOf"] {
        if let Some(options) = schema[key].as_array() {
            let matched: Vec<_> = options
                .iter()
                .filter(|s| validate_node(s, v, path, root).is_ok())
                .collect();
            if key == "oneOf" && matched.len() > 1 {
                let conflicts: Vec<_> = matched.iter().flat_map(|s| required_names(s)).collect();
                return Err(Violation::conflicts(&conflicts));
            }
            if matched.is_empty() {
                let labels: Vec<_> = options
                    .iter()
                    .map(|s| {
                        required_names(s)
                            .map(|k| match s["properties"][k].get("const") {
                                Some(value) => format!("{k}={value}"),
                                None => k.to_owned(),
                            })
                            .collect::<Vec<_>>()
                            .join(" + ")
                    })
                    .collect();
                let names: Vec<_> = options.iter().flat_map(required_names).collect();
                let detail = if key == "oneOf" {
                    "one_of_required"
                } else {
                    "any_of_required"
                };
                let choice = labels.join(" or ");
                let hint = format!(
                    "Pass {} of: {choice}.",
                    if key == "oneOf" {
                        "exactly one"
                    } else {
                        "at least one"
                    }
                );
                return Err(Violation::new(
                    format!("{path} requires {choice}."),
                    json!({detail:names}),
                    hint,
                ));
            }
        }
    }
    if schema
        .get("not")
        .is_some_and(|s| validate_node(s, v, path, root).is_ok())
    {
        let fields: Vec<_> = schema["not"]["required"]
            .as_array()
            .into_iter()
            .flatten()
            .filter_map(Value::as_str)
            .collect();
        return Err(Violation::conflicts(&fields));
    }
    if schema
        .get("if")
        .is_some_and(|s| validate_node(s, v, path, root).is_ok())
    {
        validate_node(&schema["then"], v, path, root)?;
    }
    Ok(())
}

fn validate_value(schema: &Value, v: &Value, field: &str) -> Result<(), Violation> {
    let kind = &schema["type"];
    let wants_integer = kind == "integer"
        || kind
            .as_array()
            .is_some_and(|ks| ks.iter().any(|k| k == "integer"));
    if wants_integer
        && v.is_f64()
        && v.as_f64()
            .is_some_and(|n| n <= -9_223_372_036_854_775_808.0 || n >= 18_446_744_073_709_551_616.0)
    {
        return Err(Violation::beyond_64_bits(
            field,
            v,
            &schema["minimum"],
            &schema["maximum"],
        ));
    }
    let correct = if let Some(k) = kind.as_str() {
        matches_type(k, v)
    } else {
        kind.as_array().is_none_or(|ks| {
            ks.iter()
                .filter_map(Value::as_str)
                .any(|k| matches_type(k, v))
        })
    };
    if !correct {
        let actual = value_type(v);
        return Err(Violation::new(
            format!("{field} must be {kind}, got {actual}."),
            json!({"field":field,"expected":kind,"actual":actual}),
            format!("Pass {field} as {kind}."),
        ));
    }
    if schema.get("const").is_some_and(|c| c != v)
        || schema["enum"].as_array().is_some_and(|a| !a.contains(v))
    {
        let allowed = schema
            .get("enum")
            .cloned()
            .unwrap_or_else(|| json!([schema["const"]]));
        return Err(Violation::new(
            format!("{field} value {v} is not one of {allowed}."),
            json!({"field":field,"allowed":allowed,"got":v}),
            format!("Pick {field} from {allowed}."),
        ));
    }
    if let (Some(s), Some(p)) = (v.as_str(), schema["pattern"].as_str())
        && !regex_lite::Regex::new(p)
            .expect("valid schema pattern")
            .is_match(s)
    {
        if let Some(words) = case_insensitive_words(p) {
            let allowed = json!(words);
            return Err(Violation::new(
                format!("{field} value {v} is not one of {allowed} (case-insensitive)."),
                json!({"field":field,"allowed":allowed,"got":v}),
                format!("Pick {field} from {allowed} (case-insensitive)."),
            ));
        }
        return Err(Violation::new(
            format!("{field} value {v} does not match {p}."),
            json!({"field":field,"pattern":p,"got":v}),
            format!("Pass {field} matching {p}."),
        ));
    }
    if let Some(n) = v.as_number().and_then(serde_json::Number::as_i128)
        && (schema["minimum"]
            .as_number()
            .and_then(serde_json::Number::as_i128)
            .is_some_and(|m| n < m)
            || schema["maximum"]
                .as_number()
                .and_then(serde_json::Number::as_i128)
                .is_some_and(|m| n > m))
    {
        return Err(Violation::range(
            field,
            v,
            &schema["minimum"],
            &schema["maximum"],
        ));
    }
    Ok(())
}

/// Words of a case-insensitive enumeration written as `^([Aa]|[Bb][Cc])$`, in upper case.
fn case_insensitive_words(pattern: &str) -> Option<Vec<String>> {
    let body = pattern.strip_prefix("^(")?.strip_suffix(")$")?;
    body.split('|')
        .map(|word| {
            let chars: Vec<char> = word.chars().collect();
            let letters: Option<String> = chars
                .chunks(4)
                .map(|c| match c {
                    ['[', upper, lower, ']']
                        if upper.is_ascii_uppercase() && upper.to_ascii_lowercase() == *lower =>
                    {
                        Some(*upper)
                    }
                    _ => None,
                })
                .collect();
            letters.filter(|w| !w.is_empty())
        })
        .collect()
}

// Our closed composed record schemas declare fields in properties and allOf/$ref branches.
fn declares_field(schema: &Value, key: &str, root: &Value) -> bool {
    schema["properties"].get(key).is_some()
        || schema["$ref"]
            .as_str()
            .and_then(|r| root.pointer(r.strip_prefix('#')?))
            .is_some_and(|sub| declares_field(sub, key, root))
        || schema["allOf"]
            .as_array()
            .is_some_and(|parts| parts.iter().any(|sub| declares_field(sub, key, root)))
}

// Property names are ASCII. Limit edit-distance work to the length of a known
// name plus two, even for very long untrusted argument names.
fn suggestion<'a>(unknown: &str, properties: &'a Value) -> Option<&'a str> {
    closest(unknown, properties.as_object()?.keys().map(String::as_str))
}

pub(super) fn closest<'a>(
    unknown: &str,
    names: impl IntoIterator<Item = &'a str>,
) -> Option<&'a str> {
    names
        .into_iter()
        .filter_map(|name| {
            let gap = name.len().abs_diff(unknown.len());
            let prefix =
                !unknown.is_empty() && (name.starts_with(unknown) || unknown.starts_with(name));
            let distance = if prefix {
                gap
            } else {
                if gap > 2 || !unknown.is_ascii() {
                    return None;
                }
                let mut row: Vec<_> = (0..=name.len()).collect();
                for (i, a) in unknown.bytes().enumerate() {
                    let mut diagonal = row[0];
                    row[0] = i + 1;
                    for (j, b) in name.bytes().enumerate() {
                        let previous = row[j + 1];
                        row[j + 1] = (diagonal + usize::from(a != b)).min(previous.min(row[j]) + 1);
                        diagonal = previous;
                    }
                }
                *row.last()?
            };
            (distance <= 2 || prefix).then_some((distance, name))
        })
        .min()
        .map(|(_, name)| name)
}

fn validate_object(schema: &Value, v: &Value, path: &str, root: &Value) -> Result<(), Violation> {
    if let Some(obj) = v.as_object() {
        for k in schema["required"]
            .as_array()
            .into_iter()
            .flatten()
            .filter_map(Value::as_str)
        {
            if !obj.contains_key(k) {
                return Err(Violation::missing(k));
            }
        }
        for (k, x) in obj {
            if let Some(sub) = schema["properties"].get(k) {
                validate_node(sub, x, &format!("{path}.{k}"), root)?;
            } else if schema["additionalProperties"] == false
                || (schema["unevaluatedProperties"] == false && !declares_field(schema, k, root))
            {
                let mut details = json!({"field":k,"unknown":k});
                let hint = if let Some(name) = suggestion(k, &schema["properties"]) {
                    details["suggestions"] = json!([name]);
                    format!("Did you mean '{name}'?")
                } else {
                    format!("Remove {k}.")
                };
                return Err(Violation::new(
                    format!("{path} has an unknown argument {k}."),
                    details,
                    hint,
                ));
            } else if schema["additionalProperties"].is_object() {
                validate_node(
                    &schema["additionalProperties"],
                    x,
                    &format!("{path}.{k}"),
                    root,
                )?;
            }
        }
        for k in obj.keys() {
            if let Some(keys) = schema["dependentRequired"][k].as_array() {
                for dep in keys.iter().filter_map(Value::as_str) {
                    if !obj.contains_key(dep) {
                        return Err(Violation::new(
                            format!("{k} requires {dep}."),
                            json!({"field":k,"missing":dep}),
                            format!("Pass {k} together with {dep}."),
                        ));
                    }
                }
            }
        }
    }
    Ok(())
}
