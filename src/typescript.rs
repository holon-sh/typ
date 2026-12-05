use std::fmt::Write;

use crate::generate::Files;
use crate::json::quoted;
use crate::names::Allocator;
use crate::schema::{Literal, LiteralKind};
use crate::share::{Catalog, EXPORT_NAMES, Field, Rest, Scope, Type};
use crate::tools::{
    Doc, Notes, Refusal, Tool, Tools, doc, encode_tools, paragraphs, plain, section,
};

const INDEX: &str = "// client(caller).<tool>(Inputs[tool]) resolves to Outputs[tool] (or callTool's result if absent) and throws ToolError if the tool fails. Full docs: client.d.mts.
export * from \"./client.mjs\";
";

const CLIENT: &str = r#"export class ToolError extends Error {
  constructor(tool, result, reason) {
    super(`${tool}: ${reason}`);
    this.name = "ToolError";
    this.tool = tool;
    this.result = result;
  }
}
const text = result => Array.isArray(result.content) ? result.content.filter(part => part.type === "text").map(part => part.text).join("\n") : "";
export function client(caller) {
  const call = async (tool, structured, input) => {
    const result = await caller.callTool({ name: tool, arguments: input });
    if (result.isError) throw new ToolError(tool, result, text(result) || "the tool failed");
    if (!structured) return result;
    if (typeof result.structuredContent !== "object" || result.structuredContent === null) throw new ToolError(tool, result, "the tool declares an output schema and its result has no structured content");
    return result.structuredContent;
  };
  return new Proxy(Object.fromEntries(tools.map(({ name, outputSchema }) => [name, (input = {}) => call(name, outputSchema !== undefined, input)])), {
    get(methods, key) {
      if (typeof key === "symbol" || key in methods || key === "then" || key === "toJSON") return methods[key];
      throw new ToolError(key, undefined, noSuchTool);
    },
  });
}
"#;

const CLIENT_TYPES: &str = "export interface Tool { readonly name: string; readonly inputSchema: { readonly [key: string]: unknown }; readonly outputSchema?: { readonly [key: string]: unknown } }
export declare const tools: readonly Tool[];
export interface Result { readonly [key: string]: unknown }
export interface Caller<R extends Result = Result> { callTool(params: { name: string; arguments?: Record<string, unknown> }): Promise<R> }
export declare class ToolError extends Error { readonly tool: string; readonly result: Result | undefined }
export type Client<R extends Result = Result> = { readonly [T in keyof Inputs]: (...input: {} extends Inputs[T] ? [input?: Inputs[T]] : [input: Inputs[T]]) => Promise<T extends keyof Outputs ? Outputs[T] : R> };
export declare function client<R extends Result>(caller: Caller<R>): Client<R>;
";

fn write_type(out: &mut String, value: &Type, scope: &Scope) {
    match value {
        Type::Declared(id) => out.push_str(scope.name(*id)),
        Type::Unknown => out.push_str("unknown"),
        Type::Never => out.push_str("never"),
        Type::String => out.push_str("string"),
        Type::Integer | Type::Number => out.push_str("number"),
        Type::Boolean => out.push_str("boolean"),
        Type::Null => out.push_str("null"),
        Type::Literal(Literal {
            kind: LiteralKind::Composite,
            ..
        }) => out.push_str("unknown"),
        Type::Literal(literal) => out.push_str(&literal.json),
        Type::Array(item) => {
            out.push_str("Array<");
            write_type(out, item, scope);
            out.push('>');
        }
        Type::Union(items) if items.is_empty() => out.push_str("never"),
        Type::Union(items) => write_list(out, items, " | ", scope),
        Type::Intersection(items) if items.is_empty() => out.push_str("unknown"),
        Type::Intersection(items) => write_list(out, items, " & ", scope),
        Type::Tuple { prefix, min, rest } => {
            out.push('[');
            for (i, item) in prefix.iter().enumerate() {
                if i > 0 {
                    out.push_str(", ");
                }
                write_type(out, item, scope);
                if i as i64 >= *min {
                    out.push('?');
                }
            }
            let separator = if prefix.is_empty() { "..." } else { ", ..." };
            match rest {
                Rest::Closed => {}
                Rest::Implicit => {
                    out.push_str(separator);
                    out.push_str("unknown[]");
                }
                Rest::Open { value, recursive } => {
                    let (open, close) = if *recursive {
                        ("", "[]")
                    } else {
                        ("Array<", ">")
                    };
                    out.push_str(separator);
                    out.push_str(open);
                    write_type(out, value, scope);
                    out.push_str(close);
                }
            }
            out.push(']');
        }
        Type::Object { fields, rest } => {
            let item = match rest {
                Rest::Closed => None,
                Rest::Implicit | Rest::Open { .. } => {
                    Some(value.map_value().unwrap_or(&Type::Unknown))
                }
            };
            write_object(out, fields, item, scope);
        }
    }
}

fn key(name: &str) -> String {
    let mut runes = name.chars();
    let start = |rune: char| rune.is_ascii_alphabetic() || matches!(rune, '_' | '$');
    if runes.next().is_some_and(start) && runes.all(|rune| start(rune) || rune.is_ascii_digit()) {
        return name.into();
    }
    quoted(name)
}

fn write_object(out: &mut String, fields: &[Field], item: Option<&Type>, scope: &Scope) {
    out.push_str("{ ");
    for field in fields {
        out.push_str(&key(&field.name));
        if !field.required {
            out.push('?');
        }
        out.push_str(": ");
        write_type(out, &field.value, scope);
        out.push_str("; ");
    }
    if let Some(item) = item {
        out.push_str("[key: string]: ");
        write_type(out, item, scope);
        out.push_str("; ");
    }
    out.push('}');
}

fn write_list(out: &mut String, items: &[Type], separator: &str, scope: &Scope) {
    out.push('(');
    for (i, item) in items.iter().enumerate() {
        if i > 0 {
            out.push_str(separator);
        }
        write_type(out, item, scope);
    }
    out.push(')');
}

fn write_summary(out: &mut String, tool: &Tool) {
    let lines = tool
        .description
        .as_deref()
        .unwrap_or_default()
        .trim()
        .lines();
    let paragraph: Vec<&str> = lines
        .map(str::trim)
        .take_while(|line| !line.is_empty())
        .collect();
    if let Some(sentence) = plain(&paragraph.join(" ")).split_inclusive(". ").next() {
        let _ = writeln!(
            out,
            "  /** {} */",
            sentence.trim_end().replace("*/", "*\\/")
        );
    }
}

// Facts that say nothing to a caller: pydantic's default for an optional
// argument, and the safe-integer bounds zod gives every integer.
const IMPLIED: [&str; 3] = [
    "default null",
    "maximum 9007199254740991",
    "minimum -9007199254740991",
];

fn facts_comment(arguments: &Notes) -> String {
    let facts: Vec<String> = arguments
        .iter()
        .filter_map(|note| {
            let facts = note.facts.iter().map(String::as_str);
            let facts: Vec<&str> = facts.filter(|fact| !IMPLIED.contains(fact)).collect();
            (!facts.is_empty()).then(|| format!("{}: {}", note.path, facts.join(", ")))
        })
        .collect();
    if facts.is_empty() {
        return String::new();
    }
    format!(" // {}", facts.join("; "))
}

fn write_doc(out: &mut String, name: &str, doc: Doc) {
    let Doc {
        description,
        arguments,
        returns,
    } = doc;
    let parameter = |path: &str, note: &str| format!("@param input.{path} - {note}");
    let arguments = section(
        &["@param input - The tool's arguments."],
        &arguments,
        parameter,
    );
    let field = |path: &str, note: &str| format!("- {path}: {note}");
    let returns = section(
        &["@returns The tool's structured content."],
        &returns,
        field,
    );
    let lines = paragraphs([description, [arguments, returns].concat()]);
    if lines.is_empty() {
        return;
    }
    out.push_str("  /**\n");
    for line in &lines {
        let line = format!("   * {}", line.replace("*/", "*\\/"));
        let _ = writeln!(out, "{}", line.trim_end());
    }
    let _ = writeln!(out, "   */\n  {}: Client[{}];", key(name), quoted(name));
}

fn write_types(catalog: &Catalog, tools: &Tools, scope: &Scope) -> [String; 2] {
    let mut types = String::new();
    let mut imported = vec!["Inputs", "Outputs"];
    let mut exports = EXPORT_NAMES.map(|name| format!("export interface {name} {{\n"));
    let mut docs = String::from("export interface Docs {\n");
    for (name, tool) in &catalog.tools {
        let doc = doc(&tools[name]);
        let comments = [facts_comment(&doc.arguments), String::new()];
        write_summary(&mut exports[0], &tools[name]);
        write_doc(&mut docs, name, doc);
        for (index, shape) in tool.shapes().enumerate() {
            for &id in &shape.declared {
                imported.push(scope.name(id));
                let _ = write!(types, "export type {} = ", scope.name(id));
                write_type(&mut types, &catalog.declarations[id].value, scope);
                types.push_str(";\n");
            }
            let name = key(name);
            let _ = write!(exports[index], "  {name}: ");
            write_type(&mut exports[index], &shape.value, scope);
            let _ = writeln!(exports[index], ";{}", comments[index]);
            if shape.named.is_empty() {
                continue;
            }
            let _ = write!(exports[index + 2], "  {name}: ");
            write_object(&mut exports[index + 2], &shape.named, None, scope);
            exports[index + 2].push_str(";\n");
        }
    }
    let [inputs, outputs, input_types, output_types] = exports.map(|export| export + "}\n");
    let imported = imported.join(", ");
    [
        format!(
            "import type {{ {imported} }} from \"./index.mjs\";\n{CLIENT_TYPES}{input_types}{output_types}{docs}}}\n"
        ),
        format!("{INDEX}{inputs}{outputs}{types}"),
    ]
}

pub fn package(_: &str, catalog: &Catalog, tools: &Tools) -> Result<Files, Refusal> {
    let scope = Scope::new(catalog, Allocator::reserving(&EXPORT_NAMES));
    let [client, index] = write_types(catalog, tools, &scope);
    let no_such_tool = quoted(&catalog.no_such_tool(catalog.tools.keys().map(String::as_str), ""));
    let tools = quoted(&encode_tools(tools));
    Ok(vec![
        ("client.d.mts", client),
        (
            "index.mjs",
            format!(
                "export const tools = JSON.parse({tools});\nconst noSuchTool = {no_such_tool};\n{CLIENT}"
            ),
        ),
        ("index.d.mts", index),
    ])
}
