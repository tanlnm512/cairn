//! NestJS routes read from controller and method decorators.

use std::collections::HashSet;

use tree_sitter::Node;

use super::node_text;
use crate::generic::children;
use crate::model::Route;

const ROUTE_DECORATORS: &[&str] = &[
    "Get", "Post", "Put", "Patch", "Delete", "Options", "Head", "All",
];

/// Bounds the work one crafted method can cause: two path lists multiply.
const MAX_PATH_COMBINATIONS: usize = 1_000;

/// Routes a class method handles; `handler` is its index in `ParsedFile.symbols`.
pub(super) fn method_routes(source: &[u8], method: Node<'_>, handler: usize) -> Vec<Route> {
    let mut routes = Vec::new();
    let verbs: Vec<DecoratorCall<'_>> = method_decorators(method)
        .into_iter()
        .filter_map(|decorator| decorator_call(source, decorator))
        .filter(|call| ROUTE_DECORATORS.contains(&call.name.as_str()))
        .collect();
    if verbs.is_empty() {
        return routes;
    }
    let Some(controller) = class_decorators(method)
        .into_iter()
        .filter_map(|decorator| decorator_call(source, decorator))
        .find(|call| call.name == "Controller")
    else {
        return routes;
    };
    let prefixes = controller_paths(source, controller.argument);
    let mut seen = HashSet::new();
    let mut remaining = MAX_PATH_COMBINATIONS;
    for verb in &verbs {
        let suffixes = listed_paths(source, verb.argument);
        let combinations = prefixes
            .iter()
            .flat_map(|prefix| suffixes.iter().map(move |suffix| (prefix, suffix)))
            .take(remaining);
        for (prefix, suffix) in combinations {
            remaining -= 1;
            let path = join_paths(prefix, suffix);
            // `["", "/"]` names one route twice.
            if seen.insert((verb.line, verb.name.as_str(), path.clone())) {
                routes.push(Route {
                    method: verb.name.to_uppercase(),
                    path,
                    line: verb.line,
                    handler,
                });
            }
        }
    }
    routes
}

struct DecoratorCall<'t> {
    name: String,
    argument: Option<Node<'t>>,
    line: usize,
}

fn decorator_call<'t>(source: &[u8], decorator: Node<'t>) -> Option<DecoratorCall<'t>> {
    let call = children(decorator)
        .into_iter()
        .find(|child| child.kind() == "call_expression")?;
    let name = call
        .child_by_field_name("function")
        .filter(|function| function.kind() == "identifier")?;
    let argument = children(call.child_by_field_name("arguments")?)
        .into_iter()
        .find(|child| child.is_named() && child.kind() != "comment");
    Some(DecoratorCall {
        name: node_text(source, name),
        argument,
        line: decorator.start_position().row + 1,
    })
}

fn own_decorators(node: Node<'_>) -> Vec<Node<'_>> {
    children(node)
        .into_iter()
        .filter(|child| child.kind() == "decorator")
        .collect()
}

// The TypeScript grammar puts them before the method, the JavaScript grammar inside it.
fn method_decorators(method: Node<'_>) -> Vec<Node<'_>> {
    let mut decorators: Vec<Node<'_>> =
        std::iter::successors(method.prev_sibling(), |node| node.prev_sibling())
            .take_while(|node| matches!(node.kind(), "decorator" | "comment"))
            .filter(|node| node.kind() == "decorator")
            .collect();
    decorators.reverse();
    decorators.extend(own_decorators(method));
    decorators
}

fn class_decorators(method: Node<'_>) -> Vec<Node<'_>> {
    let Some(class) = method
        .parent()
        .filter(|body| body.kind() == "class_body")
        .and_then(|body| body.parent())
    else {
        return Vec::new();
    };
    let mut decorators = own_decorators(class);
    if let Some(export) = class.parent().filter(|p| p.kind() == "export_statement") {
        decorators.extend(own_decorators(export));
    }
    decorators
}

fn controller_paths(source: &[u8], argument: Option<Node<'_>>) -> Vec<String> {
    match argument {
        Some(options) if options.kind() == "object" => {
            listed_paths(source, path_option(source, options))
        }
        _ => listed_paths(source, argument),
    }
}

fn path_option<'t>(source: &[u8], options: Node<'t>) -> Option<Node<'t>> {
    let entries = children(options);
    let written = entries.iter().find_map(|entry| match entry.kind() {
        "pair" => {
            let key = node_text(source, entry.child_by_field_name("key")?);
            (key.trim_matches(['"', '\'']) == "path")
                .then(|| entry.child_by_field_name("value"))
                .flatten()
        }
        "shorthand_property_identifier" => (node_text(source, *entry) == "path").then_some(*entry),
        _ => None,
    });
    // A spread can hold the path, so it is shown instead of an empty path.
    written.or_else(|| {
        entries
            .into_iter()
            .find(|entry| entry.kind() == "spread_element")
    })
}

fn listed_paths(source: &[u8], argument: Option<Node<'_>>) -> Vec<String> {
    match argument {
        None => vec![String::new()],
        Some(list) if list.kind() == "array" => list
            .named_children(&mut list.walk())
            .filter(|child| child.kind() != "comment")
            .take(MAX_PATH_COMBINATIONS)
            .map(|path| path_segment(source, path))
            .collect(),
        Some(path) => vec![path_segment(source, path)],
    }
}

fn path_segment(source: &[u8], path: Node<'_>) -> String {
    let text = node_text(source, path);
    let is_plain_string = match path.kind() {
        "string" => true,
        "template_string" => !children(path)
            .iter()
            .any(|child| child.kind() == "template_substitution"),
        _ => false,
    };
    if is_plain_string {
        const QUOTES: [char; 3] = ['"', '\'', '`'];
        let opened = text.strip_prefix(QUOTES).unwrap_or(&text);
        let content = opened.strip_suffix(QUOTES).unwrap_or(opened);
        return content.trim_matches('/').to_string();
    }
    // Route labels are single-line.
    text.split_whitespace().collect::<Vec<_>>().join(" ")
}

fn join_paths(prefix: &str, suffix: &str) -> String {
    let joined: String = [prefix, suffix]
        .into_iter()
        .filter(|segment| !segment.is_empty())
        .map(|segment| format!("/{segment}"))
        .collect();
    if joined.is_empty() {
        "/".to_string()
    } else {
        joined
    }
}

#[cfg(test)]
mod tests {
    use std::path::Path;

    use super::super::WebParser;

    /// `line METHOD path -> qualified handler` per route.
    fn routes(file: &str, source: &str) -> Vec<String> {
        let path = Path::new(file);
        let parsed = WebParser::for_path(path)
            .expect("web file")
            .parse_source(path, source.as_bytes());
        parsed
            .routes
            .iter()
            .map(|route| {
                let handler = parsed.symbols[route.handler]
                    .qualified_name
                    .as_deref()
                    .expect("qualified");
                format!(
                    "{} {} {} -> {handler}",
                    route.line, route.method, route.path
                )
            })
            .collect()
    }

    fn paths(controller: &str, method: &str) -> Vec<String> {
        let source = format!("{controller}\nclass C {{\n  {method}\n  run() {{}}\n}}\n");
        routes("api.ts", &source)
            .iter()
            .map(|route| {
                route
                    .strip_prefix("3 ")
                    .and_then(|route| route.strip_suffix(" -> api.C.run"))
                    .expect("route of run")
                    .to_string()
            })
            .collect()
    }

    #[test]
    fn every_verb_gives_a_route_at_its_decorator_line() {
        let source = r#"
@Controller("items")
export class ItemsController {
  constructor(private readonly items: ItemsService) {}
  @Get()
  findAll() { return this.items.findAll(); }
  @Post("bulk")
  @HttpCode(202)
  async create(@Body() body: Item) {}
  @Put(":id") replace() {}
  @Patch(":id")
  // Partial body.
  update() {}
  @Delete(":id") public remove() {}
  @Options() options() {}
  @Head() head() {}
  @UseGuards(AuthGuard)
  @All("*") any() {}
  @Header("x", "y") helper() {}
}
"#;
        assert_eq!(
            routes("items.ts", source),
            [
                "5 GET /items -> items.ItemsController.findAll",
                "7 POST /items/bulk -> items.ItemsController.create",
                "10 PUT /items/:id -> items.ItemsController.replace",
                "11 PATCH /items/:id -> items.ItemsController.update",
                "14 DELETE /items/:id -> items.ItemsController.remove",
                "15 OPTIONS /items -> items.ItemsController.options",
                "16 HEAD /items -> items.ItemsController.head",
                "18 ALL /items/* -> items.ItemsController.any",
            ]
        );
    }

    #[test]
    fn controller_and_method_paths_join_as_written() {
        let cases: &[(&str, &str, &[&str])] = &[
            ("@Controller()", "@Get()", &["GET /"]),
            ("@Controller('')", "@Get('/')", &["GET /"]),
            ("@Controller()", "@Get('health')", &["GET /health"]),
            ("@Controller('/a/')", "@Get('//b/c/')", &["GET /a/b/c"]),
            ("@Controller(`a`)", "@Get(/* all */ 'b')", &["GET /a/b"]),
            (
                "@Controller({ path: 'a', version: '1' })",
                "@Get('b')",
                &["GET /a/b"],
            ),
            (
                "@Controller({ 'path': ['a', 'b'] })",
                "@Get()",
                &["GET /a", "GET /b"],
            ),
            ("@Controller({ version: '1' })", "@Get('b')", &["GET /b"]),
            (
                "@Controller(['a', 'b'])",
                "@Get(['c', 'd'])",
                &["GET /a/c", "GET /a/d", "GET /b/c", "GET /b/d"],
            ),
            ("@Controller('a')", "@Get(['', '/'])", &["GET /a"]),
            (
                "@Controller(ROOT)",
                "@Get(['x', PATHS.list])",
                &["GET /ROOT/x", "GET /ROOT/PATHS.list"],
            ),
            (
                "@Controller({ path })",
                "@Get(`${ROOT}/x`)",
                &["GET /path/`${ROOT}/x`"],
            ),
            (
                "@Controller({ ...options })",
                "@Get('x')",
                &["GET /...options/x"],
            ),
            (
                "@Controller('a')",
                "@Get('b' +\n  SUFFIX)",
                &["GET /a/'b' + SUFFIX"],
            ),
        ];
        for (controller, method, expected) in cases {
            assert_eq!(
                paths(controller, method),
                *expected,
                "{controller} {method}"
            );
        }
    }

    #[test]
    fn two_route_decorators_on_one_method_give_two_routes() {
        let source = "@Controller('a')\nclass C {\n  @Get('x')\n  @Post('y')\n  run() {}\n}\n";
        let expected = ["3 GET /a/x -> api.C.run", "4 POST /a/y -> api.C.run"];
        assert_eq!(routes("api.ts", source), expected);
        assert_eq!(routes("api.js", source), expected);
    }

    #[test]
    fn a_method_keeps_the_first_thousand_path_combinations() {
        let list = |name: &str| {
            let paths: Vec<String> = (0..3000).map(|i| format!("'{name}{i}'")).collect();
            format!("[{}]", paths.join(","))
        };
        let expected: Vec<String> = (0..1000).map(|i| format!("GET /a0/b{i}")).collect();
        let controller = format!("@Controller({})", list("a"));
        let method = format!("@Get({}) @Post('late')", list("b"));
        assert_eq!(paths(&controller, &method), expected);

        let shared = paths(
            "@Controller('a')",
            &format!("@Post(['x', 'y']) @Get({})", list("b")),
        );
        assert_eq!(shared.len(), 1000);
        assert_eq!(shared[..3], ["POST /a/x", "POST /a/y", "GET /a/b0"]);
        assert_eq!(shared[999], "GET /a/b997");
    }

    #[test]
    fn the_controller_decorator_counts_in_every_class_position() {
        for class in [
            "@Controller('a') class C",
            "@Controller('a') export class C",
            "export @Controller('a') class C",
            "@Injectable() @Controller('a') export default class C",
            "@Controller('a') export abstract class C",
        ] {
            let source = format!("{class} {{ @Get('x') run() {{}} }}\n");
            assert_eq!(
                routes("api.ts", &source),
                ["1 GET /a/x -> api.C.run"],
                "{class}"
            );
        }
        assert_eq!(
            routes(
                "api.js",
                "@Controller('a')\nexport class C { @Get('x') run() {} }\n"
            ),
            ["2 GET /a/x -> api.C.run"]
        );
    }

    #[test]
    fn a_class_without_the_controller_decorator_gives_no_route() {
        let source = r#"
@Controller("a")
export class C {
  @Get("x") run() {
    return class { @Get("inner") inner() {} };
  }
}
@Injectable()
export class Client {
  @Get("stock") levels() {}
}
class Plain {
  @Post() send() {}
}
"#;
        assert_eq!(routes("api.ts", source), ["4 GET /a/x -> api.C.run"]);
    }

    #[test]
    fn a_file_cut_off_inside_a_path_does_not_stop_the_parse() {
        let source = "class C { @Get('é') @Post(`é`) run() {} }";
        let source = format!("@Controller('é')\n{source}\n");
        for (end, _) in source.char_indices() {
            for rest in ["", ")", ") run() {} }", "\n) run() {} }"] {
                let cut = format!("{}{rest}", &source[..end]);
                routes("api.ts", &cut);
                routes("api.js", &cut);
            }
        }
    }
}
