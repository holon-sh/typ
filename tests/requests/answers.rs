use std::collections::{BTreeMap, BTreeSet};

use crate::{TARGETS, files, generate, named, quoted, run};

fn check(tools: &str) -> String {
    format!(r#"{{"check": {tools}}}"#)
}

fn property(schema: &str) -> String {
    format!(r#"{{"type": "object", "properties": {{"p": {schema}}}}}"#)
}

fn tool(input: &str) -> String {
    format!(r#"[{{"name": "t", "inputSchema": {input}}}]"#)
}

fn input(target: &str, schema: &str) -> String {
    generate(target, "x", &tool(schema))
}

fn types(target: &str, schema: &str) -> String {
    let file = match target {
        "typescript" => "index.d.mts",
        "python" => "__init__.py",
        _ => "types.go",
    };
    files(&input(target, schema)).remove(file).unwrap()
}

fn declared<'t>(types: &'t str, prefix: &str) -> BTreeSet<&'t str> {
    types
        .lines()
        .filter_map(|line| line.strip_prefix(prefix)?.split([' ', ':']).next())
        .collect()
}

const TYPESCRIPT_INPUT: &str = "export type Input";
const GO_INPUT: &str = "type Input";

fn arrays(depth: usize, items: &str) -> String {
    r#"{"type": "array", "items": "#.repeat(depth) + items + &"}".repeat(depth)
}

#[test]
fn a_request_that_breaks_a_rule_is_refused() {
    let property = |schema: &str| input("go", &property(schema));
    assert!(run(&generate("go", "x", &named(["read"]))).is_ok());
    for (rule, request) in [
        ("nothing", String::new()),
        ("no function", "{}".into()),
        ("not an object", "[]".into()),
        ("unknown function", r#"{"check_tools": []}"#.into()),
        ("two functions", r#"{"check": [], "check": []}"#.into()),
        ("text after the request", r#"{"check": []} {}"#.into()),
        ("unknown target", generate("wasm", "x", "[]")),
        ("tools null", generate("go", "x", "null")),
        ("unknown member", generate("go", "x", r#"[], "app": "a""#)),
        (
            "no target",
            r#"{"generate": {"name": "x", "tools": []}}"#.into(),
        ),
        (
            "no name",
            r#"{"generate": {"target": "typescript", "tools": []}}"#.into(),
        ),
        (
            "no tools",
            r#"{"generate": {"target": "typescript", "name": "x"}}"#.into(),
        ),
        (
            "tool listed twice",
            generate("go", "x", &named(["read", "read"])),
        ),
        (
            "output null",
            generate(
                "go",
                "x",
                r#"[{"name": "read", "inputSchema": {"type": "object"}, "outputSchema": null}]"#,
            ),
        ),
        ("input of a null type", check(&tool(r#"{"type": null}"#))),
        (
            "input that is an array",
            check(&tool(r#"[{"type": "object"}]"#)),
        ),
        ("unresolved reference", property(r##"{"$ref": "#/nope"}"##)),
        (
            "external reference in a cycle",
            input(
                "go",
                r##"{"type": "object", "properties": {"p": {"$ref": "#/$defs/A"}}, "$defs": {"A": {"anyOf": [{"$ref": "/$defs/B"}]}, "B": {"$ref": "#/$defs/A"}}}"##,
            ),
        ),
        ("schema number", property("5")),
        (
            "too deep in a type list",
            property(&arrays(127, r#"{"type": ["string"]}"#)),
        ),
        (
            "too deep through a reference",
            input(
                "go",
                &format!(
                    r##"{{"type": "object", "properties": {{"direct": {{"$ref": "#/$defs/D"}}, "nested": {}}}, "$defs": {{"D": {}}}}}"##,
                    arrays(70, r##"{"$ref": "#/$defs/D"}"##),
                    arrays(70, "{}")
                ),
            ),
        ),
    ] {
        assert!(run(&request).is_err(), "{rule} was accepted");
    }
}

#[test]
fn a_tool_is_read_as_tools_list_returns_it() {
    let trimmed =
        r#"{"name": "read", "inputSchema": {"type": "object"}, "outputSchema": {"type": "object"}"#;
    let listed = format!(
        r#"{trimmed}, "title": "Read", "icons": [{{"src": "https://example.com/i.png"}}], "annotations": {{"readOnlyHint": true}}, "_meta": {{"a": [1, {{"b": null}}]}}, "unspecified": "x"}}"#
    );
    let listed = format!("[{listed}]");
    assert_eq!(run(&check(&listed)), Ok(String::new()));
    for target in TARGETS {
        assert_eq!(
            files(&generate(target, "x", &listed)),
            files(&generate(target, "x", &format!("[{trimmed}}}]"))),
            "{target}"
        );
    }
    for skipped in [r#"[1 2]"#, r#"{"a" 1}"#, "[1,]", "tru", r#""\q""#, "\"\n\""] {
        let tool = format!(r#"{trimmed}, "title": {skipped}}}"#);
        let checked = run(&check(&format!("[{tool}]")));
        assert!(checked.is_err(), "{skipped} was skipped as JSON");
    }
}

#[test]
fn an_input_schema_without_a_type_is_an_object_schema() {
    let typed = input("go", r#"{"type": "object"}"#);
    assert_eq!(files(&input("go", "{}")), files(&typed));
}

#[test]
fn check_and_generate_agree_on_what_a_tool_is() {
    for input in [
        r#"{"Type": "object"}"#,
        r#"{"type": "object", "TYPE": "string"}"#,
        r#"{"type": "string", "type": "object"}"#,
        r#"{"type": "object", "type": "string"}"#,
        r#"{"type": "object", "type": null}"#,
    ] {
        let checked = run(&check(&tool(input)));
        let generated = run(&generate("go", "x", &tool(input)));
        assert_eq!(checked.is_ok(), generated.is_ok(), "{input}");
    }
}

#[test]
fn tool_names_follow_the_mcp_rule() {
    for (name, valid) in [
        (String::new(), false),
        ("re\nad".into(), false),
        ("re\rad".into(), false),
        ("re\0ad".into(), false),
        ("n".repeat(1025), false),
        ("n".repeat(1024), true),
        ("a\tb\u{2028}c".into(), true),
    ] {
        let checked = run(&check(&named([name.as_str()])));
        assert_eq!(checked.is_ok(), valid, "{:.20?}", name);
    }
}

#[test]
fn each_target_names_its_code_after_the_server_or_refuses_the_name() {
    for (target, names, comment, named) in [
        (
            "typescript",
            ["client.d.mts", "index.d.mts", "index.mjs"].as_slice(),
            "//",
            None,
        ),
        (
            "python",
            &["__init__.py", "__init__.pyi"],
            "#",
            Some("\nclass ExampleComOrdersV2:\n"),
        ),
        (
            "go",
            &["client.go", "types.go"],
            "//",
            Some("\npackage examplecomordersv2\n"),
        ),
    ] {
        let files = files(&generate(target, "example.com/Orders-v2", "[]"));
        assert_eq!(files.keys().collect::<Vec<_>>(), names);
        for (file, text) in files {
            let header = format!("{comment} Code generated by flong. DO NOT EDIT.\n\n");
            assert!(text.starts_with(&header), "{target} {file}");
            assert!(
                named.is_none_or(|named| text.contains(named)),
                "{target} {file}"
            );
        }
    }
    for (name, refusing) in [
        ("", ["python", "go"].as_slice()),
        ("заказы", &["python", "go"]),
        ("3d-printer", &["python", "go"]),
        ("none", &["python"]),
        ("tool-error", &["python"]),
        ("input types", &["python"]),
        ("type", &["go"]),
        ("Main", &["go"]),
        ("init", &["go"]),
        ("documentation", &["go"]),
    ] {
        for target in TARGETS {
            let refused = run(&generate(target, name, "[]")).is_err();
            assert_eq!(refused, refusing.contains(&target), "{target} {name}");
        }
    }
}

#[test]
fn a_schema_within_the_limits_generates() {
    let schema = format!(
        r##"{{"type": "object", "properties": {{"a": {{"$ref": "#/$defs/Bridge"}}, "z": {}}}, "$defs": {{
            "Bridge": {{"type": "object", "properties": {{"node": {{"$ref": "#/$defs/Node"}}}}}},
            "Node": {{"type": "object", "properties": {{"next": {}}}}}}}}}"##,
        arrays(64, r##"{"$ref": "#/$defs/Bridge"}"##),
        arrays(64, r##"{"$ref": "#/$defs/Node"}"##)
    );
    assert_eq!(run(&input("typescript", &schema)).err(), None);
}

#[test]
fn chains_of_definitions_generate_at_any_length() {
    const LENGTH: usize = 9000;
    let chain = |section: &str, name: fn(usize) -> usize, definition: &str, root: &str| {
        let (mut definitions, mut each) = (Vec::new(), Vec::new());
        let mut before = r#"{"type": "string"}"#.to_string();
        for i in 0..LENGTH {
            let name = name(i);
            let own = format!(r##"{{"$ref": "#/{section}/B{name:04}"}}"##);
            let body = definition.replace("OWN", &own).replace("BEFORE", &before);
            definitions.push(format!(r#""B{name:04}": {body}"#));
            each.push(format!(r#""p{i:04}": {own}"#));
            before = own;
        }
        let root = root
            .replace("EACH", &each.join(", "))
            .replace("LAST", &before);
        let definitions = definitions.join(", ");
        format!(r#"{{"type": "object", {root}, "{section}": {{{definitions}}}}}"#)
    };
    let object = r#"{"type": "object", "properties": {"before": BEFORE, "own": OWN}}"#;
    let union = r#"{"anyOf": [BEFORE, {"type": "object", "properties": {"own": OWN}}]}"#;
    let last_named_first = chain(
        "$defs",
        |i| LENGTH - 1 - i,
        object,
        r#""properties": {EACH}"#,
    );
    let last_counted_first = chain("definitions", |i| i, object, r#""$defs": {"A": LAST}"#);
    let unions = chain(
        "$defs",
        |i| i,
        union,
        r#""anyOf": [{"type": "object", "properties": {EACH}}, LAST]"#,
    );
    for (schema, target, prefix) in [
        (last_named_first, "typescript", "export type InputB"),
        (last_counted_first, "go", "type InputB"),
        (unions, "python", "InputB"),
    ] {
        let types = types(target, &schema);
        let declared = declared(&types, prefix);
        for i in 0..LENGTH {
            let name = format!("{i:04}");
            assert!(
                declared.contains(&*name),
                "{target} does not declare B{name}"
            );
        }
    }
}

#[test]
fn definitions_that_merge_the_one_before_do_not_double_what_is_generated() {
    let merging = |count: usize| {
        let definitions: Vec<String> = (0..count)
            .map(|i| {
                let merged = format!(r##"{{"allOf": [{{"$ref": "#/$defs/D{i}"}}, {{"type": "object", "properties": {{"z": {{}}}}}}]}}"##);
                format!(r#""D{}": {{"type": "object", "properties": {{"a": {merged}, "b": {merged}}}}}"#, i + 1)
            })
            .collect();
        let definitions = definitions.join(", ");
        format!(
            r##"{{"type": "object", "properties": {{"p": {{"$ref": "#/$defs/D{count}"}}}}, "$defs": {{"D0": {{"type": "object", "properties": {{"k": {{}}}}}}, {definitions}}}}}"##
        )
    };
    for target in TARGETS {
        let [once, twice] = [6, 12].map(|count| types(target, &merging(count)).len());
        assert!(twice < 3 * once, "{target} wrote {once}, then {twice}");
    }
}

#[test]
fn properties_share_a_declaration_only_when_their_types_are_the_same() {
    let tuple = |min: usize| {
        format!(r#"{{"type": "array", "prefixItems": [{{"type": "number"}}], "minItems": {min}}}"#)
    };
    for (p, q, names) in [
        ("{}", "{}", vec!["P"]),
        (r#"{"const": 1}"#, r#"{"const": 2}"#, vec![]),
        (&tuple(0), &tuple(1), vec![]),
    ] {
        let (p, q) = (property(p), property(q));
        let schema = format!(r#"{{"type": "object", "properties": {{"p": {p}, "q": {q}}}}}"#);
        for (target, prefix) in [("typescript", TYPESCRIPT_INPUT), ("go", GO_INPUT)] {
            let types = types(target, &schema);
            assert_eq!(
                declared(&types, prefix),
                names.iter().copied().collect(),
                "{target} {schema}"
            );
        }
    }
}

#[test]
fn types_that_differ_in_one_character_are_not_merged() {
    const LONGEST: usize = 192;
    let one = |length: usize, at: usize| "a".repeat(at) + "b" + &"a".repeat(length - at - 1);
    let constants: Vec<String> = (1..=LONGEST)
        .flat_map(|length| ["a".repeat(length), one(length, length - 1)])
        .chain((0..LONGEST - 1).map(|at| one(LONGEST, at)))
        .map(|text| quoted(&text))
        .collect();
    let properties: Vec<String> = constants
        .iter()
        .enumerate()
        .map(|(i, constant)| {
            let value = property(&format!(r#"{{"const": {constant}}}"#));
            format!(r#""p{i}": {value}"#)
        })
        .collect();
    let schema = format!(
        r#"{{"type": "object", "properties": {{{}}}}}"#,
        properties.join(", ")
    );
    let types = types("typescript", &schema);
    for constant in &constants {
        assert!(types.contains(constant), "{constant} was merged away");
    }
}

#[test]
fn schemas_type_to_128_levels_and_check_at_any_depth() {
    let subschemas = (r#"{"type":"object","properties":{"n":"#, "}}");
    let literals = (r#"{"type":"object","const":["#, "]}");
    let listed = (
        r#"{"type":"object","properties":{"n":{"type":["object","null"],"properties":{"n":"#,
        "}}}}",
    );
    for ((open, close), depth, typed) in [
        (subschemas, 128, true),
        (subschemas, 129, false),
        (subschemas, 4990, false),
        (literals, 4990, true),
        (listed, 42, true),
        (listed, 43, false),
    ] {
        let schema = open.repeat(depth) + r#"{"type":"string"}"# + &close.repeat(depth);
        let tools =
            format!(r#"[{{"name":"nested","inputSchema":{schema},"outputSchema":{schema}}}]"#);
        for target in TARGETS {
            let answered = run(&generate(target, "x", &tools)).is_ok();
            assert_eq!(answered, typed, "{open} {target} {depth}");
        }
        let checked = run(&check(&tools));
        assert_eq!(checked, Ok(String::new()), "{open} {depth}");
    }
}

#[test]
fn a_type_list_is_the_union_of_the_types_it_names() {
    let types = |schema: &str| types("typescript", &property(schema));
    for (listed, union) in [
        (
            r#"{"type": ["string", "null", "string"]}"#,
            r#"{"anyOf": [{"type": "string"}, {"type": "null"}]}"#,
        ),
        (
            r#"{"type": ["object", "null", 5], "properties": {"k": {}}}"#,
            r#"{"anyOf": [{"type": "object", "properties": {"k": {}}}, {"type": "null"}]}"#,
        ),
        (
            r#"{"type": ["null", ["string"]]}"#,
            r#"{"anyOf": [{"type": "null"}, {}]}"#,
        ),
    ] {
        assert_eq!(types(listed), types(union), "{listed}");
    }
}

#[test]
fn a_reference_is_the_place_it_points_at_however_it_is_spelled() {
    for (key, spelled, plain) in [
        ("a~b", "#/$defs/a~b", "#/$defs/a~0b"),
        ("a%bz", "#/$defs/a%bz", "#/$defs/a%25bz"),
        ("a%41", "#/$defs/a%25%34%31", "#/$defs/a%2541"),
        ("é", "#/$defs/%C3%A9", "#/$defs/é"),
    ] {
        let types = |reference: &str| {
            types(
                "typescript",
                &format!(
                    r#"{{"type": "object", "properties": {{"p": {{"$ref": "{reference}"}}}}, "$defs": {{"{key}": {{"type": "object", "properties": {{"own": {{"$ref": "{plain}"}}}}}}}}}}"#
                ),
            )
        };
        assert_eq!(types(spelled), types(plain), "{spelled}");
    }
}

#[test]
fn a_value_a_reference_names_is_declared_under_the_name_of_its_place() {
    let value = r#"{"anyOf": [{"type": "string"}, {"type": "number"}]}"#;
    for (schema, names) in [
        (
            format!(
                r##"{{"type": "object", "properties": {{"p": {value}, "q": {{"anyOf": [{{"$ref": "#/properties/%70"}}, {{"type": "null"}}]}}}}}}"##
            ),
            vec!["PropertiesP"],
        ),
        (
            format!(
                r##"{{"type": "object", "properties": {{"p": {{"$ref": "#/$defs/"}}, "q": {{"$ref": "#/$defs/"}}}}, "$defs": {{"": {value}}}}}"##
            ),
            vec!["Defs"],
        ),
        (
            format!(
                r##"{{"type": "object", "additionalProperties": {value}, "$defs": {{"X": {{"type": "array", "items": {{"$ref": "#"}}}}}}}}"##
            ),
            vec!["Value", "X"],
        ),
    ] {
        let types = types("typescript", &schema);
        let names = names.into_iter().collect();
        assert_eq!(declared(&types, TYPESCRIPT_INPUT), names, "{schema}");
    }
}

#[test]
fn a_single_member_around_a_referenced_value_is_that_value() {
    for (schema, names) in [
        (
            r##"{"type": "object", "anyOf": [{"type": "object", "properties": {"own": {"$ref": "#/anyOf/0"}, "up": {"$ref": "#"}}}]}"##,
            ["AnyOf0"],
        ),
        (
            r##"{"type": "object", "properties": {"p": {"anyOf": [{"type": "object", "properties": {"own": {"$ref": "#/properties/p/anyOf/0"}}}]}, "r": {"$ref": "#/properties/p"}}}"##,
            ["PropertiesPAnyOf0"],
        ),
    ] {
        let types = types("typescript", schema);
        let names = names.into_iter().collect();
        assert_eq!(declared(&types, TYPESCRIPT_INPUT), names, "{schema}");
    }
}

#[test]
fn a_recursive_definition_that_nothing_uses_generates() {
    for schema in [
        r##"{"type": "object", "$defs": {"B": {}}, "definitions": {"B": {"properties": {"c": {"$ref": "#/definitions/B"}}}}}"##,
        r##"{"type": "object", "properties": {"k": {}}, "anyOf": [{}, {"properties": {"c": {"$ref": "#/anyOf/1"}}}]}"##,
    ] {
        for target in TARGETS {
            assert_eq!(run(&input(target, schema)).err(), None, "{target} {schema}");
        }
    }
}

#[test]
fn a_definition_never_takes_the_name_of_an_export() {
    let types = types(
        "typescript",
        r##"{"type": "object", "properties": {"a": {"$ref": "#/$defs/Types"}}, "$defs": {"Types": {"type": "object", "properties": {"a": {"$ref": "#/$defs/Types"}}}}}"##,
    );
    assert_eq!(declared(&types, TYPESCRIPT_INPUT), ["Types2"].into());
}

fn declared_types(tools: &[String]) -> BTreeMap<String, String> {
    let tools = format!("[{}]", tools.join(","));
    files(&generate("typescript", "notebooks", &tools))["index.d.mts"]
        .lines()
        .filter_map(|line| {
            let (name, _) = line.strip_prefix("export type ")?.split_once(" = ")?;
            Some((name.to_string(), line.to_string()))
        })
        .collect()
}

#[test]
fn shared_type_names_do_not_depend_on_other_tools() {
    let problem = r#""Problem":{"type":"object","required":["title"],"properties":{"title":{"type":"string"},"detail":{"type":"string"}}}"#;
    let params = r#""NotebookParams":{"type":"object","required":["path"],"properties":{"path":{"type":"string"}}}"#;
    let headers = r#""headers":{"type":"object","properties":{"if-match":{"type":"string"}}}"#;
    let reply = |body: &str, definitions: &[&str]| {
        format!(
            r##"{{"anyOf":[{{"type":"object","required":["status","body"],"properties":{{"status":{{"const":200}},"body":{body}}}}},{{"type":"object","required":["status","body"],"properties":{{"status":{{"type":"integer","minimum":400}},"body":{{"$ref":"#/$defs/Problem"}}}}}}],"$defs":{{{}}}}}"##,
            [definitions, &[problem]].concat().join(",")
        )
    };
    let mutation = |body: bool| {
        let mut properties = vec![r##""params":{"$ref":"#/$defs/NotebookParams"}"##, headers];
        let mut definitions = vec![params];
        if body {
            properties.push(r##""body":{"$ref":"#/$defs/SaveRequest"}"##);
            definitions.push(r#""SaveRequest":{"type":"object","required":["content"],"properties":{"content":{"type":"string"}}}"#);
        }
        format!(
            r#"{{"type":"object","additionalProperties":false,"properties":{{{}}},"$defs":{{{}}}}}"#,
            properties.join(","),
            definitions.join(",")
        )
    };
    let notebook = r#""Notebook":{"type":"object","properties":{"path":{"type":"string"}}}"#;
    let tool = |name: &str, input: &str, output: &str| {
        format!(r#"{{"name":"{name}","inputSchema":{input},"outputSchema":{output}}}"#)
    };
    let create = r##"{"type":"object","properties":{"body":{"$ref":"#/$defs/CreateRequest"}},"$defs":{"CreateRequest":{"type":"object","properties":{"name":{"type":"string"}}}}}"##;
    let saved = reply(r##"{"$ref":"#/$defs/Notebook"}"##, &[notebook]);
    let tools = vec![
        tool("notebook_create", create, &reply(r#"{"type":"null"}"#, &[])),
        tool(
            "notebook_delete",
            &mutation(false),
            &reply(r#"{"type":"null"}"#, &[]),
        ),
        tool("notebook_save", &mutation(true), &saved),
        tool("notebook_save_as", &mutation(true), &saved),
    ];
    let before = declared_types(&tools);
    for name in ["InputCreateRequest", "InputSaveRequest", "OutputProblem"] {
        assert!(
            before.contains_key(name),
            "{name} is not declared: {:?}",
            before.keys()
        );
    }
    let earlier = tool("autosave", &mutation(true), &saved);
    let after = declared_types(&[[earlier].as_slice(), &tools].concat());
    for (name, declaration) in &before {
        assert_eq!(
            after.get(name),
            Some(declaration),
            "adding a tool changed {name}"
        );
    }
}

#[test]
fn min_items_counts_the_json_integer_however_it_is_written() {
    let types = |min_items: &str| {
        let tuple = r#""type": "array", "prefixItems": [{}, {}, {}]"#;
        let schema = format!(r#"{{{tuple}, "minItems": {min_items}}}"#);
        let index = types("typescript", &property(&schema));
        let code = index.lines().map(|line| line.split(" // ").next().unwrap());
        code.collect::<Vec<_>>().join("\n")
    };
    let integers = ["0", "2", "3"].map(types);
    assert!(integers[0] != integers[1] && integers[1] != integers[2]);
    for (written, integer) in [
        ("2.0", 1),
        ("20e-1", 1),
        ("0.2E+1", 1),
        ("2.5", 0),
        ("-1", 0),
        ("1e19", 2),
        ("10000000000000000000", 2),
    ] {
        assert_eq!(types(written), integers[integer], "{written}");
    }
}

#[test]
fn clients_document_descriptions_and_limits_their_types_cannot_show() {
    let tools = r#"[{"name": "t", "description": "Lists orders.\nNewest first.", "inputSchema": {"type": "object", "properties": {"after": {"anyOf": [{"type": "integer", "minimum": 0}, {"type": "null"}], "default": null, "description": "Cursor."}, "contact": {"anyOf": [{"type": "string", "minLength": 1}, {"type": "string", "minLength": 1, "format": "email"}]}, "limit": {"type": "integer", "maximum": 50, "description": "Page size."}, "page": {"type": "integer", "minimum": 0, "maximum": 9007199254740991}}}}]"#;
    for (target, notes) in [
        (
            "typescript",
            [
                "   * @param input.after - Cursor. (default null, minimum 0)",
                "   * @param input.limit - Page size. (maximum 50)",
            ],
        ),
        (
            "python",
            [
                "                after: Cursor. (default null, minimum 0)",
                "                limit: Page size. (maximum 50)",
            ],
        ),
        (
            "go",
            [
                "//   - after: Cursor. (default null, minimum 0)",
                "//   - limit: Page size. (maximum 50)",
            ],
        ),
    ] {
        let text: String = files(&generate(target, "x", tools)).into_values().collect();
        assert!(text.contains("Lists orders."), "{target}");
        assert!(text.contains("Newest first."), "{target}");
        for note in notes {
            assert!(text.lines().any(|line| line == note), "{target}: {note}");
        }
    }
    let index = &files(&generate("typescript", "x", tools))["index.d.mts"];
    assert!(index.contains("Lists orders."), "{index}");
    assert!(
        !index.contains("Newest") && !index.contains("Page size"),
        "{index}"
    );
    let line = "  t: { after?: (number | null); contact?: (string | string); limit?: number; page?: number; }; // after: minimum 0; contact: minLength 1, format \"email\"; limit: maximum 50; page: minimum 0";
    assert!(index.lines().any(|found| found == line), "{index}");
}
