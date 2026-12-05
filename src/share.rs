use std::collections::BTreeMap;
use std::collections::hash_map;
use std::iter;
use std::ops::Index;

use crate::json::quoted;
use crate::names::{Allocator, Map, type_identifier};
use crate::schema::{self, Cyclic, Kind, Literal, Parsed, ParsedShape, parse_shape};
use crate::tools::{Refusal, Tools};

pub const EXPORT_NAMES: [&str; 4] = ["Inputs", "Outputs", "InputTypes", "OutputTypes"];

#[derive(PartialEq)]
pub enum Type {
    Unknown,
    Never,
    String,
    Integer,
    Number,
    Boolean,
    Null,
    Literal(Literal),
    Array(Box<Type>),
    Tuple {
        prefix: Vec<Type>,
        min: i64,
        rest: Rest,
    },
    Object {
        fields: Vec<Field>,
        rest: Rest,
    },
    Union(Vec<Type>),
    Intersection(Vec<Type>),
    Declared(DeclarationId),
}

#[derive(PartialEq)]
pub enum Rest {
    Implicit,
    Closed,
    Open { value: Box<Type>, recursive: bool },
}

#[derive(PartialEq)]
pub struct Field {
    pub name: String,
    pub value: Type,
    pub required: bool,
}

impl Type {
    pub fn unwrapped(&self) -> &Type {
        let mut value = self;
        while let Type::Union(items) | Type::Intersection(items) = value
            && let [only] = items.as_slice()
        {
            value = only;
        }
        value
    }

    pub fn map_value(&self) -> Option<&Type> {
        match self {
            Type::Object {
                fields,
                rest: Rest::Open { value, .. },
            } if fields.is_empty() => Some(value),
            _ => None,
        }
    }
}

#[derive(Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct DeclarationId(usize);

pub struct Declaration {
    pub value: Type,
    pub cyclic: bool,
    label: String,
    key: Vec<u8>,
}

#[derive(Default)]
pub struct Declarations(Vec<Declaration>);

impl Index<DeclarationId> for Declarations {
    type Output = Declaration;

    fn index(&self, id: DeclarationId) -> &Declaration {
        &self.0[id.0]
    }
}

impl Declarations {
    fn expanded<'t>(&'t self, value: &'t Type) -> &'t Type {
        match value.unwrapped() {
            Type::Declared(id) => self[*id].value.unwrapped(),
            value => value,
        }
    }

    pub fn merged<'t>(
        &'t self,
        items: &'t [Type],
        expands: impl Fn(&Declaration) -> bool,
    ) -> Option<Merged<'t>> {
        let mut fields = BTreeMap::new();
        let mut open = false;
        for item in items {
            let item = match item.unwrapped() {
                Type::Declared(id) if expands(&self[*id]) => self[*id].value.unwrapped(),
                item => item,
            };
            let Type::Object { fields: own, rest } = item else {
                return None;
            };
            open |= matches!(rest, Rest::Open { .. });
            for field in own {
                let previous: Option<&Field> = fields.insert(field.name.as_str(), field);
                if previous.is_some_and(|previous| previous != field) {
                    return None;
                }
            }
        }
        let fields = fields.into_values().collect();
        Some(Merged { fields, open })
    }
}

pub struct Merged<'t> {
    pub fields: Vec<&'t Field>,
    pub open: bool,
}

pub struct Shape {
    pub value: Type,
    pub named: Vec<Field>,
    pub declared: Vec<DeclarationId>,
}

pub struct Tool {
    pub input: Shape,
    pub output: Option<Shape>,
}

impl Tool {
    pub fn shapes(&self) -> impl Iterator<Item = &Shape> {
        iter::once(&self.input).chain(&self.output)
    }
}

pub struct Catalog {
    pub tools: BTreeMap<String, Tool>,
    pub declarations: Declarations,
}

impl Catalog {
    pub fn methods(&self, name: fn(&str) -> String) -> Vec<String> {
        let mut names = Allocator::reserving(&["Caller", "Outputs"]);
        let tools = self.tools.keys();
        tools.map(|tool| names.unique(&name(tool))).collect()
    }

    /// Each tool's name and signature as a list literal that JavaScript and Python both read.
    pub fn signatures<'n>(&self, names: impl IntoIterator<Item = &'n str>, unpack: &str) -> String {
        let declarations = &self.declarations;
        let signatures = self.tools.values().zip(names).map(|(tool, name)| {
            let alternatives = match declarations.expanded(&tool.input.value) {
                Type::Union(items) => items.as_slice(),
                value => std::slice::from_ref(value),
            };
            let alternatives = alternatives.iter().map(|alternative| {
                let items = match declarations.expanded(alternative) {
                    Type::Intersection(items) => items.as_slice(),
                    value => std::slice::from_ref(value),
                };
                let Some(merged) = declarations.merged(items, |_| true) else {
                    return "...".to_string();
                };
                let fields = merged.fields.iter().map(|field| {
                    let optional = if field.required { "" } else { "?" };
                    format!("{}{optional}", field.name)
                });
                format!("{unpack}{{{}}}", fields.collect::<Vec<_>>().join(", "))
            });
            let signature = format!("{name}({})", alternatives.collect::<Vec<_>>().join(" | "));
            format!("[{}, {}]", quoted(name), quoted(&signature))
        });
        format!("[{}]", signatures.collect::<Vec<_>>().join(", "))
    }
}

pub type Declares = fn(&Parsed) -> bool;

fn candidate(value: &Parsed) -> bool {
    !value.definition.is_empty()
        || matches!(value.kind(), Kind::Object { fields, .. } if !fields.is_empty())
}

pub fn parse_catalog(tools: &Tools, declares: Declares) -> Result<Catalog, Refusal> {
    let mut cyclic = Vec::new();
    let (mut inputs, mut outputs) = (Vec::new(), Vec::new());
    for tool in tools.values() {
        inputs.push(parse_shape(&tool.input, &mut cyclic)?);
        if let Some(output) = &tool.output {
            outputs.push(parse_shape(output, &mut cyclic)?);
        }
    }
    let mut declarations = Declarations::default();
    let inputs = share(inputs, declares, &cyclic, &mut declarations);
    let mut outputs = share(outputs, declares, &cyclic, &mut declarations).into_iter();
    let tools = tools
        .iter()
        .zip(inputs)
        .map(|((name, tool), input)| {
            let output = tool.output.as_ref().and_then(|_| outputs.next());
            (name.clone(), Tool { input, output })
        })
        .collect();
    Ok(Catalog {
        tools,
        declarations,
    })
}

struct SharedType<'s> {
    declaration: DeclarationId,
    source: &'s Parsed,
    shape: usize,
    values: usize,
    several: bool,
    attached: bool,
    built: bool,
}

impl SharedType<'_> {
    fn repeated(&self) -> bool {
        self.values > 1 || self.several
    }
}

struct Sharing<'s> {
    cyclic: &'s [Cyclic],
    declares: Declares,
    current: usize,
    types: Map<Vec<u8>, usize>,
    shared: Vec<SharedType<'s>>,
    references: Vec<usize>,
    declarations: &'s mut Declarations,
    declared: Vec<Vec<DeclarationId>>,
}

fn share(
    shapes: Vec<ParsedShape>,
    declares: Declares,
    cyclic: &[Cyclic],
    declarations: &mut Declarations,
) -> Vec<Shape> {
    let mut sharing = Sharing {
        cyclic,
        declares,
        current: 0,
        types: Map::default(),
        shared: Vec::new(),
        references: Vec::new(),
        declarations,
        declared: vec![Vec::new(); shapes.len()],
    };
    for (i, shape) in shapes.iter().enumerate() {
        sharing.current = i;
        sharing.count(&shape.value, false);
        for value in shape.named.values() {
            sharing.count(value, true);
        }
    }
    let mut rewritten = Vec::with_capacity(shapes.len());
    for shape in &shapes {
        for value in &shape.declared {
            if let Some(&shared) = sharing.types.get(&value.key()) {
                sharing.attach(shared);
                sharing.reference(shared);
            }
        }
        let value = sharing.rewrite(&shape.value);
        let named = shape
            .named
            .iter()
            .map(|(name, value)| Field {
                name: name.clone(),
                value: sharing.rewrite(value),
                required: true,
            })
            .collect();
        sharing.build();
        rewritten.push((value, named));
    }
    rewritten
        .into_iter()
        .zip(sharing.declared)
        .map(|((value, named), declared)| Shape {
            value,
            named,
            declared,
        })
        .collect()
}

impl<'s> Sharing<'s> {
    fn count(&mut self, value: &'s Parsed, named: bool) {
        let cyclic = self.cyclic;
        let mut pending = vec![(value, named)];
        while let Some((value, named)) = pending.pop() {
            let (source, definition, recursive) = match value.kind() {
                Kind::Declared(id) => (&cyclic[id.0].value, &cyclic[id.0].definition, true),
                _ => (value, &value.definition, false),
            };
            if (recursive || candidate(value))
                && !self.mention(value.key(), source, definition, recursive, named)
            {
                continue;
            }
            let (items, fields, rest) = source.kind().members();
            let fields = fields.iter().map(|field| &field.value);
            pending.extend(items.iter().chain(fields).map(|item| (item, false)));
            if let Some(schema::Rest::Open(value)) = rest {
                pending.push((value, false));
            }
        }
    }

    fn mention(
        &mut self,
        key: Vec<u8>,
        source: &'s Parsed,
        definition: &str,
        cyclic: bool,
        named: bool,
    ) -> bool {
        let (index, first) = match self.types.entry(key) {
            hash_map::Entry::Occupied(entry) => (*entry.get(), false),
            hash_map::Entry::Vacant(entry) => {
                let label = if definition.is_empty() {
                    structural_label(source, self.cyclic)
                } else {
                    definition.to_string()
                };
                self.declarations.0.push(Declaration {
                    value: Type::Unknown,
                    cyclic,
                    label,
                    key: entry.key().clone(),
                });
                self.shared.push(SharedType {
                    declaration: DeclarationId(self.declarations.0.len() - 1),
                    source,
                    shape: self.current,
                    values: 0,
                    several: false,
                    attached: false,
                    built: false,
                });
                (*entry.insert(self.shared.len() - 1), true)
            }
        };
        let current = self.current;
        let shared = &mut self.shared[index];
        shared.several = shared.several || shared.shape != current;
        if !named {
            shared.values += 1;
        }
        first
    }

    fn rewrite(&mut self, value: &Parsed) -> Type {
        let named = !value.definition.is_empty() || matches!(value.kind(), Kind::Declared(_));
        if named || candidate(value) {
            let shared = self.types[&value.key()];
            if named || self.shared[shared].repeated() && (self.declares)(value) {
                return self.reference(shared);
            }
        }
        self.rewrite_within(value)
    }

    fn rewrite_rest(&mut self, rest: &schema::Rest) -> Rest {
        match rest {
            schema::Rest::Implicit => Rest::Implicit,
            schema::Rest::Closed => Rest::Closed,
            schema::Rest::Open(value) => Rest::Open {
                value: Box::new(self.rewrite(value)),
                recursive: value.recursive(),
            },
        }
    }

    fn rewrite_within(&mut self, value: &Parsed) -> Type {
        match value.kind() {
            Kind::Unknown => Type::Unknown,
            Kind::Never => Type::Never,
            Kind::String => Type::String,
            Kind::Integer => Type::Integer,
            Kind::Number => Type::Number,
            Kind::Boolean => Type::Boolean,
            Kind::Null => Type::Null,
            Kind::Literal(literal) => Type::Literal(literal.clone()),
            Kind::Array(item) => Type::Array(Box::new(self.rewrite(item))),
            Kind::Tuple { prefix, min, rest } => Type::Tuple {
                prefix: prefix.iter().map(|item| self.rewrite(item)).collect(),
                min: *min,
                rest: self.rewrite_rest(rest),
            },
            Kind::Object { fields, rest } => Type::Object {
                fields: fields
                    .iter()
                    .map(|field| Field {
                        name: field.name.clone(),
                        value: self.rewrite(&field.value),
                        required: field.required,
                    })
                    .collect(),
                rest: self.rewrite_rest(rest),
            },
            Kind::Union(items) => {
                Type::Union(items.iter().map(|item| self.rewrite(item)).collect())
            }
            Kind::Intersection(items) => {
                Type::Intersection(items.iter().map(|item| self.rewrite(item)).collect())
            }
            Kind::Declared(_) => self.rewrite(value),
        }
    }

    fn attach(&mut self, shared: usize) {
        let shared = &mut self.shared[shared];
        if !shared.attached {
            shared.attached = true;
            self.declared[shared.shape].push(shared.declaration);
        }
    }

    fn reference(&mut self, shared: usize) -> Type {
        self.references.push(shared);
        Type::Declared(self.shared[shared].declaration)
    }

    fn build(&mut self) {
        self.references.reverse();
        while let Some(shared) = self.references.pop() {
            self.attach(shared);
            let shared = &mut self.shared[shared];
            if !std::mem::replace(&mut shared.built, true) {
                let (declaration, source) = (shared.declaration, shared.source);
                let waiting = self.references.len();
                self.declarations.0[declaration.0].value = self.rewrite_within(source);
                self.references[waiting..].reverse();
            }
        }
    }
}

fn structural_label(value: &Parsed, cyclic: &[Cyclic]) -> String {
    let Kind::Object { fields, .. } = value.kind() else {
        return String::new();
    };
    let mut label = String::new();
    for field in fields.iter().take(3) {
        let name = match field.value.kind() {
            Kind::Declared(id) if !cyclic[id.0].definition.is_empty() => &cyclic[id.0].definition,
            _ if !field.value.definition.is_empty() => &field.value.definition,
            _ => &field.name,
        };
        label.push_str(&type_identifier(name));
    }
    if fields.len() > 3 {
        label.push_str("Etc");
    }
    label
}

pub struct Scope<'d> {
    pub declarations: &'d Declarations,
    pub names: Allocator,
    declared: Vec<String>,
}

impl<'d> Scope<'d> {
    pub fn new(catalog: &'d Catalog, mut names: Allocator) -> Scope<'d> {
        let declarations = &catalog.declarations;
        let mut declared = vec![String::new(); declarations.0.len()];
        for (i, direction) in ["Input", "Output"].into_iter().enumerate() {
            let shapes = catalog
                .tools
                .values()
                .filter_map(|tool| tool.shapes().nth(i));
            let mut ids: Vec<DeclarationId> = shapes
                .flat_map(|shape| shape.declared.iter().copied())
                .collect();
            ids.sort_by(|a, b| {
                let (a, b) = (&declarations[*a], &declarations[*b]);
                (&a.label, &a.key).cmp(&(&b.label, &b.key))
            });
            for id in ids {
                let label = type_identifier(&declarations[id].label);
                declared[id.0] = names.unique(&format!("{direction}{label}"));
            }
        }
        Scope {
            declarations,
            names,
            declared,
        }
    }

    pub fn name(&self, id: DeclarationId) -> &str {
        &self.declared[id.0]
    }
}
