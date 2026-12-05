use std::collections::BTreeSet;
use std::{mem, ptr};

use crate::generate::Files;
use crate::json::quoted;
use crate::names::{Allocator, Map, ascii_words, server_identifier, type_identifier, unusable};
use crate::schema::{self, Kind, Literal, LiteralKind, Parsed};
use crate::share::{Catalog, DeclarationId, EXPORT_NAMES, Field, Merged, Rest, Scope, Type};
use crate::tools::{Doc, Refusal, Tool, Tools, doc, encode_tools, paragraphs, section};

pub const KEYWORDS: [&str; 35] = [
    "False", "None", "True", "and", "as", "assert", "async", "await", "break", "class", "continue",
    "def", "del", "elif", "else", "except", "finally", "for", "from", "global", "if", "import",
    "in", "is", "lambda", "nonlocal", "not", "or", "pass", "raise", "return", "try", "while",
    "with", "yield",
];

const MODULE_NAMES: [&str; 3] = ["Caller", "TOOLS", "ToolError"];

const BUILTINS: [&str; 7] = ["bool", "dict", "float", "int", "list", "object", "str"];
const TYPING: [&str; 10] = [
    "Any",
    "Literal",
    "Never",
    "NotRequired",
    "Protocol",
    "TypeAlias",
    "TypedDict",
    "Union",
    "Unpack",
    "overload",
];

#[derive(Clone, Copy)]
struct Spelling {
    builtins: &'static str,
    typing: &'static str,
}

const BARE: Spelling = Spelling {
    builtins: "",
    typing: "",
};
const QUALIFIED: Spelling = Spelling {
    builtins: "_builtins.",
    typing: "_typing.",
};

impl Spelling {
    fn imports(self) -> String {
        if self.typing.is_empty() {
            format!("from typing import {}", TYPING.join(", "))
        } else {
            "import builtins as _builtins\nimport typing as _typing".into()
        }
    }
}

const IMPORTS: &str = "# mypy: disable-error-code=overload-cannot-match
from __future__ import annotations

import builtins as _builtins
import json as _json
import re as _re
import typing as _typing";

const SDK_IMPORTS: &str = "from mcp.types import CallToolResult as _CallToolResult
from mcp.types import TextContent as _TextContent";

const STUB_IMPORTS: &str = "# mypy: disable-error-code=overload-cannot-match";

const CALLER: &str = "class Caller(_typing.Protocol):
    async def call_tool(self, name: _builtins.str, arguments: _builtins.dict[_builtins.str, _typing.Any] | None = None) -> _CallToolResult: ...

class ToolError(Exception):
    def __init__(self, tool: _builtins.str, result: _CallToolResult, message: _builtins.str) -> None:
        self.tool = tool
        self.result = result
        super().__init__(f\"{tool}: {message}\")

def _complete(tool: _builtins.str, result: _CallToolResult) -> _CallToolResult:
    if result.is_error:
        raise ToolError(tool, result, \" \".join(part.text for part in result.content if isinstance(part, _TextContent)) or \"tool failed\")
    return result

def _structured(tool: _builtins.str, result: _CallToolResult) -> _typing.Any:
    if _complete(tool, result).structured_content is None:
        raise ToolError(tool, result, \"the result has no structured content\")
    return result.structured_content

def _words(name: _builtins.str) -> _builtins.list[_builtins.str]:
    return _re.findall(\"[a-z0-9]+\", _re.sub(\"([a-z0-9])([A-Z])\", r\"\\1 \\2\", name).lower())

def _no_such_tool(name: _builtins.str, signatures: _builtins.list[_builtins.list[_builtins.str]]) -> _builtins.str:
    guess = set(_words(name))
    ranked = sorted(signatures, key=lambda tool: -sum(word in guess for word in _words(tool[0])))
    return f\"{name}: no such tool; the tools are \" + \", \".join(signature for _, signature in ranked)";

fn identifier(name: &str) -> bool {
    let mut bytes = name.bytes();
    bytes
        .next()
        .is_some_and(|first| first.is_ascii_alphabetic())
        && bytes.all(|b| b.is_ascii_alphanumeric() || b == b'_')
        && !KEYWORDS.contains(&name)
}

fn method_name(tool: &str) -> String {
    if identifier(tool) {
        return tool.to_string();
    }
    let mut method = ascii_words(tool).collect::<Vec<_>>().join("_");
    if method.is_empty() {
        method = "value".into();
    }
    if method.starts_with(|rune: char| rune.is_ascii_digit()) {
        method.insert(0, 'x');
    }
    if KEYWORDS.contains(&method.as_str()) {
        method.push('_');
    }
    method
}

fn block(header: &str, lines: &[String], indent: &str) -> String {
    if lines.is_empty() {
        format!("{header}\n{indent}pass")
    } else {
        format!("{header}\n{}", lines.join("\n"))
    }
}

fn union(spelling: Spelling, members: &[String]) -> String {
    let literal = format!("{}Literal[", spelling.typing);
    let (literals, others): (Vec<&String>, Vec<&String>) = members
        .iter()
        .partition(|member| member.starts_with(&literal));
    let values = literals
        .iter()
        .map(|member| &member[literal.len()..member.len() - 1]);
    let values = values.collect::<Vec<_>>().join(", ");
    let merged = (!literals.is_empty()).then(|| format!("{literal}{values}]"));
    let members = merged.into_iter().chain(others.into_iter().cloned());
    match members.collect::<Vec<_>>().as_slice() {
        [only] => only.clone(),
        members => format!("{}Union[{}]", spelling.typing, members.join(", ")),
    }
}

pub fn declares(value: &Parsed) -> bool {
    matches!(
        value.kind(),
        Kind::Object {
            rest: schema::Rest::Closed,
            ..
        }
    )
}

struct Emitter<'d> {
    scope: Scope<'d>,
    shapes: Vec<String>,
    emitted: BTreeSet<DeclarationId>,
    defined: BTreeSet<DeclarationId>,
    members: Map<*const Field, String>,
    merging: bool,
    spelling: Spelling,
}

impl Emitter<'_> {
    fn builtin(&self, name: &str) -> String {
        format!("{}{name}", self.spelling.builtins)
    }

    fn typing(&self, name: &str) -> String {
        format!("{}{name}", self.spelling.typing)
    }

    fn map(&self, item: &str) -> String {
        format!("{}[{}, {item}]", self.builtin("dict"), self.builtin("str"))
    }

    fn emit(&mut self, id: DeclarationId) {
        let value = &self.scope.declarations[id].value;
        self.emitted.insert(id);
        let merging = mem::replace(&mut self.merging, false);
        let name = self.scope.name(id).to_string();
        if let Type::Object {
            fields,
            rest: Rest::Closed,
        } = value
        {
            let members = self.members(fields, &name);
            self.typed_dict(&name, &members);
        } else {
            let rendered = self.render(value, &name);
            let alias = self.typing("TypeAlias");
            self.shapes.push(format!("{name}: {alias} = {rendered}"));
        }
        self.merging = merging;
        self.defined.insert(id);
    }

    fn emit_before_use(&mut self, id: DeclarationId) {
        if !self.scope.declarations[id].cyclic && !self.emitted.contains(&id) {
            self.emit(id);
        }
    }

    fn members<'t>(&mut self, fields: impl IntoIterator<Item = &'t Field>, name: &str) -> String {
        let members = fields.into_iter().map(|field| {
            let written = ptr::from_ref(field);
            if let Some(member) = self.members.get(&written) {
                return member.clone();
            }
            let name = format!("{name}{}", type_identifier(&field.name));
            let rendered = self.render(&field.value, &name);
            let key = quoted(&field.name);
            let member = if field.required {
                format!("{key}: {rendered}")
            } else {
                format!("{key}: {}[{rendered}]", self.typing("NotRequired"))
            };
            self.members.insert(written, member.clone());
            member
        });
        members.collect::<Vec<_>>().join(", ")
    }

    fn typed_dict(&mut self, name: &str, members: &str) {
        let (quoted, typed_dict) = (quoted(name), self.typing("TypedDict"));
        self.shapes
            .push(format!("{name} = {typed_dict}({quoted}, {{{members}}})"));
    }

    fn inline<'t>(&mut self, fields: impl IntoIterator<Item = &'t Field>, name: &str) -> String {
        let members = self.members(fields, name);
        let name = self.scope.names.unique(name);
        self.typed_dict(&name, &members);
        name
    }

    fn render(&mut self, value: &Type, name: &str) -> String {
        let declarations = self.scope.declarations;
        match value {
            Type::Declared(id) => {
                self.emit_before_use(*id);
                let name = self.scope.name(*id);
                if self.defined.contains(id) {
                    name.to_string()
                } else {
                    quoted(name)
                }
            }
            Type::Never => self.typing("Never"),
            Type::String => self.builtin("str"),
            Type::Integer => self.builtin("int"),
            Type::Number => self.builtin("float"),
            Type::Boolean => self.builtin("bool"),
            Type::Null => "None".into(),
            Type::Literal(Literal { kind, json }) => match kind {
                LiteralKind::Null => "None".into(),
                LiteralKind::String => format!("{}[{json}]", self.typing("Literal")),
                LiteralKind::Bool(true) => format!("{}[True]", self.typing("Literal")),
                LiteralKind::Bool(false) => format!("{}[False]", self.typing("Literal")),
                LiteralKind::Number if json != "-0" && !json.contains(['.', 'e', 'E']) => {
                    format!("{}[{json}]", self.typing("Literal"))
                }
                LiteralKind::Number => self.builtin("float"),
                LiteralKind::Composite => self.builtin("object"),
            },
            Type::Array(item) => {
                let item = self.render(item, &format!("{name}Item"));
                format!("{}[{item}]", self.builtin("list"))
            }
            Type::Tuple { .. } => format!("{}[{}]", self.builtin("list"), self.builtin("object")),
            Type::Union(items) if items.is_empty() => self.typing("Never"),
            Type::Union(items) => {
                let rendered: Vec<String> =
                    items.iter().map(|item| self.render(item, name)).collect();
                union(self.spelling, &rendered)
            }
            Type::Intersection(items) => {
                let merging = self.merging;
                if let [only @ Type::Declared(id)] = items.as_slice()
                    && closed(&declarations[*id].value)
                {
                    return self.render(only, name);
                }
                let Some(Merged { fields, .. }) =
                    declarations.merged(items, |base| !merging || !base.cyclic)
                else {
                    return self.builtin("object");
                };
                if fields.is_empty() {
                    return self.map(&self.builtin("object"));
                }
                for item in items {
                    if let Type::Declared(id) = item.unwrapped() {
                        self.emit_before_use(*id);
                    }
                }
                self.merging = true;
                let rendered = self.inline(fields, name);
                self.merging = merging;
                rendered
            }
            Type::Object {
                fields,
                rest: Rest::Closed,
            } => self.inline(fields, name),
            Type::Object { .. } => match value.map_value() {
                Some(item) => {
                    let item = self.render(item, &format!("{name}Value"));
                    self.map(&item)
                }
                None => self.map(&self.builtin("object")),
            },
            Type::Unknown => self.builtin("object"),
        }
    }

    fn input(&mut self, value: &Type, name: &str) -> (String, Vec<String>) {
        let declarations = self.scope.declarations;
        let (mut inputs, mut arguments) = (Vec::new(), Vec::new());
        let mut listed = BTreeSet::new();
        let mut pending = vec![value];
        while let Some(value) = pending.pop() {
            match value {
                Type::Declared(id) if !listed.insert(*id) => {}
                Type::Declared(id) if !closed(&declarations[*id].value) => {
                    pending.push(&declarations[*id].value);
                }
                Type::Union(items) if !items.is_empty() => pending.extend(items.iter().rev()),
                _ => {
                    let (input, argument) = match value.map_value() {
                        Some(item) => {
                            let item = self.render(item, &format!("{name}Value"));
                            (self.map(&item), item)
                        }
                        None => {
                            let input = self.render(value, name);
                            let argument = if self.scope.names.taken(&input) {
                                format!("{}[{input}]", self.typing("Unpack"))
                            } else {
                                self.builtin("object")
                            };
                            (input, argument)
                        }
                    };
                    inputs.push(input);
                    arguments.push(argument);
                }
            }
        }
        (union(self.spelling, &inputs), arguments)
    }
}

fn closed(value: &Type) -> bool {
    matches!(
        value,
        Type::Object {
            rest: Rest::Closed,
            ..
        }
    )
}

const WIDTH: usize = 80;

fn indent(line: &str) -> usize {
    line.len() - line.trim_start_matches(' ').len()
}

fn wrap(line: &str, hang: usize) -> Vec<String> {
    if line.chars().count() <= WIDTH {
        return vec![line.into()];
    }
    let (mut lines, mut current) = (Vec::new(), line[..indent(line)].to_string());
    for word in line.split_whitespace() {
        let fresh = current.trim_start().is_empty();
        if !fresh && current.chars().count() + 1 + word.chars().count() > WIDTH {
            lines.push(mem::replace(&mut current, " ".repeat(hang)));
        } else if !fresh {
            current.push(' ');
        }
        current.push_str(word);
    }
    lines.push(current);
    lines
}

fn docstring(tool: &Tool) -> String {
    let Doc {
        description,
        arguments,
        returns,
    } = doc(tool);
    let described = description.len();
    let field = |path: &str, note: &str| format!("        {path}: {note}");
    let lines = paragraphs([
        description,
        section(
            &["Args:", "    **arguments: The tool's arguments."],
            &arguments,
            field,
        ),
        section(
            &["Returns:", "    The tool's structured content."],
            &returns,
            field,
        ),
    ]);
    let mut source = Vec::new();
    for (i, line) in lines.iter().enumerate() {
        let quotes = if i == 0 { "\"\"\"" } else { "" };
        let line = line.replace('\\', "\\\\").replace('"', "\\\"");
        let line = format!("        {quotes}{line}");
        let hang = if i < described { 0 } else { 4 };
        source.extend(wrap(line.trim_end(), indent(&line) + hang));
    }
    match source.as_slice() {
        [] => String::new(),
        [line] if line.chars().count() + 3 <= WIDTH => format!("\n{line}\"\"\""),
        lines => format!("\n{}\n        \"\"\"", lines.join("\n")),
    }
}

fn write_method(
    spelling: Spelling,
    name: &str,
    tool: &Tool,
    method: &str,
    arguments: &[String],
) -> (String, String) {
    let docstring = docstring(tool);
    let name = quoted(name);
    let call = format!("await self._caller.call_tool({name}, {{**arguments}})");
    let output = format!("Outputs.{method}");
    let (returned, result) = if tool.output.is_some() {
        let cast = quoted(&output);
        (
            output.as_str(),
            format!("_typing.cast({cast}, _structured({name}, {call}))"),
        )
    } else {
        ("_CallToolResult", format!("_complete({name}, {call})"))
    };
    let signature = |argument: &str| {
        format!("    async def {method}(self, /, **arguments: {argument}) -> {returned}:")
    };
    let overload = format!("    @{}overload\n", spelling.typing);
    let decorator = if arguments.len() > 1 { &overload } else { "" };
    let declare = |(i, argument): (usize, &String)| {
        let body = if i == 0 && !docstring.is_empty() {
            &docstring
        } else {
            " ..."
        };
        format!("{decorator}{}{body}", signature(argument))
    };
    let stub = arguments.iter().enumerate().map(declare);
    let stub = stub.collect::<Vec<_>>().join("\n");
    let (overloads, argument) = match arguments {
        [argument] => (String::new(), argument.clone()),
        arguments => {
            let overloads = arguments
                .iter()
                .map(|argument| format!("{overload}{} ...\n", signature(argument)));
            (overloads.collect(), format!("{}object", spelling.builtins))
        }
    };
    let defined = format!(
        "{overloads}{}{docstring}\n        return {result}",
        signature(&argument)
    );
    (defined, stub)
}

fn declare_caller(spelling: Spelling) -> String {
    let (b, t) = (spelling.builtins, spelling.typing);
    format!(
        "class Caller({t}Protocol):
    async def call_tool(self, name: {b}str, arguments: {b}dict[{b}str, {t}Any] | None = None) -> _CallToolResult: ...

class ToolError(Exception):
    tool: {b}str
    result: _CallToolResult
    def __init__(self, tool: {b}str, result: _CallToolResult, message: {b}str) -> None: ..."
    )
}

pub fn package(name: &str, catalog: &Catalog, tools: &Tools) -> Result<Files, Refusal> {
    let class = server_identifier(name)?;
    let mut reserved = [EXPORT_NAMES.as_slice(), &MODULE_NAMES].concat();
    if KEYWORDS.contains(&class.as_str()) || reserved.contains(&class.as_str()) {
        let reason = format!("gives the Python class name {class}, which the module cannot use");
        return Err(unusable(name, &reason));
    }
    let methods = catalog.methods(method_name);
    let fields = catalog.tools.values().flat_map(|tool| tool.shapes());
    let fields = fields
        .flat_map(|shape| &shape.named)
        .map(|field| field.name.as_str());
    let mut members = methods
        .iter()
        .map(String::as_str)
        .chain(fields)
        .chain([class.as_str()]);
    let shadowed = members.any(|name| BUILTINS.contains(&name) || TYPING.contains(&name));
    let spelling = if shadowed { QUALIFIED } else { BARE };
    reserved.push(&class);
    reserved.extend(methods.iter().map(String::as_str));
    reserved.extend(BUILTINS.iter().chain(&TYPING).copied());
    let mut emitter = Emitter {
        scope: Scope::new(catalog, Allocator::reserving(&reserved)),
        shapes: Vec::new(),
        emitted: BTreeSet::new(),
        defined: BTreeSet::new(),
        members: Map::default(),
        merging: false,
        spelling,
    };
    let alias = format!("{}TypeAlias", spelling.typing);
    let mut exports: [Vec<String>; 4] = Default::default();
    let signatures = catalog.signatures(methods.iter().map(String::as_str), "**");
    let mut body = vec![format!(
        "class {class}:\n    def __init__(self, caller: Caller) -> None:\n        self._caller = caller\n\n    def __getattr__(self, name: _builtins.str) -> _typing.NoReturn:\n        raise _builtins.AttributeError(_no_such_tool(name, {signatures}))"
    )];
    let mut declared = vec![format!(
        "class {class}:\n    def __init__(self, caller: Caller) -> None: ..."
    )];
    for ((name, tool), method) in catalog.tools.iter().zip(&methods) {
        let prefix = type_identifier(name);
        for &id in tool.shapes().flat_map(|shape| &shape.declared) {
            if catalog.declarations[id].cyclic {
                emitter.emit(id);
            }
        }
        let (input, arguments) = emitter.input(&tool.input.value, &format!("{prefix}Input"));
        let output = tool.output.as_ref();
        let output = output.map(|shape| emitter.render(&shape.value, &format!("{prefix}Output")));
        let (defined, stub) = write_method(spelling, name, &tools[name], method, &arguments);
        body.push(defined);
        declared.push(stub);
        let rendered = [input].into_iter().chain(output);
        for (i, (shape, rendered)) in tool.shapes().zip(rendered).enumerate() {
            exports[i].push(format!("    {method}: {alias} = {rendered}"));
            let mut types = Vec::new();
            for Field { name, value, .. } in &shape.named {
                if identifier(name) {
                    let label = format!("{prefix}{}{}", EXPORT_NAMES[i], type_identifier(name));
                    let rendered = emitter.render(value, &label);
                    types.push(format!("        {name}: {alias} = {rendered}"));
                }
            }
            if !types.is_empty() {
                exports[i + 2].push(block(&format!("    class {method}:"), &types, "        "));
            }
        }
    }
    let mut types = emitter.shapes;
    for (name, lines) in EXPORT_NAMES.iter().zip(&exports) {
        types.push(block(&format!("class {name}:"), lines, "    "));
    }
    let (b, t) = (spelling.builtins, spelling.typing);
    let tools_type = format!("{b}list[{b}dict[{b}str, {t}Any]]");
    let imports = match spelling.typing {
        "" => format!("{IMPORTS}\n{}\n\n{SDK_IMPORTS}", spelling.imports()),
        _ => format!("{IMPORTS}\n\n{SDK_IMPORTS}"),
    };
    let mut module = vec![imports];
    module.extend(types.iter().cloned());
    module.push(format!(
        "TOOLS: {tools_type} = _json.loads({})",
        quoted(&encode_tools(tools))
    ));
    module.push(CALLER.to_string());
    module.extend(body);
    let stub_imports = format!(
        "{STUB_IMPORTS}\n{}\n\nfrom mcp.types import CallToolResult as _CallToolResult",
        spelling.imports()
    );
    let mut stub = vec![stub_imports];
    stub.extend(types);
    stub.push(format!("TOOLS: {tools_type}"));
    stub.push(declare_caller(spelling));
    stub.extend(declared);
    Ok(vec![
        ("__init__.py", module.join("\n\n") + "\n"),
        ("__init__.pyi", stub.join("\n\n") + "\n"),
    ])
}
