//! Declared types of call receivers, heritage clauses and abstract members in TypeScript and JavaScript.

use std::collections::HashMap;
use std::path::Path;

use tree_sitter::Node;

use super::{
    VAR_DECL_NODES, node_text, pattern_bindings, resolve_existing_prefix, resolve_relative_import,
};
use crate::generic::children;
use crate::model::{DeclaredType, Edge};

// Not a valid identifier, so no class can have this name.
const ARRAY_TYPE: &str = "[]";

enum TypeName {
    Parameter,
    Local,
    Namespace,
    Imported(DeclaredType),
}

enum Value {
    Variable(usize),
    Class,
    Imported(DeclaredType),
}

#[derive(Default, PartialEq)]
enum VariableType {
    /// Declared without a type and without a value.
    #[default]
    Open,
    Known(DeclaredType),
    Unknown,
}

impl From<Option<DeclaredType>> for VariableType {
    fn from(declared: Option<DeclaredType>) -> Self {
        declared.map_or(VariableType::Unknown, VariableType::Known)
    }
}

#[derive(PartialEq)]
struct Variable {
    ty: VariableType,
    annotated: bool,
    constructed_at_declaration: bool,
}

impl Variable {
    fn unknown() -> Self {
        Self {
            ty: VariableType::Unknown,
            annotated: false,
            constructed_at_declaration: false,
        }
    }

    fn assign(&mut self, value: VariableType) {
        if self.annotated {
            return;
        }
        self.ty = match (std::mem::take(&mut self.ty), value) {
            (current, VariableType::Open) => current,
            (VariableType::Open, value) => value,
            (current, value) if current == value => current,
            (current @ VariableType::Known(_), VariableType::Unknown)
                if self.constructed_at_declaration =>
            {
                current
            }
            _ => VariableType::Unknown,
        };
    }
}

struct Class {
    /// Set when a method called on `this` can be abstract or inherited.
    this_type: Option<DeclaredType>,
    /// Keyed by (is static, name).
    fields: HashMap<(bool, String), usize>,
}

#[derive(Clone, Copy)]
struct This {
    class: usize,
    is_static: bool,
}

#[derive(Default)]
struct Frame {
    types: HashMap<String, TypeName>,
    values: HashMap<String, Value>,
    this: Option<This>,
    class: Option<usize>,
    holds_var: bool,
}

enum Receiver {
    This(DeclaredType),
    Variable(usize),
}

struct Call {
    edge: usize,
    column: usize,
    receiver: Receiver,
}

/// Lexical scopes of one file. Calls are typed in `finish`, because a later
/// assignment can still make a variable's type unknown.
pub(super) struct DeclaredTypes<'a> {
    source: &'a [u8],
    path: &'a Path,
    frames: Vec<Frame>,
    variables: Vec<Variable>,
    classes: Vec<Class>,
    calls: Vec<Call>,
    relative_imports: HashMap<String, Option<String>>,
}

impl<'a> DeclaredTypes<'a> {
    pub(super) fn new(source: &'a [u8], path: &'a Path) -> Self {
        Self {
            source,
            path,
            frames: vec![Frame {
                holds_var: true,
                ..Frame::default()
            }],
            variables: Vec::new(),
            classes: Vec::new(),
            calls: Vec::new(),
            relative_imports: HashMap::new(),
        }
    }

    pub(super) fn enter(&mut self, node: Node<'_>) -> bool {
        match node.kind() {
            "program" => self.declare_statements(node),
            "statement_block" | "switch_body" => {
                self.push_frame();
                self.declare_statements(node);
                return true;
            }
            "for_statement" => {
                self.push_frame();
                if let Some(initializer) = node.child_by_field_name("initializer") {
                    self.declare_statement(initializer);
                }
                return true;
            }
            "for_in_statement" => {
                self.push_frame();
                self.bind_loop_variable(node);
                return true;
            }
            "catch_clause" => {
                self.push_frame();
                if let Some(parameter) = node.child_by_field_name("parameter") {
                    self.declare_unknown(parameter);
                }
                return true;
            }
            "class_declaration" | "abstract_class_declaration" | "class" => {
                self.enter_class(node);
                return true;
            }
            "public_field_definition" | "field_definition" => {
                self.enter_member(is_static(node));
                return true;
            }
            "class_static_block" => {
                self.enter_member(true);
                return true;
            }
            "function_declaration"
            | "generator_function_declaration"
            | "function_expression"
            | "generator_function"
            | "arrow_function"
            | "method_definition" => {
                self.enter_function(node);
                return true;
            }
            "assignment_expression" | "augmented_assignment_expression" => {
                self.record_assignment(node);
            }
            _ => {}
        }
        false
    }

    pub(super) fn leave(&mut self) {
        self.frames.pop();
    }

    pub(super) fn record_call(&mut self, call: Node<'_>, edge: usize) {
        let Some(callee) = call
            .child_by_field_name("function")
            .filter(|callee| callee.kind() == "member_expression")
        else {
            return;
        };
        let (Some(object), Some(property)) = (
            callee.child_by_field_name("object"),
            callee.child_by_field_name("property"),
        ) else {
            return;
        };
        if let Some(receiver) = self.receiver(unwrap(object)) {
            self.calls.push(Call {
                edge,
                column: property.start_position().column,
                receiver,
            });
        }
    }

    pub(super) fn finish(self, edges: &mut [Edge]) {
        for call in self.calls {
            let declared = match call.receiver {
                Receiver::This(declared) => declared,
                Receiver::Variable(id) => match &self.variables[id].ty {
                    VariableType::Known(declared) => declared.clone(),
                    VariableType::Open | VariableType::Unknown => continue,
                },
            };
            edges[call.edge].declared = Some(DeclaredType {
                column: call.column,
                ..declared
            });
        }
    }

    pub(super) fn heritage_type(&self, node: Node<'_>) -> Option<DeclaredType> {
        let declared = if node.kind() == "identifier" {
            let has_type_args = node
                .next_named_sibling()
                .is_some_and(|next| next.kind() == "type_arguments");
            self.constructed_type(node, has_type_args)
        } else {
            self.type_shape(node)
        };
        declared.map(|declared| DeclaredType {
            column: node.start_position().column,
            ..declared
        })
    }

    pub(super) fn relative_import(&mut self, spec: &str) -> Option<String> {
        if let Some(resolved) = self.relative_imports.get(spec) {
            return resolved.clone();
        }
        let resolved = resolve_relative_import(self.path, spec);
        self.relative_imports
            .insert(spec.to_string(), resolved.clone());
        resolved
    }

    // --- scopes ------------------------------------------------------------

    fn frame(&self) -> &Frame {
        self.frames.last().expect("root frame never popped")
    }

    fn push_frame(&mut self) -> &mut Frame {
        let Frame { this, class, .. } = *self.frame();
        self.frames.push(Frame {
            this,
            class,
            ..Frame::default()
        });
        self.frames.last_mut().expect("frame just pushed")
    }

    fn enter_member(&mut self, is_static: bool) {
        let this = self.frame().class.map(|class| This { class, is_static });
        self.push_frame().this = this;
    }

    fn enter_function(&mut self, node: Node<'_>) {
        let is_class_method = node.kind() == "method_definition"
            && node.parent().is_some_and(|p| p.kind() == "class_body");
        if is_class_method {
            self.enter_member(is_static(node));
        } else {
            let binds_this = node.kind() != "arrow_function";
            let frame = self.push_frame();
            if binds_this {
                frame.this = None;
            }
        }
        self.frames.last_mut().expect("frame just pushed").holds_var = true;
        self.declare_type_parameters(node);
        if let Some(parameter) = node.child_by_field_name("parameter") {
            self.declare_unknown(parameter);
        }
        if let Some(parameters) = node.child_by_field_name("parameters") {
            for parameter in named_children(parameters) {
                self.declare_parameter(parameter);
            }
        }
    }

    fn enter_class(&mut self, node: Node<'_>) {
        self.push_frame();
        self.declare_type_parameters(node);
        let has_parent = children(node)
            .into_iter()
            .filter(|child| child.kind() == "class_heritage")
            .flat_map(children)
            .any(|clause| matches!(clause.kind(), "extends_clause" | "extends"));
        let this_type = node
            .child_by_field_name("name")
            .filter(|_| has_parent || node.kind() == "abstract_class_declaration")
            .map(|name| DeclaredType {
                on_this: true,
                ..local_type(self.text(name))
            });
        let fields = node
            .child_by_field_name("body")
            .map(|body| self.class_fields(body))
            .unwrap_or_default();
        let class = self.classes.len();
        self.classes.push(Class { this_type, fields });
        self.frames.last_mut().expect("frame just pushed").class = Some(class);
    }

    fn class_fields(&mut self, body: Node<'_>) -> HashMap<(bool, String), usize> {
        let mut fields = HashMap::new();
        for member in named_children(body) {
            let name = member
                .child_by_field_name("name")
                .or_else(|| member.child_by_field_name("property"))
                .map(|name| self.text(name));
            let Some(name) = name else { continue };
            match member.kind() {
                "public_field_definition" | "field_definition" => {
                    let variable = self.variable(member, VariableType::Open);
                    let id = self.add_variable(variable);
                    fields.insert((is_static(member), name), id);
                }
                "method_definition" if name == "constructor" => {
                    let Some(parameters) = member.child_by_field_name("parameters") else {
                        continue;
                    };
                    for parameter in named_children(parameters)
                        .into_iter()
                        .filter(|p| is_parameter_property(*p))
                    {
                        if let Some(pattern) = parameter.child_by_field_name("pattern") {
                            let variable = self.variable(parameter, VariableType::Unknown);
                            let id = self.add_variable(variable);
                            fields.insert((false, self.text(pattern)), id);
                        }
                    }
                }
                _ => {}
            }
        }
        fields
    }

    // --- declarations --------------------------------------------------------

    // Names are declared before their block is walked: a function can use a
    // variable that is written below it.
    fn declare_statements(&mut self, block: Node<'_>) {
        for statement in named_children(block) {
            self.declare_statement(statement);
        }
    }

    fn declare_statement(&mut self, node: Node<'_>) {
        match node.kind() {
            "export_statement"
            | "ambient_declaration"
            | "expression_statement"
            | "switch_case"
            | "switch_default" => self.declare_statements(node),
            "import_statement" => self.declare_import(node),
            kind if VAR_DECL_NODES.contains(&kind) => {
                let frame = if kind == "variable_declaration" {
                    self.frames.iter().rposition(|f| f.holds_var).unwrap_or(0)
                } else {
                    self.frames.len() - 1
                };
                for declarator in named_children(node) {
                    self.declare_declarator(frame, declarator);
                }
            }
            "class_declaration" | "abstract_class_declaration" => {
                self.declare_type(node, TypeName::Local);
                if let Some(name) = node.child_by_field_name("name") {
                    self.bind_value(name, Value::Class);
                }
            }
            "interface_declaration" | "type_alias_declaration" | "enum_declaration" => {
                self.declare_type(node, TypeName::Local);
            }
            "internal_module" | "module" => self.declare_type(node, TypeName::Namespace),
            "function_declaration" | "generator_function_declaration" => {
                if let Some(name) = node.child_by_field_name("name") {
                    self.declare_unknown(name);
                }
            }
            _ => {}
        }
    }

    fn declare_type(&mut self, node: Node<'_>, type_name: TypeName) {
        if let Some(name) = node.child_by_field_name("name") {
            let name = self.text(name);
            self.bind_type(name, type_name);
        }
    }

    fn declare_type_parameters(&mut self, node: Node<'_>) {
        if let Some(parameters) = node.child_by_field_name("type_parameters") {
            for parameter in named_children(parameters) {
                self.declare_type(parameter, TypeName::Parameter);
            }
        }
    }

    fn declare_parameter(&mut self, parameter: Node<'_>) {
        let (pattern, value) = match parameter.kind() {
            "required_parameter" | "optional_parameter" => {
                (parameter.child_by_field_name("pattern"), None)
            }
            "assignment_pattern" => (
                parameter.child_by_field_name("left"),
                parameter.child_by_field_name("right"),
            ),
            _ => (Some(parameter), None),
        };
        let pattern = match pattern {
            Some(rest) if rest.kind() == "rest_pattern" => first_named_child(rest),
            pattern => pattern,
        };
        let Some(pattern) = pattern else { return };
        if pattern.kind() != "identifier" {
            self.declare_unknown(pattern);
            return;
        }
        let mut variable = self.variable(parameter, VariableType::Unknown);
        if let Some(value) = value {
            variable = self.initialized_variable(value);
        }
        let name = self.text(pattern);
        self.declare_variable(self.frames.len() - 1, name, variable);
    }

    fn declare_declarator(&mut self, frame: usize, declarator: Node<'_>) {
        let Some(target) = declarator.child_by_field_name("name") else {
            return;
        };
        let required = declarator
            .child_by_field_name("value")
            .and_then(|value| self.required_module(value));
        match (target.kind(), required) {
            ("identifier", Some((module, member))) => {
                let local = self.text(target);
                let imported = imported_type(member.as_deref(), &local, module);
                self.frames[frame]
                    .values
                    .insert(local, Value::Imported(imported));
            }
            ("object_pattern", Some((module, None))) => {
                for property in named_children(target) {
                    self.declare_required_property(frame, property, &module);
                }
            }
            ("identifier", None) => {
                let variable = self.variable(declarator, VariableType::Open);
                self.declare_variable(frame, self.text(target), variable);
            }
            _ => self.declare_unknown_in(frame, target),
        }
    }

    fn declare_required_property(&mut self, frame: usize, property: Node<'_>, module: &str) {
        let (exported, local) = match property.kind() {
            "shorthand_property_identifier_pattern" => (Some(property), Some(property)),
            "pair_pattern" => (
                property.child_by_field_name("key"),
                property
                    .child_by_field_name("value")
                    .filter(|value| value.kind() == "identifier"),
            ),
            _ => (None, None),
        };
        let (Some(exported), Some(local)) = (exported, local) else {
            self.declare_unknown_in(frame, property);
            return;
        };
        let local = self.text(local);
        let imported = imported_type(Some(&self.text(exported)), &local, module.to_string());
        self.frames[frame]
            .values
            .insert(local, Value::Imported(imported));
    }

    fn bind_loop_variable(&mut self, node: Node<'_>) {
        let Some(left) = node.child_by_field_name("left") else {
            return;
        };
        if node.child_by_field_name("kind").is_some() {
            self.declare_unknown(left);
        } else {
            self.assign(left, VariableType::Unknown);
        }
    }

    fn declare_unknown(&mut self, pattern: Node<'_>) {
        self.declare_unknown_in(self.frames.len() - 1, pattern);
    }

    fn declare_unknown_in(&mut self, frame: usize, pattern: Node<'_>) {
        for name in self.bound_names(pattern) {
            self.declare_variable(frame, name, Variable::unknown());
        }
    }

    fn declare_variable(&mut self, frame: usize, name: String, variable: Variable) {
        if let Some(Value::Variable(id)) = self.frames[frame].values.get(&name) {
            let declared_before = &mut self.variables[*id];
            if *declared_before != variable {
                *declared_before = Variable::unknown();
            }
            return;
        }
        let id = self.add_variable(variable);
        self.frames[frame].values.insert(name, Value::Variable(id));
    }

    fn add_variable(&mut self, variable: Variable) -> usize {
        self.variables.push(variable);
        self.variables.len() - 1
    }

    fn bind_type(&mut self, name: String, type_name: TypeName) {
        let frame = self.frames.last_mut().expect("root frame never popped");
        frame.types.insert(name, type_name);
    }

    fn bind_value(&mut self, name: Node<'_>, value: Value) {
        let name = self.text(name);
        let frame = self.frames.last_mut().expect("root frame never popped");
        frame.values.insert(name, value);
    }

    fn variable(&self, node: Node<'_>, absent: VariableType) -> Variable {
        if let Some(annotation) = node.child_by_field_name("type") {
            let declared = first_named_child(annotation).and_then(|ty| self.type_shape(ty));
            return Variable {
                ty: declared.into(),
                annotated: true,
                constructed_at_declaration: false,
            };
        }
        match node.child_by_field_name("value") {
            Some(value) => self.initialized_variable(value),
            None => Variable {
                ty: absent,
                ..Variable::unknown()
            },
        }
    }

    fn initialized_variable(&self, value: Node<'_>) -> Variable {
        let ty = self.assigned_type(value);
        Variable {
            constructed_at_declaration: matches!(ty, VariableType::Known(_)),
            annotated: false,
            ty,
        }
    }

    // --- imports -------------------------------------------------------------

    fn declare_import(&mut self, node: Node<'_>) {
        for child in named_children(node) {
            match child.kind() {
                "import_require_clause" => {
                    if let (Some(local), Some(module)) =
                        (first_named_child(child), self.source_module(child))
                    {
                        self.bind_import(local, None, module);
                    }
                }
                "import_clause" => {
                    if let Some(module) = self.source_module(node) {
                        self.declare_import_clause(child, &module);
                    }
                }
                _ => {}
            }
        }
    }

    fn declare_import_clause(&mut self, clause: Node<'_>, module: &str) {
        for child in named_children(clause) {
            match child.kind() {
                "identifier" => self.bind_import(child, None, module.to_string()),
                "namespace_import" => {
                    if let Some(local) = first_named_child(child) {
                        let name = self.text(local);
                        self.bind_import(local, Some(&name), module.to_string());
                    }
                }
                "named_imports" => {
                    for specifier in named_children(child) {
                        let Some(exported) = specifier.child_by_field_name("name") else {
                            continue;
                        };
                        let local = specifier.child_by_field_name("alias").unwrap_or(exported);
                        let exported = self.text(exported);
                        self.bind_import(local, Some(&exported), module.to_string());
                    }
                }
                _ => {}
            }
        }
    }

    fn bind_import(&mut self, local: Node<'_>, exported: Option<&str>, module: String) {
        let local = self.text(local);
        let imported = imported_type(exported, &local, module);
        let frame = self.frames.last_mut().expect("root frame never popped");
        frame
            .types
            .insert(local.clone(), TypeName::Imported(imported.clone()));
        frame.values.insert(local, Value::Imported(imported));
    }

    fn source_module(&mut self, node: Node<'_>) -> Option<String> {
        let source = node.child_by_field_name("source")?;
        self.module(source)
    }

    fn required_module(&mut self, value: Node<'_>) -> Option<(String, Option<String>)> {
        if value.kind() == "member_expression" {
            let (module, member) = self.required_module(value.child_by_field_name("object")?)?;
            let property = self.text(value.child_by_field_name("property")?);
            return member.is_none().then_some((module, Some(property)));
        }
        let function = value.child_by_field_name("function")?;
        if value.kind() != "call_expression" || self.text(function) != "require" {
            return None;
        }
        let argument = first_named_child(value.child_by_field_name("arguments")?)?;
        self.module(argument).map(|module| (module, None))
    }

    fn module(&mut self, string: Node<'_>) -> Option<String> {
        let fragment = named_children(string)
            .into_iter()
            .find(|child| child.kind() == "string_fragment")?;
        let spec = self.text(fragment);
        Some(
            self.relative_import(&spec)
                .or_else(|| typescript_source(self.path, &spec))
                .unwrap_or(spec),
        )
    }

    // --- assignments and receivers -------------------------------------------

    fn record_assignment(&mut self, node: Node<'_>) {
        if let (Some(left), Some(right)) = (
            node.child_by_field_name("left"),
            node.child_by_field_name("right"),
        ) {
            let value = self.assigned_type(right);
            self.assign(left, value);
        }
    }

    fn assign(&mut self, target: Node<'_>, value: VariableType) {
        let target = unwrap(target);
        if matches!(target.kind(), "object_pattern" | "array_pattern") {
            for name in self.bound_names(target) {
                if let Some(Value::Variable(id)) = self.value(&name) {
                    let id = *id;
                    self.variables[id].assign(VariableType::Unknown);
                }
            }
        } else if let Some(Receiver::Variable(id)) = self.receiver(target) {
            self.variables[id].assign(value);
        }
    }

    fn assigned_type(&self, value: Node<'_>) -> VariableType {
        match value.kind() {
            "null" | "undefined" => VariableType::Open,
            "new_expression" => value
                .child_by_field_name("constructor")
                .and_then(|constructor| {
                    let has_type_args = value.child_by_field_name("type_arguments").is_some();
                    self.constructed_type(constructor, has_type_args)
                })
                .into(),
            _ => VariableType::Unknown,
        }
    }

    fn receiver(&self, object: Node<'_>) -> Option<Receiver> {
        match object.kind() {
            "identifier" => match self.value(&self.text(object))? {
                Value::Variable(id) => Some(Receiver::Variable(*id)),
                Value::Class | Value::Imported(_) => None,
            },
            "this" => {
                let this = self.frame().this.filter(|this| !this.is_static)?;
                let this_type = self.classes[this.class].this_type.clone()?;
                Some(Receiver::This(this_type))
            }
            "member_expression" => {
                let owner = object.child_by_field_name("object")?;
                if unwrap(owner).kind() != "this" {
                    return None;
                }
                let this = self.frame().this?;
                let name = self.text(object.child_by_field_name("property")?);
                let id = self.classes[this.class]
                    .fields
                    .get(&(this.is_static, name))?;
                Some(Receiver::Variable(*id))
            }
            _ => None,
        }
    }

    // --- type names ----------------------------------------------------------

    fn type_shape(&self, node: Node<'_>) -> Option<DeclaredType> {
        match node.kind() {
            "type_identifier" => self.named_type(self.text(node)),
            "nested_type_identifier" => {
                let head = self.head_identifier(node.child_by_field_name("module")?)?;
                let name = self.text(node.child_by_field_name("name")?);
                Some(match self.type_name(&head) {
                    Some(TypeName::Imported(imported)) => member_type(name, imported),
                    Some(TypeName::Namespace) => local_type(name),
                    _ => local_type(self.text(node)),
                })
            }
            "generic_type" => self
                .type_shape(node.child_by_field_name("name")?)
                .map(|declared| DeclaredType {
                    type_args: true,
                    ..declared
                }),
            "predefined_type" => {
                let name = self.text(node);
                (!matches!(name.as_str(), "any" | "unknown")).then(|| local_type(name))
            }
            "array_type" | "tuple_type" => Some(local_type(ARRAY_TYPE.to_string())),
            "readonly_type" | "parenthesized_type" => self.type_shape(first_named_child(node)?),
            "union_type" => {
                let mut members = Vec::new();
                self.union_members(node, &mut members);
                match members.as_slice() {
                    [member] => self.type_shape(*member),
                    _ => None,
                }
            }
            _ => None,
        }
    }

    fn union_members<'t>(&self, node: Node<'t>, members: &mut Vec<Node<'t>>) {
        match node.kind() {
            "union_type" | "parenthesized_type" => {
                for member in named_children(node) {
                    self.union_members(member, members);
                }
            }
            "literal_type" if matches!(self.text(node).as_str(), "null" | "undefined") => {}
            _ => members.push(node),
        }
    }

    fn named_type(&self, name: String) -> Option<DeclaredType> {
        match self.type_name(&name) {
            Some(TypeName::Parameter) => None,
            Some(TypeName::Imported(imported)) => Some(imported.clone()),
            Some(TypeName::Local | TypeName::Namespace) | None => Some(local_type(name)),
        }
    }

    fn constructed_type(&self, constructor: Node<'_>, type_args: bool) -> Option<DeclaredType> {
        let declared = match constructor.kind() {
            "identifier" => {
                let name = self.text(constructor);
                match self.value(&name) {
                    Some(Value::Variable(_)) => return None,
                    Some(Value::Imported(imported)) => imported.clone(),
                    Some(Value::Class) | None => local_type(name),
                }
            }
            "member_expression" => {
                let head = self.head_identifier(constructor)?;
                let name = self.text(constructor.child_by_field_name("property")?);
                match (self.value(&head), self.type_name(&head)) {
                    (Some(Value::Variable(_)), _) => return None,
                    (Some(Value::Imported(imported)), _) => member_type(name, imported),
                    (None, Some(TypeName::Namespace)) => local_type(name),
                    _ => local_type(self.text(constructor)),
                }
            }
            _ => return None,
        };
        Some(DeclaredType {
            type_args,
            ..declared
        })
    }

    fn head_identifier(&self, node: Node<'_>) -> Option<String> {
        match node.kind() {
            "identifier" => Some(self.text(node)),
            "nested_identifier" | "member_expression" => {
                self.head_identifier(first_named_child(node)?)
            }
            _ => None,
        }
    }

    fn type_name(&self, name: &str) -> Option<&TypeName> {
        self.frames.iter().rev().find_map(|f| f.types.get(name))
    }

    fn value(&self, name: &str) -> Option<&Value> {
        self.frames.iter().rev().find_map(|f| f.values.get(name))
    }

    fn bound_names(&self, pattern: Node<'_>) -> Vec<String> {
        let mut bindings = Vec::new();
        pattern_bindings(self.source, pattern, &mut bindings);
        bindings.into_iter().map(|(name, _)| name).collect()
    }

    fn text(&self, node: Node<'_>) -> String {
        node_text(self.source, node).trim().to_string()
    }
}

fn local_type(name: String) -> DeclaredType {
    DeclaredType {
        name,
        module: None,
        default_import: false,
        type_args: false,
        on_this: false,
        column: 0,
    }
}

// Without an exported name the import is the module's default.
fn imported_type(exported: Option<&str>, local: &str, module: String) -> DeclaredType {
    let exported = exported.filter(|name| *name != "default");
    DeclaredType {
        module: Some(module),
        default_import: exported.is_none(),
        ..local_type(exported.unwrap_or(local).to_string())
    }
}

fn member_type(name: String, imported: &DeclaredType) -> DeclaredType {
    DeclaredType {
        module: imported.module.clone(),
        ..local_type(name)
    }
}

// TypeScript ES modules import a source file by its compiled name.
fn typescript_source(importer: &Path, spec: &str) -> Option<String> {
    if !spec.starts_with('.') {
        return None;
    }
    let (stem, extension) = spec.rsplit_once('.')?;
    let sources: &[&str] = match extension {
        "js" => &["ts", "tsx", "d.ts"],
        "jsx" => &["tsx"],
        "mjs" => &["mts", "d.mts"],
        "cjs" => &["cts", "d.cts"],
        _ => return None,
    };
    let base = resolve_existing_prefix(&importer.parent()?.join(stem));
    let base = base.to_string_lossy().into_owned();
    sources
        .iter()
        .any(|source| Path::new(&format!("{base}.{source}")).is_file())
        .then_some(base)
}

fn named_children(node: Node<'_>) -> Vec<Node<'_>> {
    children(node)
        .into_iter()
        .filter(|child| child.is_named() && child.kind() != "comment")
        .collect()
}

fn first_named_child(node: Node<'_>) -> Option<Node<'_>> {
    named_children(node).into_iter().next()
}

fn unwrap(node: Node<'_>) -> Node<'_> {
    if matches!(
        node.kind(),
        "non_null_expression" | "parenthesized_expression"
    ) && let Some(inner) = first_named_child(node)
    {
        return unwrap(inner);
    }
    node
}

fn is_static(member: Node<'_>) -> bool {
    children(member)
        .into_iter()
        .any(|child| matches!(child.kind(), "static" | "static get"))
}

fn is_parameter_property(parameter: Node<'_>) -> bool {
    children(parameter).into_iter().any(|child| {
        matches!(
            child.kind(),
            "accessibility_modifier" | "override_modifier" | "readonly"
        )
    })
}

#[cfg(test)]
mod tests {
    use super::super::WebParser;
    use super::*;
    use crate::model::{AbstractMember, ParsedFile};

    fn parse(file: &str, source: &str) -> ParsedFile {
        let path = Path::new(file);
        WebParser::for_path(path)
            .expect("web file")
            .parse_source(path, source.as_bytes())
    }

    /// `[this ]Name[<>][ from module][ (default)]`, or `-` without a declared type.
    fn describe(declared: Option<&DeclaredType>) -> String {
        let Some(declared) = declared else {
            return "-".to_string();
        };
        let mut text = String::new();
        if declared.on_this {
            text.push_str("this ");
        }
        text.push_str(&declared.name);
        if declared.type_args {
            text.push_str("<>");
        }
        if let Some(module) = &declared.module {
            text.push_str(&format!(" from {module}"));
        }
        if declared.default_import {
            text.push_str(" (default)");
        }
        text
    }

    /// Receiver types of the `save` calls, in source order.
    fn save_receivers(file: &str, source: &str) -> Vec<String> {
        parse(file, source)
            .edges
            .iter()
            .filter(|edge| edge.kind == "calls" && edge.target_name == "save")
            .map(|edge| describe(edge.declared.as_ref()))
            .collect()
    }

    fn assert_receivers(cases: &[(&str, &str, &[&str])]) {
        for (file, source, expected) in cases {
            assert_eq!(save_receivers(file, source), *expected, "{source}");
        }
    }

    #[test]
    fn written_type_shapes_give_the_known_type_or_none() {
        for (annotation, expected) in [
            ("Repo", "Repo"),
            ("Repo | null", "Repo"),
            ("undefined | Repo | null", "Repo"),
            ("(Repo | null)", "Repo"),
            ("Repo<User>", "Repo<>"),
            ("Repo<User> | null", "Repo<>"),
            ("string", "string"),
            ("Repo[]", "[]"),
            ("readonly Repo[]", "[]"),
            ("[Repo, Repo]", "[]"),
            ("Express.Repo", "Express.Repo"),
            ("Local.Repo", "Repo"),
            ("any", "-"),
            ("unknown", "-"),
            ("any | null", "-"),
            ("T", "-"),
            ("T | null", "-"),
            ("{ save(): void }", "-"),
            ("Repo | Other", "-"),
            ("Repo & Other", "-"),
            ("typeof repo", "-"),
        ] {
            let source = format!(
                "namespace Local {{ export class Repo {{}} }}\nfunction run<T>(x: {annotation}) {{ x.save(); }}\n"
            );
            assert_eq!(save_receivers("a.ts", &source), [expected], "{annotation}");
        }
    }

    #[test]
    fn every_declaration_site_types_its_receiver() {
        assert_receivers(&[
            (
                "a.ts",
                "class A { run() { this.repo.save(); } constructor(@Inject(REPO) private readonly repo: Repo, readonly other: Other, plain: Plain) {} go() { this.other?.save(); this.plain.save(); } }",
                &["Repo", "Other", "-"],
            ),
            (
                "a.ts",
                "class A { run() { this.repo!.save(); this.#own.save(); this.made.save(); this.none.save(); } repo?: Repo; #own: Own; made = new Made(); none; }",
                &["Repo", "Own", "Made", "-"],
            ),
            (
                "a.ts",
                "class A { repo; constructor() { this.repo = new Repo(); } run() { this.repo.save(); } }",
                &["Repo"],
            ),
            (
                "a.ts",
                "class A { static repo: Shared; repo: Own; static make() { this.repo.save(); } run() { this.repo.save(); } }",
                &["Shared", "Own"],
            ),
            (
                "a.ts",
                "function run(a: Repo, b?: Repo, c = new Repo()) { a.save(); b?.save(); c.save(); const d: Repo = make(); d.save(); const e = new Repo<User>(); e.save(); const f = make(); f.save(); }",
                &["Repo", "Repo", "Repo", "Repo", "Repo<>", "-"],
            ),
            (
                "a.ts",
                "class A { constructor(private repo: Repo) {} go = () => this.repo.save(); }\nfunction run(...all: Repo[]) { all.save(); }",
                &["Repo", "[]"],
            ),
            (
                "a.js",
                "class A { repo = new Repo(); run() { this.repo.save(); } }\nfunction go(a, b = new Repo()) { a.save(); b.save(); }",
                &["Repo", "-", "Repo"],
            ),
        ]);
    }

    #[test]
    fn imports_name_the_exported_type_and_its_module() {
        assert_receivers(&[
            (
                "a.ts",
                "import { Repo as Store, Item } from './repo';\nfunction run(a: Store, b: Item) { a.save(); b.save(); new Store(); }",
                &["Repo from ./repo", "Item from ./repo"],
            ),
            (
                "a.ts",
                "import type { Repo } from './repo';\nimport { type Item as Thing } from './item';\nfunction run(a: Repo, b: Thing) { a.save(); b.save(); }",
                &["Repo from ./repo", "Item from ./item"],
            ),
            (
                "a.ts",
                "import Store from './repo';\nimport { default as Other } from './other';\nfunction run(a: Store, b: Other) { a.save(); b.save(); }",
                &[
                    "Store from ./repo (default)",
                    "Other from ./other (default)",
                ],
            ),
            (
                "a.ts",
                "import * as db from './repo';\nfunction run(a: db.Repo<User>) { a.save(); const b = new db.Repo(); b.save(); }",
                &["Repo<> from ./repo", "Repo from ./repo"],
            ),
            (
                "a.ts",
                "import Store = require('./repo');\nfunction run(a: Store) { a.save(); }",
                &["Store from ./repo (default)"],
            ),
            (
                "a.js",
                "const Store = require('./repo');\nconst { Repo, Item: Thing } = require('./named');\nconst One = require('./many').One;\nnew Store();\nconst a = new Store(); a.save();\nconst b = new Repo(); b.save();\nconst c = new Thing(); c.save();\nconst d = new One(); d.save();\nconst e = new Store.Inner(); e.save();",
                &[
                    "Store from ./repo (default)",
                    "Repo from ./named",
                    "Item from ./named",
                    "One from ./many",
                    "Inner from ./repo",
                ],
            ),
            (
                "a.ts",
                "import { Repo } from './repo';\nconst token = Symbol('Repo');\nclass A { constructor(private repo: Repo) {} run() { this.repo.save(); } }",
                &["Repo from ./repo"],
            ),
        ]);
    }

    #[test]
    fn compiled_extension_in_an_import_leads_to_the_typescript_file() {
        let dir = std::env::temp_dir().join(format!("cairn-declared-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).expect("mkdir");
        std::fs::write(dir.join("repo.ts"), "export class Repo {}\n").expect("write repo");
        let importer = dir.join("a.ts");
        let source =
            "import { Repo } from './repo.js';\nfunction run(repo: Repo) { repo.save(); }\n";
        let parsed = parse(importer.to_str().expect("utf-8 path"), source);
        let module = dir.canonicalize().expect("temp dir").join("repo");
        let declared = parsed.edges[0].declared.as_ref().expect("declared type");
        assert_eq!(declared.module.as_deref(), module.to_str());
        assert_eq!(parsed.imports[0].imported_path, "./repo.js");
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn inner_bindings_hide_outer_ones() {
        assert_receivers(&[
            (
                "a.ts",
                "function run(repo: Repo, all) { all.map(repo => repo.save()); all.map((repo) => { repo.save(); }); for (const repo of all) { repo.save(); } try {} catch (repo) { repo.save(); } { const { repo } = all; repo.save(); } repo.save(); }",
                &["-", "-", "-", "-", "-", "Repo"],
            ),
            (
                "a.ts",
                "function run(repo: Repo) { if (repo) { const go = () => repo.save(); const repo = new Other(); repo.save(); } switch (1) { case 1: const repo = make(); repo.save(); } repo.save(); }",
                &["Other", "Other", "-", "Repo"],
            ),
            (
                "a.ts",
                "import { Repo } from './repo';\nfunction run<Repo>(repo: Repo) { repo.save(); }\nfunction go() { class Repo {} const repo = new Repo(); repo.save(); }\nfunction use(Repo) { const repo = new Repo(); repo.save(); }",
                &["-", "Repo", "-"],
            ),
            (
                "a.ts",
                "class A { repo: Repo; run() { [1].map(() => this.repo.save()); function inner() { this.repo.save(); } const o = { go() { this.repo.save(); } }; const B = class { repo: Other; go() { this.repo.save(); } }; } }",
                &["Repo", "-", "-", "Other"],
            ),
            (
                "a.js",
                "function draw() { store.save(); }\nvar store = new Repo();\nfunction go(on) { if (on) { var store = new Other(); } store.save(); }",
                &["Repo", "Other"],
            ),
        ]);
    }

    #[test]
    fn conflicting_assignments_make_a_variable_unknown() {
        assert_receivers(&[
            (
                "a.ts",
                "let a = new Repo(); a.save(); a = new Other(); a.save();",
                &["-", "-"],
            ),
            (
                "a.ts",
                "let a; a = new Repo(); a.save(); let b = null; b ??= new Repo(); b.save();",
                &["Repo", "Repo"],
            ),
            (
                "a.ts",
                "let a; if (x) { a = new Repo(); } else { a = make(); } a.save(); let b; [b] = x; b = new Repo(); b.save();",
                &["-", "-"],
            ),
            (
                "a.ts",
                "let a: Repo = new Other(); a = new Third(); a.save();",
                &["Repo"],
            ),
        ]);
    }

    #[test]
    fn calls_on_this_name_the_class_only_when_the_method_can_come_from_elsewhere() {
        assert_receivers(&[
            (
                "a.ts",
                "abstract class A { run() { this.save(); [1].map(() => this.save()); } static make() { this.save(); } }",
                &["this A", "this A", "-"],
            ),
            (
                "a.ts",
                "class A extends Base { run() { this.save(); } }\nclass B implements Port { run() { this.save(); } }",
                &["this A", "-"],
            ),
            (
                "a.js",
                "class A extends Base { run() { this.save(); } }\nclass B { run() { this.save(); } }",
                &["this A", "-"],
            ),
        ]);
    }

    #[test]
    fn declared_column_is_the_called_name_and_the_edge_column_stays() {
        let parsed = parse("a.ts", "function run(repo: Repo) { repo.save(); }");
        let edge = &parsed.edges[0];
        assert_eq!(edge.declared.as_ref().map(|d| d.column), Some(32));
        assert_eq!(edge.column, 0);
        assert_eq!(edge.receiver_type.as_deref(), Some("Repo"));
    }

    #[test]
    fn heritage_names_carry_their_import() {
        let heritage = |file: &str, source: &str| -> Vec<(String, String)> {
            parse(file, source)
                .edges
                .iter()
                .filter(|edge| edge.kind != "calls")
                .map(|edge| {
                    (
                        edge.kind.as_str().to_string(),
                        describe(edge.declared.as_ref()),
                    )
                })
                .collect()
        };
        let source = "import { Base as Root, Port } from './core';\ninterface Wide extends Port, Local {}\nclass A extends Root<User> implements Port, Repo<User> {}\nconst Mixed = mix(Root);\nclass B extends Mixed {}\n";
        assert_eq!(
            heritage("a.ts", source),
            [
                ("extends", "Port from ./core"),
                ("extends", "Local"),
                ("extends", "Base<> from ./core"),
                ("implements", "Port from ./core"),
                ("implements", "Repo<>"),
                ("extends", "-"),
            ]
            .map(|(kind, declared)| (kind.to_string(), declared.to_string()))
        );
        assert_eq!(
            heritage(
                "a.js",
                "const Base = require('./base');\nclass A extends Base {}\n"
            ),
            [(
                "extends".to_string(),
                "Base from ./base (default)".to_string()
            )]
        );
    }

    #[test]
    fn abstract_methods_are_listed_apart_from_symbols() {
        let parsed = parse(
            "a.ts",
            "export abstract class Repo {\n  protected abstract save(): void;\n  load(): void {}\n}\n",
        );
        assert_eq!(
            parsed.abstract_members,
            [AbstractMember {
                owner: "Repo".to_string(),
                name: "save".to_string(),
                line: 2,
            }]
        );
        assert!(parsed.symbols.iter().all(|symbol| symbol.name != "save"));
    }
}
