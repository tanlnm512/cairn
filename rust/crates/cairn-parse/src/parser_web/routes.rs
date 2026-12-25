//! NestJS routes read from controller and method decorators.

use std::collections::{HashMap, HashSet};

use tree_sitter::Node;

use super::node_text;
use crate::generic::children;
use crate::model::Route;

const ROUTE_DECORATORS: &[&str] = &[
    "Get", "Post", "Put", "Patch", "Delete", "Options", "Head", "All",
];

/// Path combinations one file may use. Repeated and too long paths count too, so the limit also
/// bounds the work.
const MAX_COMBINATIONS: usize = 1_000;
const MAX_PATH_CHARS: usize = 2_000;

/// A path as written, without its outer slashes; None when it is too long for a route.
type Segment = Option<String>;

/// Collects the routes of one file, whose methods must come in source order.
pub(super) struct RouteReader {
    remaining: usize,
    /// Controller paths by class node id; empty for a class without `@Controller`.
    controllers: HashMap<usize, Vec<Segment>>,
}

impl Default for RouteReader {
    fn default() -> Self {
        Self {
            remaining: MAX_COMBINATIONS,
            controllers: HashMap::new(),
        }
    }
}

impl RouteReader {
    /// Routes a class method handles; `handler` is its index in `ParsedFile.symbols`.
    pub(super) fn method_routes(
        &mut self,
        source: &[u8],
        method: Node<'_>,
        handler: usize,
    ) -> Vec<Route> {
        let mut routes = Vec::new();
        if self.remaining == 0 {
            return routes;
        }
        let mut verbs = method_decorators(method)
            .into_iter()
            .filter_map(|decorator| decorator_call(source, decorator))
            .filter(|call| ROUTE_DECORATORS.contains(&call.name.as_str()))
            .peekable();
        if verbs.peek().is_none() {
            return routes;
        }
        let Some(class) = class_of(method) else {
            return routes;
        };
        let prefixes = self
            .controllers
            .entry(class.id())
            .or_insert_with(|| controller_paths(source, class));
        if prefixes.is_empty() {
            return routes;
        }
        let mut seen = HashSet::new();
        for verb in verbs {
            let suffixes = listed_paths(source, verb.argument, self.remaining);
            let combinations = prefixes
                .iter()
                .flat_map(|prefix| suffixes.iter().map(move |suffix| (prefix, suffix)))
                .take(self.remaining);
            for (prefix, suffix) in combinations {
                self.remaining -= 1;
                let Some(path) = join_paths(prefix, suffix) else {
                    continue;
                };
                // `["", "/"]` names one route twice.
                if seen.insert((verb.line, verb.name.clone(), path.clone())) {
                    routes.push(Route {
                        method: verb.name.to_uppercase(),
                        path,
                        line: verb.line,
                        handler,
                    });
                }
            }
            if self.remaining == 0 {
                break;
            }
        }
        routes
    }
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

fn class_of(method: Node<'_>) -> Option<Node<'_>> {
    method
        .parent()
        .filter(|body| body.kind() == "class_body")?
        .parent()
}

fn class_decorators(class: Node<'_>) -> Vec<Node<'_>> {
    let mut decorators = own_decorators(class);
    if let Some(export) = class.parent().filter(|p| p.kind() == "export_statement") {
        decorators.extend(own_decorators(export));
    }
    decorators
}

fn controller_paths(source: &[u8], class: Node<'_>) -> Vec<Segment> {
    let controller = class_decorators(class)
        .into_iter()
        .filter_map(|decorator| decorator_call(source, decorator))
        .find(|call| call.name == "Controller");
    let Some(controller) = controller else {
        return Vec::new();
    };
    let paths = match controller.argument {
        Some(options) if options.kind() == "object" => path_option(source, options),
        argument => argument,
    };
    listed_paths(source, paths, MAX_COMBINATIONS)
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

fn listed_paths(source: &[u8], argument: Option<Node<'_>>, limit: usize) -> Vec<Segment> {
    match argument {
        None => vec![Some(String::new())],
        Some(list) if list.kind() == "array" => list
            .named_children(&mut list.walk())
            .filter(|child| child.kind() != "comment")
            .take(limit)
            .map(|path| path_segment(source, path))
            .collect(),
        Some(path) => vec![path_segment(source, path)],
    }
}

fn path_segment(source: &[u8], path: Node<'_>) -> Segment {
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
        let content = if content.contains(breaks_a_label) {
            on_one_line(content)
        } else {
            content.to_string()
        };
        return short_enough(content.trim_matches('/').to_string());
    }
    short_enough(on_one_line(&text))
}

/// Control characters and the Unicode line and paragraph separators.
fn breaks_a_label(c: char) -> bool {
    c.is_control() || matches!(c, '\u{2028}' | '\u{2029}')
}

fn on_one_line(text: &str) -> String {
    text.split(|c: char| c.is_whitespace() || breaks_a_label(c))
        .filter(|word| !word.is_empty())
        .collect::<Vec<_>>()
        .join(" ")
}

fn short_enough(path: String) -> Segment {
    (path.chars().count() <= MAX_PATH_CHARS).then_some(path)
}

fn join_paths(prefix: &Segment, suffix: &Segment) -> Segment {
    let joined: String = [prefix.as_ref()?, suffix.as_ref()?]
        .into_iter()
        .filter(|segment| !segment.is_empty())
        .map(|segment| format!("/{segment}"))
        .collect();
    if joined.is_empty() {
        Some("/".to_string())
    } else {
        short_enough(joined)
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
    fn a_path_with_line_breaks_or_control_characters_stays_on_one_line() {
        for (method, expected) in [
            ("@Get(`x\nSteps:\r\n  1. fake`)", "GET /a/x Steps: 1. fake"),
            ("@Get(`\n/x/\n`)", "GET /a/x"),
            ("@Get('x\\\ny')", "GET /a/x\\ y"),
            ("@Get('x\u{1b}[2J\u{0}\ty')", "GET /a/x [2J y"),
            ("@Get('x\u{2028}y\u{85}z')", "GET /a/x y z"),
            ("@Get(A +\n 'b\u{1b}[0m')", "GET /a/A + 'b [0m'"),
            ("@Get('two  spaces ')", "GET /a/two  spaces "),
        ] {
            assert_eq!(paths("@Controller('a')", method), [expected], "{method:?}");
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
    fn a_file_keeps_its_first_thousand_routes_in_source_order() {
        let methods = |name: &str, count: usize| -> String {
            (0..count)
                .map(|i| format!("  @Get('{name}{i}') {name}{i}() {{}}\n"))
                .collect()
        };
        let source = format!(
            "@Controller(['a', 'b', 'c'])\nclass C {{\n  \
             @Get() first() {{ return class {{ @Post() plain() {{}} }}; }}\n{}}}\n\
             @Controller('late')\nclass D {{\n{}}}\n",
            methods("x", 200),
            methods("y", 900),
        );
        let found = routes("api.ts", &source);
        assert_eq!(found.len(), 1000);
        assert_eq!(
            found[..2],
            ["3 GET /a -> api.C.first", "3 GET /b -> api.C.first"]
        );
        assert_eq!(found[602], "203 GET /c/x199 -> api.C.x199");
        assert_eq!(found[603], "207 GET /late/y0 -> api.D.y0");
        assert_eq!(found[999], "603 GET /late/y396 -> api.D.y396");
    }

    #[test]
    fn a_path_over_two_thousand_characters_gives_no_route_but_counts() {
        let of = |length: usize| "é".repeat(length);
        let whole = of(1999);
        let half = of(999);
        for (controller, method, given) in [
            (String::new(), whole.clone(), true),
            (String::new(), of(2000), false),
            (whole, String::new(), true),
            (of(2000), String::new(), false),
            (half.clone(), half.clone(), true),
            (half, of(1000), false),
        ] {
            let found = paths(
                &format!("@Controller('{controller}')"),
                &format!("@Get('{method}')"),
            );
            let lengths: Vec<usize> = found.iter().map(|r| r.chars().count() - 4).collect();
            let expected = 1 + controller.chars().count() + method.chars().count();
            let slash = usize::from(!controller.is_empty() && !method.is_empty());
            let expected = if given {
                vec![expected + slash]
            } else {
                vec![]
            };
            assert_eq!(lengths, expected);
        }

        let long = vec![format!("'{}'", of(2000)); 998].join(",");
        assert_eq!(
            paths(
                "@Controller('a')",
                &format!("@Get(['x', {long}, 'y', 'z'])")
            ),
            ["GET /a/x", "GET /a/y"]
        );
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
