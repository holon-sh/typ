use std::collections::BTreeSet;
use std::ffi::OsStr;
use std::path::{Path, PathBuf};
use std::process::Command;

use crate::{TARGETS, files, generate, named, strings};

const ORDERS: &str = include_str!("../../testdata/orders.json");

const LISTS: [(&str, &str); 7] = [
    ("orders", ORDERS),
    ("mysql", include_str!("../../testdata/nested-types.json")),
    ("schemas", include_str!("../../testdata/kitchen-sink.json")),
    ("shapes", include_str!("../../testdata/shapes.json")),
    ("recursion", include_str!("../../testdata/recursion.json")),
    ("empty", "[]"),
    (
        "strings",
        r#"[{"name": "t", "description": "Ends */ or \"\"\" or \\ and \u0000 \ufeff \u2028.\n\nMore.", "inputSchema": {"type": "object", "properties": {"a.json.b": {"type": "string", "maxLength": 3, "description": "A */ \"\"\" \\ \u0007"}}}}]"#,
    ),
];

fn installed(path: &str) -> PathBuf {
    let path = Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("tooling")
        .join(path);
    assert!(path.exists(), "{} is not installed", path.display());
    path
}

struct Scratch(PathBuf);

impl Scratch {
    fn new(name: &str) -> Scratch {
        let root = std::env::temp_dir().join(format!("flong-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        std::fs::create_dir_all(&root).unwrap();
        Scratch(root)
    }

    fn typescript(name: &str) -> Scratch {
        let app = Scratch::new(name);
        let modules = installed("node_modules");
        std::os::unix::fs::symlink(modules, app.0.join("node_modules")).unwrap();
        app.write("package.json", r#"{"type":"module"}"#);
        app
    }

    fn go(name: &str) -> Scratch {
        let app = Scratch::new(name);
        app.write("go.mod", include_str!("../../tooling/go.mod"));
        app.write("go.sum", include_str!("../../tooling/go.sum"));
        app
    }

    fn write(&self, name: &str, text: &str) {
        let path = self.0.join(name);
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        std::fs::write(path, text).unwrap();
    }

    fn write_client(&self, target: &str, name: &str, tools: &str) {
        for (file, text) in files(&generate(target, name, tools)) {
            self.write(&format!("{name}/{file}"), &text);
        }
    }

    fn write_clients(&self, target: &str) {
        for (name, tools) in LISTS {
            self.write_client(target, name, tools);
        }
    }

    fn run(&self, program: impl AsRef<OsStr>, args: &[&str]) -> String {
        let output = Command::new(program)
            .args(args)
            .envs([
                ("GOWORK", "off"),
                ("GOFLAGS", "-mod=readonly"),
                ("GOPROXY", "off"),
            ])
            .current_dir(&self.0)
            .output()
            .unwrap();
        let text = String::from_utf8_lossy(&output.stdout).into_owned()
            + &String::from_utf8_lossy(&output.stderr);
        assert!(output.status.success(), "{args:?}:\n{text}");
        text
    }
}

impl Drop for Scratch {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

#[test]
#[ignore = "needs tooling/ installed"]
fn generated_typescript_type_checks_against_the_official_client() {
    let app = Scratch::typescript("typescript");
    app.write_clients("typescript");
    app.write(
        "tsconfig.json",
        r#"{"compilerOptions":{"strict":true,"noEmit":true,"skipLibCheck":false,"allowJs":true,"target":"ES2023","module":"NodeNext","moduleResolution":"NodeNext","exactOptionalPropertyTypes":true,"noUncheckedIndexedAccess":true}}"#,
    );
    app.write(
        "orders.ts",
        r#"import { Client as Official } from "@modelcontextprotocol/sdk/client/index.js";
import { client, tools, ToolError, type Caller, type Client, type Inputs, type Outputs, type Result, type Tool } from "./orders/index.mjs";
import { client as mysql } from "./mysql/index.mjs";
import { client as empty } from "./empty/index.mjs";
import { client as schemas } from "./schemas/index.mjs";
declare const official: Official;
const caller: Caller = official;
const orders = client(official);
export const minimal: Inputs["get_order"] = { orderId: "1" };
// @ts-expect-error
export const missing: Inputs["get_order"] = { count: 1 };
export const total: Promise<number> = orders.get_order({ orderId: "1" }).then(order => order.total);
export const unstructured: Promise<Awaited<ReturnType<Official["callTool"]>>> = orders.then({});
export const bare: Promise<Awaited<ReturnType<Official["callTool"]>>> = orders.then();
export const loose: Promise<Result> = client(caller).then({});
export const quoted = [schemas(official)["runtime.run"]({ code: "1" }), schemas(official)["123"](), schemas(official).class()];
export const output: Outputs["get_order"] = { total: 1 };
export const listed: readonly Tool[] = tools;
export const typed: Client = client(caller);
export const failure = (error: unknown): Result | undefined => error instanceof ToolError ? error.result : undefined;
export const others = [mysql(official), empty(official)];
// @ts-expect-error
orders.get_orders({ orderId: "1" });
// @ts-expect-error
orders.get_order({});
// @ts-expect-error
orders.get_order();
// @ts-expect-error
orders.get_order({ orderId: "1" }).then(order => order.subtotal);
// @ts-expect-error
schemas(official)["runtime.run"]();
// @ts-expect-error
schemas(official).runtime_run({ code: "1" });
// @ts-expect-error
client({ callTool: async (name: string) => ({ name }) });
// @ts-expect-error
empty(official).any({});
"#,
    );
    app.write(
        "schemas.ts",
        r#"import type { Inputs } from "./schemas/index.mjs";
type Sink = Inputs["kitchen-sink"];
export const shortTuple: Sink["tuple"] = ["a"];
// @ts-expect-error
export const longTuple: Sink["tuple"] = ["a", 1, 2];
// @ts-expect-error
export const noItems: Sink["implicitTuple"] = [];
export const enumMember: Sink["scalarEnum"] = 1;
// @ts-expect-error
export const otherConst: Sink["constString"] = "other";
export const unionMember: Sink["oneOf"] = 1;
// @ts-expect-error
export const nonMember: Sink["oneOf"] = null;
export const merged: Sink["all"] = { a: "x", b: 1 };
// @ts-expect-error
export const mergedWithoutA: Sink["all"] = { b: 1 };
export const openObject: Sink["openObj"] = { x: "a", y: 1 };
// @ts-expect-error
export const numberMap: Sink["mapOf"] = { k: 1 };
export const twoNodes: Sink["cycle"] = { value: 1, next: { value: 2 } };
// @ts-expect-error
export const stringInSecondNode: Sink["cycle"] = { value: 1, next: { value: "2" } };
export const inherited: Sink["inherited"] = { id: "a" };
// @ts-expect-error
export const inheritedWithoutBase: Sink["inherited"] = {};
export const required: Sink["requiredEither"] = { id: "a" };
// @ts-expect-error
export const requiredWithoutId: Sink["requiredEither"] = {};
export const conditional: Sink["conditional"] = { id: "a" };
// @ts-expect-error
export const conditionalWithoutId: Sink["conditional"] = {};
export const extended: Sink["extended"] = { id: "a", next: { id: "b" } };
// @ts-expect-error
export const extendedWithoutBase: Sink["extended"] = { id: "a", next: {} };
export const nullValue: Sink["nullable"] = null;
// @ts-expect-error
export const stringValue: Sink["nullable"] = "1";
export const described: Sink["files"] = [{ id: "1", mimeType: "image/png", size: 1 }];
// @ts-expect-error
export const fileNames: Sink["files"] = ["a.png"];
"#,
    );
    app.write(
        "recursion.ts",
        r#"import type { Inputs } from "./recursion/index.mjs";
export const second: Inputs["pair"]["q"] = { z: { y: 1 }, own: { own: {} } };
// @ts-expect-error
export const first: Inputs["pair"]["q"] = { a: { x: "a" } };
export const unfinishedX: Inputs["unfinished_x"]["b"] = { d: { a: { x: "a" } } };
// @ts-expect-error
export const unfinished: Inputs["unfinished"]["b"] = { d: { a: { x: "a" } } };
export const ringX: Inputs["ring_x"]["b"] = { c: { z: { x: "a" } } };
// @ts-expect-error
export const ring: Inputs["ring"]["b"] = { c: { z: { x: "a" } } };
export const crossed: Inputs["crossed"]["d"] = { f: { g: { f: { g: { m: [] } } } } };
// @ts-expect-error
export const uncrossed: Inputs["crossed"]["d"] = { f: { g: { m: [] } } };
"#,
    );
    let tsc = installed("node_modules/typescript/bin/tsc");
    app.run("node", &[tsc.to_str().unwrap(), "-p", "."]);
}

#[test]
#[ignore = "needs tooling/ installed"]
fn generated_python_type_checks_against_the_official_client() {
    let app = Scratch::new("python");
    app.write_clients("python");
    app.write(
        "uses.py",
        r#"from mcp import Client
from mcp.client.session import ClientSession
from mcp.types import CallToolResult

from orders import TOOLS, Caller, Inputs, Orders, Outputs, ToolError
from recursion import Inputs as Recursion
from schemas import Inputs as Schemas
from shapes import Inputs as ShapeInputs, Shapes

async def use(client: Client, session: ClientSession) -> float:
    callers: list[Caller] = [client, session]
    minimal: Inputs.get_order = {"orderId": "1"}
    missing: Inputs.get_order = {"count": 1}  # type: ignore[typeddict-item]
    output: Outputs.get_order = await Orders(client).get_order(**minimal)
    unstructured: CallToolResult = await Orders(session).then()
    await Orders(client).get_order(orderId=1)  # type: ignore[arg-type]
    await Orders(client).get_order()  # type: ignore[call-arg]
    await Orders(client).missing()  # type: ignore[attr-defined]
    try:
        await Orders(client).then()
    except ToolError as error:
        failed: CallToolResult = error.result
    name: str = TOOLS[0]["name"]
    await Shapes(client).choose(name="a")
    await Shapes(client).choose(id=1)
    await Shapes(client).choose(all=True)
    await Shapes(client).choose()  # type: ignore[call-overload]
    return output["total"]

collided: ShapeInputs.collide = {"p": {"e": {"b": {"p": "a"}}}}
collided = {"p": {"e": {"b": {"e": {}}}}}  # type: ignore[typeddict-unknown-key]

pair: Recursion.pair = {"q": {"z": {"y": 1}, "own": {"own": {}}}}
pair = {"q": {"a": {"x": "a"}}}  # type: ignore[typeddict-unknown-key]

sink: Schemas.kitchen_sink = {"tuple": ["a", 1], "literals": "a", "noType": {"p": True}}
sink["tuple"] = "a"  # type: ignore[typeddict-item]
sink["scalarEnum"] = 1
sink["constString"] = "other"  # type: ignore[typeddict-item]
sink["oneOf"] = 1
sink["oneOf"] = None  # type: ignore[typeddict-item]
sink["all"] = {"a": "x", "b": 1}
sink["all"] = {"b": 1}  # type: ignore[typeddict-item]
sink["openObj"] = {"x": "a", "y": 1}
sink["mapOf"] = {"k": 1}  # type: ignore[dict-item]
sink["cycle"] = {"value": 1, "next": {"value": 2}}
sink["cycle"] = {"value": 1, "next": {"value": "2"}}  # type: ignore[typeddict-item]
sink["crossed"] = {"x": {"name": {"q": "a"}}}
sink["component"] = {"children": [{"title": "a", "children": [{"title": "b"}]}]}
sink["component"] = {"children": [{"title": 1}]}  # type: ignore[typeddict-item]
sink["outer"] = {"inner": {"id": "a", "more": "b"}, "z": "c"}
sink["outer"] = {"inner": {"id": "a", "more": 1}}  # type: ignore[typeddict-item]
sink["allConflict"] = 1
sink["emptyAll"] = {"any": 1}
sink["emptyAll"] = 1  # type: ignore[typeddict-item]
sink["inherited"] = {"id": "a"}
sink["inherited"] = {}  # type: ignore[typeddict-item]
sink["inheritedOpen"] = {"m": "a"}
sink["inheritedOpen"] = {"m": 1}  # type: ignore[typeddict-item]
sink["requiredEither"] = {"id": "a"}
sink["requiredEither"] = {}  # type: ignore[typeddict-item]
sink["conditional"] = {"id": "a"}
sink["conditional"] = {}  # type: ignore[typeddict-item]
sink["extended"] = {"id": "a", "next": {"id": "b"}}
sink["extended"] = {"id": "a", "next": {}}  # type: ignore[typeddict-item]
sink["nullable"] = None
sink["nullable"] = "1"  # type: ignore[typeddict-item]
sink["files"] = [{"id": "1", "mimeType": "image/png", "size": 1}]
sink["files"] = ["a.png"]  # type: ignore[list-item]
"#,
    );
    let mypy = [
        "-m",
        "mypy",
        "--strict",
        "--no-incremental",
        "--cache-dir",
        "/dev/null",
    ];
    let modules = LISTS.map(|(name, _)| format!("{name}/__init__.py"));
    let modules = modules.each_ref().map(String::as_str);
    for sources in [&["."][..], &modules] {
        let args = [mypy.as_slice(), sources].concat();
        app.run(installed(".venv/bin/python"), &args);
    }
    for (name, _) in LISTS {
        app.run(
            installed(".venv/bin/python"),
            &["-c", &format!("import {name}")],
        );
    }
}

#[test]
#[ignore = "needs tooling/ installed"]
fn generated_go_builds_against_the_official_client() {
    let app = Scratch::go("go");
    app.write_clients("go");
    app.write(
        "orders/uses.go",
        r#"package orders

import (
	"context"
	"encoding/json"

	"github.com/modelcontextprotocol/go-sdk/mcp"
)

func use(ctx context.Context, session *mcp.ClientSession) (json.Number, error) {
	client := Client{Caller: session}
	output, err := client.GetOrder(ctx, GetOrderInput{OrderId: "1", Count: nil})
	if err != nil {
		return "", err
	}
	_, err = client.Then(ctx, ThenInput{})
	return output.Total, err
}
"#,
    );
    app.write(
        "schemas/uses.go",
        r#"package schemas

import "encoding/json"

func use(sink KitchenSinkInput) {
	var _ json.RawMessage = sink.Tuple
	var _ *string = sink.ConstString
	var _ json.RawMessage = sink.ScalarEnum
	var _ json.RawMessage = sink.OneOf
	var _ string = sink.All.A
	var _ *json.Number = sink.All.B
	var _ json.RawMessage = sink.AllConflict
	var _ *map[string]string = sink.MapOf
	var _ *map[string]json.RawMessage = sink.OpenObj
	for node := sink.Cycle; node != nil; node = node.Next {
	}
	var _ string = sink.Inherited.Id
	var _ string = sink.RequiredEither.Id
	var _ string = sink.Conditional.Id
	for extended := sink.Extended; extended != nil; extended = extended.Next {
		var _ string = extended.Id
	}
	var _ Optional[json.Number] = sink.Nullable
	_ = (*sink.Files)[0].Id
}
"#,
    );
    app.write(
        "recursion/uses.go",
        r#"package recursion

func share(pair PairInput, again PairInnerFirstInput) {
	pair.P = again.P
	pair.A = again.P.A
	_ = *pair.Q.Z.Y
}

func shareCycles(cycle CycleInput, fromC CycleFromCInput, dropped DroppedCycleInput, droppedFromC DroppedCycleFromCInput) {
	cycle.P.B.C = fromC.P
	dropped.P.C = droppedFromC.P
}
"#,
    );
    app.run("go", &["vet", "./..."]);
    let mut gofmt = vec!["-l"];
    gofmt.extend(LISTS.map(|(name, _)| name));
    assert_eq!(app.run("gofmt", &gofmt), "");
}

#[test]
#[ignore = "needs tooling/ installed"]
fn each_client_returns_what_the_tool_answered_or_fails() {
    let app = Scratch::typescript("typescript-calls");
    app.write_client("typescript", "orders", ORDERS);
    app.write_client(
        "typescript",
        "search",
        r##"[{"name": "search", "inputSchema": {"type": "object", "$ref": "#/$defs/Query", "$defs": {"Query": {"type": "object", "properties": {"query": {"type": "string"}}, "required": ["query"]}}}}]"##,
    );
    app.write(
        "calls.mjs",
        r#"import assert from "node:assert/strict";
import { client, tools, ToolError } from "./orders/index.mjs";
import { client as search } from "./search/index.mjs";
const sent = [];
const results = {
  ok: { content: [], structuredContent: { total: 2 } },
  failed: { isError: true, content: [{ type: "text", text: "no such order" }] },
  missing: { content: [{ type: "text", text: "two" }] },
};
const orders = client({ callTool: async params => (sent.push(params), results[params.arguments.orderId ?? "missing"]) });
assert.deepEqual(await orders.get_order({ orderId: "ok" }), { total: 2 });
assert.deepEqual(sent, [{ name: "get_order", arguments: { orderId: "ok" } }]);
for (const orderId of ["failed", "missing"])
  await assert.rejects(orders.get_order({ orderId }), error => error instanceof ToolError && error.tool === "get_order" && error.result === results[orderId]);
await assert.rejects(orders.get_order({ orderId: "failed" }), /no such order/);
assert.equal(await orders.then(), results.missing);
assert.deepEqual(sent.at(-1), { name: "then", arguments: {} });
const unknown = error => error instanceof ToolError && error.message === "get_paper: no such tool; the tools are get_order({count?, orderId}), then({})";
assert.throws(() => orders.get_paper(), unknown);
assert.throws(() => orders.get_paper?.(), unknown);
const papers = search({});
assert.equal(await papers, papers);
assert.throws(() => papers.get_paper(), { message: "get_paper: no such tool; the tools are search({query})" });
assert.deepEqual(tools.map(tool => [tool.name, Object.keys(tool).sort()]), [["get_order", ["inputSchema", "name", "outputSchema"]], ["then", ["inputSchema", "name"]]]);
"#,
    );
    app.run("node", &["calls.mjs"]);

    let app = Scratch::new("python-calls");
    app.write_client("python", "orders", ORDERS);
    app.write(
        "calls.py",
        r#"import asyncio
from mcp.types import CallToolResult, TextContent
from orders import TOOLS, Orders, ToolError

sent = []
results = {
    "ok": CallToolResult(content=[], structured_content={"total": 2}),
    "failed": CallToolResult(content=[TextContent(type="text", text="no such order")], is_error=True),
    "missing": CallToolResult(content=[TextContent(type="text", text="two")]),
}

class Caller:
    async def call_tool(self, name, arguments=None):
        sent.append((name, arguments))
        return results[arguments.get("orderId", "missing")]

async def main():
    orders = Orders(Caller())
    assert await orders.get_order(orderId="ok") == {"total": 2}
    assert sent == [("get_order", {"orderId": "ok"})]
    for order in ["failed", "missing"]:
        try:
            await orders.get_order(orderId=order)
        except ToolError as error:
            assert error.tool == "get_order" and error.result is results[order]
            assert order == "missing" or "no such order" in str(error)
        else:
            raise AssertionError(order)
    assert await orders.then() is results["missing"]
    try:
        orders.get_paper
    except AttributeError as error:
        assert str(error) == "get_paper: no such tool; the tools are get_order(**{count?, orderId}), then(**{})"
    else:
        raise AssertionError
    assert [(tool["name"], sorted(tool)) for tool in TOOLS] == [("get_order", ["inputSchema", "name", "outputSchema"]), ("then", ["inputSchema", "name"])]

asyncio.run(main())
"#,
    );
    app.run(installed(".venv/bin/python"), &["calls.py"]);

    let app = Scratch::go("go-calls");
    app.write_client("go", "orders", ORDERS);
    app.write(
        "calls.go",
        r#"package main

import (
	"context"
	"encoding/json"
	"errors"
	"strings"

	"app/orders"
	"github.com/modelcontextprotocol/go-sdk/mcp"
)

var results = map[string]*mcp.CallToolResult{
	"ok":      {StructuredContent: json.RawMessage(`{"total":9007199254740993}`)},
	"failed":  {IsError: true, Content: []mcp.Content{&mcp.TextContent{Text: "no such order"}}},
	"missing": {Content: []mcp.Content{&mcp.TextContent{Text: "two"}}},
	"null":    {StructuredContent: json.RawMessage("null")},
}

type caller struct{ sent string }

func (c *caller) CallTool(_ context.Context, params *mcp.CallToolParams) (*mcp.CallToolResult, error) {
	arguments, err := json.Marshal(params.Arguments)
	c.sent = params.Name + " " + string(arguments)
	input, _ := params.Arguments.(orders.GetOrderInput)
	return results[input.OrderId], err
}

func check(held bool, rule string) {
	if !held {
		panic(rule)
	}
}

func main() {
	ctx, caller := context.Background(), &caller{}
	client := orders.Client{Caller: caller}
	order, err := client.GetOrder(ctx, orders.GetOrderInput{OrderId: "ok"})
	check(err == nil && order.Total == "9007199254740993", "the structured content is the output")
	check(caller.sent == `get_order {"orderId":"ok"}`, caller.sent)
	_, err = client.GetOrder(ctx, orders.GetOrderInput{OrderId: "failed"})
	var failed *orders.Error
	check(errors.As(err, &failed) && failed.Tool == "get_order" && failed.Result == results["failed"], "an error result fails")
	check(strings.Contains(err.Error(), "no such order"), err.Error())
	for _, id := range []string{"missing", "null"} {
		_, err = client.GetOrder(ctx, orders.GetOrderInput{OrderId: id})
		check(err != nil, "missing structured content fails")
	}
	results[""] = results["missing"]
	result, err := client.Then(ctx, orders.ThenInput{})
	check(err == nil && result == results["missing"], "a tool without an output schema answers its result")
	check(len(orders.Tools) == 2 && orders.Tools[0].OutputSchema != nil && orders.Tools[1].OutputSchema == nil, "the tools are listed")
}
"#,
    );
    app.run("go", &["run", "calls.go"]);
}

#[test]
#[ignore = "needs tooling/ installed"]
fn go_tells_an_absent_property_from_a_null_one() {
    let app = Scratch::go("go-optional");
    let nullable = r#"{"type": ["string", "null"]}"#;
    app.write_client(
        "go",
        "notes",
        &format!(
            r#"[{{"name": "t", "inputSchema": {{"type": "object", "properties": {{"note": {nullable}, "kept": {nullable}}}, "required": ["kept"]}}}}]"#
        ),
    );
    app.write(
        "optional.go",
        r#"package main

import (
	"encoding/json"
	"fmt"

	"app/notes"
)

func main() {
	for _, text := range []string{`{"kept":null}`, `{"kept":"a","note":null}`, `{"kept":"a","note":"b"}`} {
		var input notes.TInput
		if err := json.Unmarshal([]byte(text), &input); err != nil {
			panic(err)
		}
		again, err := json.Marshal(input)
		if err != nil || string(again) != text {
			panic(fmt.Sprint(string(again), err))
		}
	}
}
"#,
    );
    app.run("go", &["run", "optional.go"]);
}

fn calls(target: &str, tools: &str) -> BTreeSet<(String, String)> {
    let python = installed(".venv/bin/python").to_str().unwrap().to_string();
    let (file, program, command): (_, _, &[&str]) = match target {
        "typescript" => (
            "main.mjs",
            r#"import { client } from "./tools/index.mjs";

const called = [];
const methods = client({ callTool: async ({ name }) => (called.push(name), {}) });
const calls = [];
for (const [method, call] of Object.entries(methods)) {
  await call();
  calls.push(method, called.at(-1));
}
console.log(JSON.stringify(calls));
"#,
            &["node", "main.mjs"],
        ),
        "python" => (
            "main.py",
            r#"import inspect, json, tools

called = []

class Recorder:
    async def call_tool(self, name, arguments=None):
        called.append(name)
        raise LookupError

client = tools.Tools(Recorder())
methods = []
for name, method in vars(tools.Tools).items():
    if inspect.iscoroutinefunction(method):
        methods.append(name)
        try:
            method(client).send(None)
        except LookupError:
            pass
assert sorted(called) == sorted(tool["name"] for tool in tools.TOOLS)
print(json.dumps([text for pair in zip(methods, called, strict=True) for text in pair]))
"#,
            &[&python, "main.py"],
        ),
        _ => (
            "main.go",
            r#"package main

import (
	"context"
	"encoding/json"
	"os"
	"reflect"

	"app/tools"
	"github.com/modelcontextprotocol/go-sdk/mcp"
)

type recorder struct{ called []string }

func (r *recorder) CallTool(_ context.Context, params *mcp.CallToolParams) (*mcp.CallToolResult, error) {
	r.called = append(r.called, params.Name)
	return nil, context.Canceled
}

func main() {
	r := &recorder{}
	client, calls := reflect.ValueOf(tools.Client{Caller: r}), []string{}
	for i := range client.NumMethod() {
		method := client.Method(i)
		method.Call([]reflect.Value{reflect.ValueOf(context.Background()), reflect.Zero(method.Type().In(1))})
		calls = append(calls, client.Type().Method(i).Name, r.called[i])
	}
	listed := map[string]bool{}
	for _, tool := range tools.Tools {
		listed[tool.Name] = true
	}
	for _, name := range r.called {
		if !listed[name] {
			panic(name)
		}
	}
	if err := json.NewEncoder(os.Stdout).Encode(calls); err != nil {
		panic(err)
	}
}
"#,
            &["go", "run", "main.go"],
        ),
    };
    let app = Scratch::go(&format!("calls-{target}-{}", tools.len()));
    app.write_client(target, "tools", tools);
    app.write(file, program);
    let calls = strings(&app.run(command[0], &command[1..]));
    let pairs = calls
        .chunks(2)
        .map(|pair| (pair[0].clone(), pair[1].clone()));
    pairs.collect()
}

#[test]
#[ignore = "needs tooling/ installed"]
fn every_language_reads_back_each_tool_name() {
    let names = ('\0'..=char::MAX)
        .filter(|rune| !matches!(rune, '\0' | '\r' | '\n'))
        .collect::<Vec<_>>()
        .chunks(256)
        .map(|chunk| chunk.iter().collect())
        .collect::<BTreeSet<String>>();
    let tools = named(names.iter().map(String::as_str));
    for target in TARGETS {
        let called = calls(target, &tools);
        let called = called.iter().map(|(_, name)| name.as_str());
        let names: BTreeSet<&str> = names.iter().map(String::as_str).collect();
        assert!(
            called.collect::<BTreeSet<_>>() == names,
            "{target} read back other tool names"
        );
    }
}

#[test]
#[ignore = "needs tooling/ installed"]
fn each_tool_gets_one_method() {
    let tools = [
        "9",
        "Caller",
        "_hidden",
        "a-b",
        "a_b",
        "class",
        "runtime.run",
        "ÅInput",
    ];
    for (target, methods) in [
        ("typescript", tools),
        (
            "python",
            [
                "x9",
                "Caller2",
                "hidden",
                "a_b",
                "a_b2",
                "class_",
                "runtime_run",
                "Input",
            ],
        ),
        (
            "go",
            [
                "X9",
                "Caller2",
                "Hidden",
                "AB",
                "AB2",
                "Class",
                "RuntimeRun",
                "Input",
            ],
        ),
    ] {
        let expected = methods
            .iter()
            .zip(tools)
            .map(|(method, tool)| (method.to_string(), tool.to_string()));
        assert_eq!(calls(target, &named(tools)), expected.collect(), "{target}");
    }
}

#[test]
#[ignore = "needs tooling/ installed"]
fn an_unknown_tool_lists_the_tools_that_share_its_words_first() {
    let tools = named([
        "get_article",
        "search-wikipedia",
        "test_wikipedia_connectivity",
    ]);
    let app = Scratch::new("closest-typescript");
    app.write_client("typescript", "wiki", &tools);
    app.write(
        "closest.mjs",
        r#"import assert from "node:assert/strict";
import { client } from "./wiki/index.mjs";
assert.throws(() => client({}).wikipediaSearch, /search-wikipedia\(.*test_wikipedia_connectivity\(.*get_article\(/);
"#,
    );
    app.run("node", &["closest.mjs"]);

    let app = Scratch::new("closest-python");
    app.write_client("python", "wiki", &tools);
    app.write(
        "closest.py",
        r#"import re
from wiki import Wiki

try:
    Wiki(None).wikipediaSearch
except AttributeError as error:
    assert re.search(r"search_wikipedia\(.*test_wikipedia_connectivity\(.*get_article\(", str(error)), error
else:
    raise AssertionError
"#,
    );
    app.run(installed(".venv/bin/python"), &["closest.py"]);
}
