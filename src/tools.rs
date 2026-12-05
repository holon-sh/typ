use std::collections::BTreeMap;

use crate::json::{Object, Value, encode, quoted};
use crate::schema::{DEPTH_LIMIT, locate};
use crate::wire;

pub struct Refusal(pub String);

macro_rules! refuse {
    ($($argument:tt)*) => {
        return Err(crate::tools::Refusal(format!($($argument)*)))
    };
}
pub(crate) use refuse;

pub struct Tool {
    pub description: Option<String>,
    pub input: Value,
    pub output: Option<Value>,
}

pub type Tools = BTreeMap<String, Tool>;

fn valid_mcp_name(name: &str) -> bool {
    !name.is_empty() && name.len() <= 1024 && !name.contains(['\0', '\r', '\n'])
}

pub fn decode_tool(mut listed: wire::Tool) -> Result<(String, Tool), Refusal> {
    let name = listed.name;
    if !valid_mcp_name(&name) {
        refuse!("tool name {} is not a valid MCP name", quoted(&name));
    }
    let Some(Value::Object(input)) = &mut listed.input else {
        refuse!("{name}: inputSchema must be an object");
    };
    let (None | Some(Value::Object(_))) = listed.output else {
        refuse!("{name}: outputSchema must be an object");
    };
    let typed = input
        .entry("type".into())
        .or_insert_with(|| Value::String("object".into()));
    if !matches!(typed, Value::String(typed) if typed == "object") {
        refuse!("{name}: inputSchema must have type object");
    }
    let input = Value::Object(std::mem::take(input));
    let tool = Tool {
        description: listed.description,
        input,
        output: listed.output,
    };
    Ok((name, tool))
}

pub fn decode_tools(listed: Vec<wire::Tool>) -> Result<Tools, Refusal> {
    let mut tools = Tools::new();
    for tool in listed {
        let (name, tool) = decode_tool(tool)?;
        if tools.contains_key(&name) {
            refuse!("tool {name} is listed twice");
        }
        tools.insert(name, tool);
    }
    Ok(tools)
}

pub fn encode_tools(tools: &Tools) -> String {
    let tools: Vec<String> = tools
        .iter()
        .map(|(name, Tool { input, output, .. })| {
            let output = output.iter().map(encode);
            let output = output.map(|output| format!(",\"outputSchema\":{output}"));
            format!(
                "{{\"inputSchema\":{},\"name\":{}{}}}",
                encode(input),
                quoted(name),
                output.collect::<String>()
            )
        })
        .collect();
    format!("[{}]", tools.join(","))
}

const TYPED: [&str; 16] = [
    "additionalProperties",
    "allOf",
    "anyOf",
    "const",
    "description",
    "enum",
    "items",
    "oneOf",
    "prefixItems",
    "properties",
    "propertyNames",
    "required",
    "title",
    "type",
    "unevaluatedItems",
    "unevaluatedProperties",
];

pub struct Note {
    pub path: String,
    pub description: String,
    pub facts: Vec<String>,
}

impl Note {
    fn text(&self) -> String {
        if self.facts.is_empty() {
            return self.description.clone();
        }
        let text = format!("{} ({})", self.description, self.facts.join(", "));
        text.trim_start().into()
    }
}

pub type Notes = Vec<Note>;

pub struct Doc {
    pub description: Vec<String>,
    pub arguments: Notes,
    pub returns: Notes,
}

pub fn doc(tool: &Tool) -> Doc {
    let description = tool.description.iter().flat_map(|text| text.trim().lines());
    Doc {
        description: description.map(plain).collect(),
        arguments: notes(&tool.input),
        returns: tool.output.as_ref().map(notes).unwrap_or_default(),
    }
}

pub fn section(lead: &[&str], notes: &Notes, item: impl Fn(&str, &str) -> String) -> Vec<String> {
    if notes.is_empty() {
        return Vec::new();
    }
    let items = notes.iter().map(|note| item(&note.path, &note.text()));
    lead.iter()
        .map(|line| line.to_string())
        .chain(items)
        .collect()
}

pub fn paragraphs<const N: usize>(blocks: [Vec<String>; N]) -> Vec<String> {
    let blocks: Vec<_> = blocks
        .into_iter()
        .filter(|block| !block.is_empty())
        .collect();
    blocks.join(&String::new())
}

pub fn plain(line: &str) -> String {
    let unsafe_in_source =
        |rune: char| rune.is_control() || matches!(rune, '\u{2028}' | '\u{2029}' | '\u{feff}');
    line.replace(unsafe_in_source, " ").trim_end().into()
}

fn notes(schema: &Value) -> Notes {
    let mut notes = Notes::new();
    walk(schema, schema, "", 0, &mut Vec::new(), &mut notes);
    notes
}

fn walk<'v>(
    root: &'v Value,
    schema: &'v Value,
    path: &str,
    depth: usize,
    followed: &mut Vec<&'v str>,
    notes: &mut Notes,
) {
    let Value::Object(schema) = schema else {
        return;
    };
    if depth > DEPTH_LIMIT {
        return;
    }
    let (description, facts) = (description(schema), facts(schema));
    if !path.is_empty() && !(description.is_empty() && facts.is_empty()) {
        let path = plain(path);
        match notes.iter_mut().find(|note| note.path == path) {
            Some(note) => {
                if !note.description.contains(&description) {
                    note.description = format!("{} {description}", note.description).trim().into();
                }
                for fact in facts {
                    if !note.facts.contains(&fact) {
                        note.facts.push(fact);
                    }
                }
            }
            None => notes.push(Note {
                path,
                description,
                facts,
            }),
        }
    }
    if let Some(Value::String(pointer)) = schema.get("$ref")
        && !followed.contains(&pointer.as_str())
        && let Some((target, _)) = pointer.strip_prefix('#').and_then(|at| locate(root, at))
    {
        followed.push(pointer);
        walk(root, target, path, depth + 1, followed, notes);
    }
    if let Some(Value::Object(properties)) = schema.get("properties") {
        for (name, value) in properties {
            let path = if path.is_empty() {
                name.clone()
            } else {
                format!("{path}.{name}")
            };
            walk(root, value, &path, depth + 1, followed, notes);
        }
    }
    if let Some(items) = schema.get("items") {
        let path = format!("{path}[]");
        walk(root, items, &path, depth + 1, followed, notes);
    }
    for key in ["allOf", "anyOf", "oneOf"] {
        if let Some(Value::Array(branches)) = schema.get(key) {
            for branch in branches {
                walk(root, branch, path, depth + 1, followed, notes);
            }
        }
    }
}

fn description(schema: &Object) -> String {
    match schema.get("description") {
        Some(Value::String(text)) => plain(&text.split_whitespace().collect::<Vec<_>>().join(" ")),
        _ => String::new(),
    }
}

fn facts(schema: &Object) -> Vec<String> {
    let scalar = |value: &Value| !matches!(value, Value::Array(_) | Value::Object(_));
    schema
        .iter()
        .filter(|(key, value)| {
            !key.starts_with('$')
                && !TYPED.contains(&key.as_str())
                && match value {
                    Value::Array(items) => items.iter().all(scalar),
                    value => scalar(value),
                }
        })
        .map(|(key, value)| plain(&format!("{key} {}", encode(value))))
        .collect()
}
