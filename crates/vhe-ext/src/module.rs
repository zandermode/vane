//! Restricted ES-module bundling for `background.type: "module"` workers.
//!
//! `vhe-js` has no module loader, so a module service worker is flattened into
//! a classic script: every import is resolved recursively, evaluated once, and
//! rewritten into statements that share one global scope. `vhe-js` is not a
//! full ECMAScript engine, so this is a **restricted subset** rather than full
//! ESM semantics.
//!
//! Supported:
//!
//! ```text
//! import "./side-effect.js";
//! import { a, b as c } from "./dep.js";
//! import defaultName, { a } from "./dep.js";
//! import * as ns from "./dep.js";
//! import defaultName, * as ns from "./dep.js";
//! import { helper } from "bare-package";
//! await import("./lazy.js")        // literal specifier only
//! export default expression;
//! export function|async function|class|const|let|var ...
//! export const { a, b: c } = ...   // destructuring bindings
//! export { a, b as c };
//! export { a as b } from "./dep.js";
//! export * from "./dep.js";
//! ```
//!
//! - Relative specifiers are resolved against the importing file; bare
//!   specifiers are resolved from `node_modules/` using `package.json`
//!   `module`/`main` and an `index.js` fallback.
//! - Named and default imports are rewritten to the exporting module's binding,
//!   so they stay live when that binding is a mutable `let`/`var`.
//! - Namespace objects (`import * as`, `import()`) are plain objects built from
//!   the dependency's exports; their properties are snapshots, not live views.
//! - Import cycles are bundled once per module; the recursive edge is deferred
//!   instead of failing, so evaluation order follows a depth-first post-order.
//! - `import`/`export` statements whose brackets span lines are joined before
//!   parsing, and `${...}` expressions inside template literals are rewritten.
//!
//! Remaining differences from full ESM: no live namespace views, and rewriting
//! is token based without scope analysis, so imported names must not be shadowed
//! by parameters or locals. Identifiers inside regular-expression literals are
//! not rewritten, and top-level declarations from different modules still share
//! one flat scope.

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

/// Maximum relative-import depth.
const MAX_DEPTH: usize = 16;
/// Maximum number of modules in one worker bundle.
const MAX_MODULES: usize = 256;
/// Maximum combined source bytes for one worker bundle.
const MAX_BYTES: usize = 4 * 1024 * 1024;

/// Bundles `entry` (relative to `root`) and all its imports into one
/// classic-script source string, dependencies first.
pub fn bundle(root: &Path, entry: &str) -> Result<String, String> {
    validate_relative(entry)?;
    let mut state = BundleState {
        root,
        remaining: MAX_BYTES,
        modules: 0,
        visiting: Vec::new(),
        emitted: Vec::new(),
        output: Vec::new(),
        exports: BTreeMap::new(),
    };
    state.visit(entry, 0)?;
    Ok(state.output.join("\n"))
}

/// Exports discovered for one module, keyed by the name importers use.
#[derive(Clone, Debug, Default)]
struct Exports {
    /// Exported name -> global symbol that holds the value.
    named: BTreeMap<String, String>,
    /// Symbol holding `export default`, when present.
    default: Option<String>,
}

impl Exports {
    /// Returns the symbol backing an exported name, if known.
    fn symbol(&self, name: &str) -> Option<String> {
        if name == "default" {
            self.default.clone()
        } else {
            self.named.get(name).cloned()
        }
    }
}

enum ReExportKind {
    /// `export { imported as exported } from "..."`.
    Named(Vec<(String, String)>),
    /// `export * from "..."`.
    All,
}

struct ReExport {
    resolved: String,
    kind: ReExportKind,
}

struct BundleState<'a> {
    root: &'a Path,
    remaining: usize,
    modules: usize,
    visiting: Vec<String>,
    emitted: Vec<String>,
    output: Vec<String>,
    exports: BTreeMap<String, Exports>,
}

impl BundleState<'_> {
    fn visit(&mut self, path: &str, depth: usize) -> Result<(), String> {
        if depth > MAX_DEPTH {
            return Err(format!("module import depth exceeds {MAX_DEPTH}"));
        }
        if self.emitted.iter().any(|done| done == path) {
            return Ok(());
        }
        // A cycle edge is deferred instead of rejected: the module is already
        // being visited further up the stack and will be emitted by that call.
        if self.visiting.iter().any(|active| active == path) {
            return Ok(());
        }
        let source = read_module(self.root, path)?;
        if source.len() > self.remaining {
            return Err(format!("module bundle exceeds {MAX_BYTES} bytes at {path}"));
        }
        self.remaining -= source.len();
        if self.modules >= MAX_MODULES {
            return Err(format!("module bundle exceeds {MAX_MODULES} modules"));
        }
        self.modules += 1;
        let source = join_module_statements(&source);

        let imports = parse_imports(self.root, path, &source)?;
        let (mut exports, re_exports) = scan_exports(self.root, path, &source)?;

        self.visiting.push(path.to_owned());
        // Record local exports before recursing so a partner in an import cycle
        // can already build its namespace object.
        self.exports.insert(path.to_owned(), exports.clone());

        for (_, import) in &imports.static_imports {
            self.visit(&import.resolved, depth + 1)?;
        }
        for dependency in &imports.dynamic {
            self.visit(dependency, depth + 1)?;
        }
        for re_export in &re_exports {
            self.visit(&re_export.resolved, depth + 1)?;
        }

        self.visiting.pop();

        for re_export in &re_exports {
            let dependency = self
                .exports
                .get(&re_export.resolved)
                .cloned()
                .unwrap_or_default();
            match &re_export.kind {
                ReExportKind::All => {
                    for (name, symbol) in dependency.named {
                        exports.named.entry(name).or_insert(symbol);
                    }
                }
                ReExportKind::Named(pairs) => {
                    for (imported, exported) in pairs {
                        if let Some(symbol) = dependency.symbol(imported) {
                            if exported == "default" {
                                exports.default = Some(symbol);
                            } else {
                                exports.named.insert(exported.clone(), symbol);
                            }
                        }
                    }
                }
            }
        }
        self.exports.insert(path.to_owned(), exports);

        let transformed = self.transform(path, &source, &imports)?;
        self.output.push(transformed);
        self.emitted.push(path.to_owned());
        Ok(())
    }

    /// Rewrites one module's source into classic-script statements.
    fn transform(&self, path: &str, source: &str, imports: &Imports) -> Result<String, String> {
        let mut renames: BTreeMap<String, String> = BTreeMap::new();
        for (_, import) in &imports.static_imports {
            let exports = self.exports.get(&import.resolved);
            for (imported, local) in &import.named {
                let symbol = exports
                    .and_then(|exports| exports.symbol(imported))
                    .unwrap_or_else(|| imported.clone());
                if local != &symbol {
                    renames.insert(local.clone(), symbol);
                }
            }
            if let Some(local) = &import.default {
                let symbol = exports
                    .and_then(|exports| exports.default.clone())
                    .unwrap_or_else(|| default_symbol(&import.resolved));
                if local != &symbol {
                    renames.insert(local.clone(), symbol);
                }
            }
        }

        let mut output = String::with_capacity(source.len());
        let mut next_import = 0;
        for (index, line) in source.lines().enumerate() {
            if next_import < imports.static_imports.len()
                && imports.static_imports[next_import].0 == index
            {
                let import = &imports.static_imports[next_import].1;
                if let Some(namespace) = &import.namespace {
                    output.push_str(&format!(
                        "const {namespace} = {};\n",
                        self.namespace_object(&import.resolved)
                    ));
                }
                next_import += 1;
                continue;
            }
            let trimmed = line.trim();
            if let Some(rest) = trimmed.strip_prefix("export default") {
                if rest.starts_with(|character: char| character.is_whitespace()) {
                    let value = rest.trim();
                    if value.is_empty() {
                        return Err(format!(
                            "{path}:{}: export default needs a value",
                            index + 1
                        ));
                    }
                    let rewritten = self.rewrite_line(path, value, &renames)?;
                    output.push_str(&format!("const {} = {rewritten}\n", default_symbol(path)));
                    continue;
                }
            }
            if let Some(rest) = strip_export(line) {
                let head = rest.trim_start();
                // Local export lists and re-exports only affect the export table.
                if head.starts_with('{') || head.starts_with('*') {
                    continue;
                }
                let rewritten = self.rewrite_line(path, rest, &renames)?;
                output.push_str(&rewritten);
                output.push('\n');
                continue;
            }
            let rewritten = self.rewrite_line(path, line, &renames)?;
            output.push_str(&rewritten);
            output.push('\n');
        }
        Ok(output)
    }

    /// Builds the object literal that stands in for a module namespace.
    fn namespace_object(&self, resolved: &str) -> String {
        let mut parts = Vec::new();
        if let Some(exports) = self.exports.get(resolved) {
            for (name, symbol) in &exports.named {
                parts.push(format!("{name}: {symbol}"));
            }
            if let Some(default) = &exports.default {
                parts.push(format!("default: {default}"));
            }
        }
        format!("{{ {} }}", parts.join(", "))
    }

    /// Rewrites dynamic imports and imported identifiers on one line.
    fn rewrite_line(
        &self,
        path: &str,
        line: &str,
        renames: &BTreeMap<String, String>,
    ) -> Result<String, String> {
        if renames.is_empty() && !line.contains("import") {
            return Ok(line.to_owned());
        }
        let calls = scan_dynamic_calls(line)?;
        let bytes = line.as_bytes();
        let mut output = String::with_capacity(line.len());
        let mut index = 0;
        let mut call_index = 0;
        let mut stack: Vec<u8> = Vec::new();
        let mut previous: Option<u8> = None;
        while index < bytes.len() {
            if call_index < calls.len() && calls[call_index].start == index {
                let call = &calls[call_index];
                let resolved = resolve_specifier(self.root, path, &call.specifier)?;
                output.push_str(&format!(
                    "Promise(function (resolve) {{ resolve({}); }})",
                    self.namespace_object(&resolved)
                ));
                index = call.end;
                call_index += 1;
                previous = Some(b')');
                continue;
            }
            let byte = bytes[index];
            if byte >= 0x80 {
                let character = line[index..]
                    .chars()
                    .next()
                    .expect("index is on a character boundary");
                output.push(character);
                index += character.len_utf8();
                previous = Some(b'a');
                continue;
            }
            if byte == b'/' && index + 1 < bytes.len() {
                if bytes[index + 1] == b'/' {
                    output.push_str(&line[index..]);
                    break;
                }
                if bytes[index + 1] == b'*' {
                    let end = block_comment_end(bytes, index);
                    output.push_str(&line[index..end]);
                    index = end;
                    continue;
                }
                if starts_regex(previous) {
                    let end = skip_regex(bytes, index);
                    output.push_str(&line[index..end]);
                    index = end;
                    previous = Some(b'0');
                    continue;
                }
            }
            if byte == b'"' || byte == b'\'' {
                let end = skip_string(bytes, index, byte);
                output.push_str(&line[index..end]);
                index = end;
                previous = Some(b'0');
                continue;
            }
            if byte == b'`' {
                let (rewritten, end) = self.rewrite_template(path, line, index, renames)?;
                output.push_str(&rewritten);
                index = end;
                previous = Some(b'0');
                continue;
            }
            if byte == b'{' || byte == b'[' || byte == b'(' {
                stack.push(byte);
                output.push(byte as char);
                index += 1;
                previous = Some(byte);
                continue;
            }
            if byte == b'}' || byte == b']' || byte == b')' {
                stack.pop();
                output.push(byte as char);
                index += 1;
                previous = Some(byte);
                continue;
            }
            if is_ident_start(byte) {
                let start = index;
                index += 1;
                while index < bytes.len() && is_ident_continue(bytes[index]) {
                    index += 1;
                }
                let token = &line[start..index];
                let next = next_significant(bytes, index);
                let property = previous == Some(b'.');
                let object_key = next == Some(b':') && matches!(previous, Some(b'{') | Some(b','));
                let shorthand =
                    matches!(next, Some(b',') | Some(b'}')) && stack.last() == Some(&b'{');
                match renames.get(token) {
                    Some(target) if !property && !object_key => {
                        if shorthand {
                            output.push_str(token);
                            output.push_str(": ");
                        }
                        output.push_str(target);
                    }
                    _ => output.push_str(token),
                }
                let keyword = matches!(
                    token,
                    "return"
                        | "typeof"
                        | "case"
                        | "in"
                        | "of"
                        | "delete"
                        | "void"
                        | "new"
                        | "do"
                        | "else"
                        | "yield"
                        | "await"
                        | "instanceof"
                        | "throw"
                );
                previous = Some(if keyword { b'=' } else { b'a' });
                continue;
            }
            output.push(byte as char);
            index += 1;
            if !byte.is_ascii_whitespace() {
                previous = Some(byte);
            }
        }
        Ok(output)
    }

    /// Rewrites a template literal, descending into `${...}` expressions so
    /// imported identifiers are renamed there too. The literal chunks are kept
    /// byte-for-byte.
    fn rewrite_template(
        &self,
        path: &str,
        line: &str,
        start: usize,
        renames: &BTreeMap<String, String>,
    ) -> Result<(String, usize), String> {
        let bytes = line.as_bytes();
        let mut index = start + 1;
        let mut output = String::from("`");
        while index < bytes.len() {
            match bytes[index] {
                b'\\' => {
                    let end = (index + 2).min(bytes.len());
                    output.push_str(&line[index..end]);
                    index = end;
                }
                b'`' => {
                    output.push('`');
                    return Ok((output, index + 1));
                }
                b'$' if index + 1 < bytes.len() && bytes[index + 1] == b'{' => {
                    let expr_start = index + 2;
                    let expr_end = template_expression_end(bytes, expr_start)
                        .ok_or_else(|| format!("{path}: unterminated template expression"))?;
                    let rewritten =
                        self.rewrite_line(path, &line[expr_start..expr_end], renames)?;
                    output.push_str("${");
                    output.push_str(&rewritten);
                    output.push('}');
                    index = expr_end + 1;
                }
                _ => {
                    let character = line[index..]
                        .chars()
                        .next()
                        .expect("index is on a character boundary");
                    output.push(character);
                    index += character.len_utf8();
                }
            }
        }
        Err(format!("{path}: unterminated template literal"))
    }
}

/// Returns the index of the `}` matching a template `${` expression.
fn template_expression_end(bytes: &[u8], start: usize) -> Option<usize> {
    let mut index = start;
    let mut depth = 1usize;
    while index < bytes.len() {
        match bytes[index] {
            b'\\' => index += 2,
            b'"' | b'\'' => index = skip_string(bytes, index, bytes[index]),
            b'`' => index = skip_nested_template(bytes, index)?,
            b'/' if index + 1 < bytes.len() && bytes[index + 1] == b'/' => {
                while index < bytes.len() && bytes[index] != b'\n' {
                    index += 1;
                }
            }
            b'/' if index + 1 < bytes.len() && bytes[index + 1] == b'*' => {
                index = block_comment_end(bytes, index);
            }
            b'{' => {
                depth += 1;
                index += 1;
            }
            b'}' => {
                depth -= 1;
                if depth == 0 {
                    return Some(index);
                }
                index += 1;
            }
            _ => index += 1,
        }
    }
    None
}

/// Skips a nested template literal, including any `${...}` expressions.
fn skip_nested_template(bytes: &[u8], start: usize) -> Option<usize> {
    let mut index = start + 1;
    while index < bytes.len() {
        match bytes[index] {
            b'\\' => index += 2,
            b'`' => return Some(index + 1),
            b'$' if index + 1 < bytes.len() && bytes[index + 1] == b'{' => {
                index = template_expression_end(bytes, index + 2)? + 1;
            }
            _ => index += 1,
        }
    }
    None
}

/// One static import statement, resolved relative to the package root.
#[derive(Clone)]
struct Import {
    resolved: String,
    /// `import { a, b as c }` bindings: (imported, local).
    named: Vec<(String, String)>,
    /// `import name from` binding.
    default: Option<String>,
    /// `import * as name from` binding.
    namespace: Option<String>,
}

/// Every dependency discovered in one module.
struct Imports {
    /// Static imports with their 1-based source line (0-based index).
    static_imports: Vec<(usize, Import)>,
    /// Resolved literal `import()` specifiers.
    dynamic: Vec<String>,
}

fn parse_imports(root: &Path, importer: &str, source: &str) -> Result<Imports, String> {
    let mut static_imports = Vec::new();
    let mut dynamic = Vec::new();
    for (index, line) in source.lines().enumerate() {
        let trimmed = line.trim();
        if is_import_statement(trimmed) {
            let parsed = parse_import(root, importer, trimmed)
                .map_err(|error| format!("{importer}:{}: {error}", index + 1))?;
            static_imports.push((index, parsed));
        }
        for call in scan_dynamic_calls(line)
            .map_err(|error| format!("{importer}:{}: {error}", index + 1))?
        {
            let resolved = resolve_specifier(root, importer, &call.specifier)
                .map_err(|error| format!("{importer}:{}: {error}", index + 1))?;
            if !dynamic.contains(&resolved) {
                dynamic.push(resolved);
            }
        }
    }
    Ok(Imports {
        static_imports,
        dynamic,
    })
}

/// True when `line` starts an `import` statement (not `import(`/identifier).
fn is_import_statement(line: &str) -> bool {
    match line.strip_prefix("import") {
        Some(rest) => match rest.chars().next() {
            Some(character) => character.is_whitespace(),
            None => false,
        },
        None => false,
    }
}

fn parse_import(root: &Path, importer: &str, line: &str) -> Result<Import, String> {
    let rest = line
        .strip_prefix("import")
        .expect("caller checked the prefix")
        .trim_start();
    let (clause, specifier) = if rest.starts_with('"') || rest.starts_with('\'') {
        let tail = rest.strip_suffix(';').unwrap_or(rest).trim();
        let specifier = quoted(tail)
            .ok_or_else(|| "side-effect imports must quote the module path".to_owned())?;
        ("", specifier)
    } else {
        split_from(rest)
            .ok_or_else(|| "import statements must use `from \"...\"` on one line".to_owned())?
    };
    let clause = clause.trim();

    let mut named = Vec::new();
    let mut default = None;
    let mut namespace = None;
    if !clause.is_empty() {
        if clause.starts_with('{') {
            // A binding list may contain commas; only split after its `}`.
            let close = clause
                .find('}')
                .ok_or_else(|| "import binding list must end with `}`".to_owned())?;
            named = parse_binding_list(&clause[1..close])?;
            let tail = clause[close + 1..].trim();
            if let Some(tail) = tail.strip_prefix(',') {
                namespace = Some(parse_namespace(tail.trim())?);
            } else if !tail.is_empty() {
                return Err(format!("unsupported import clause `{clause}`"));
            }
        } else if clause.starts_with('*') {
            namespace = Some(parse_namespace(clause)?);
        } else if is_identifier(clause) {
            default = Some(clause.to_owned());
        } else if let Some((head, tail)) = clause.split_once(',') {
            let head = head.trim();
            let tail = tail.trim();
            if !is_identifier(head) {
                return Err(format!("unsupported import clause `{clause}`"));
            }
            default = Some(head.to_owned());
            if tail.starts_with('{') {
                named = parse_brace_clause(tail)?;
            } else {
                namespace = Some(parse_namespace(tail)?);
            }
        } else {
            return Err(format!("unsupported import clause `{clause}`"));
        }
    }

    Ok(Import {
        resolved: resolve_specifier(root, importer, specifier)?,
        named,
        default,
        namespace,
    })
}

fn parse_namespace(clause: &str) -> Result<String, String> {
    let rest = clause
        .strip_prefix('*')
        .ok_or_else(|| "namespace imports use `* as name`".to_owned())?
        .trim_start();
    let name = rest
        .strip_prefix("as ")
        .ok_or_else(|| "namespace imports use `* as name`".to_owned())?
        .trim();
    if !is_identifier(name) {
        return Err(format!("invalid namespace binding `{name}`"));
    }
    Ok(name.to_owned())
}

fn parse_brace_clause(clause: &str) -> Result<Vec<(String, String)>, String> {
    if !clause.starts_with('{') || !clause.ends_with('}') {
        return Err("import binding list must end with `}`".to_owned());
    }
    parse_binding_list(&clause[1..clause.len() - 1])
}

fn parse_binding_list(inner: &str) -> Result<Vec<(String, String)>, String> {
    let mut bindings = Vec::new();
    for entry in split_top_level(inner, ',') {
        let entry = entry.trim();
        if entry.is_empty() {
            continue;
        }
        let (imported, exported) = match entry.split_once(" as ") {
            Some((imported, exported)) => (imported.trim(), exported.trim()),
            None => (entry, entry),
        };
        if !is_identifier(imported) || !is_identifier(exported) {
            return Err(format!("invalid binding `{entry}`"));
        }
        bindings.push((imported.to_owned(), exported.to_owned()));
    }
    Ok(bindings)
}

/// Splits `{a} from "./x.js";` into (`{a}`, `./x.js`).
fn split_from(rest: &str) -> Option<(&str, &str)> {
    let index = rest.find(" from ")?;
    let clause = &rest[..index];
    let tail = rest[index + " from ".len()..].trim();
    let tail = tail.strip_suffix(';').unwrap_or(tail).trim();
    Some((clause, quoted(tail)?))
}

/// Returns the contents of a single- or double-quoted string literal.
fn quoted(text: &str) -> Option<&str> {
    let bytes = text.as_bytes();
    if bytes.len() >= 2 {
        let first = bytes[0];
        let last = bytes[bytes.len() - 1];
        if (first == b'"' && last == b'"') || (first == b'\'' && last == b'\'') {
            return Some(&text[1..text.len() - 1]);
        }
    }
    None
}

/// Removes a leading `export` keyword, accepting `export{` as well.
fn strip_export(line: &str) -> Option<&str> {
    let trimmed = line.trim_start();
    let rest = trimmed.strip_prefix("export")?;
    match rest.chars().next() {
        Some(character) if character.is_whitespace() => Some(rest.trim_start()),
        Some('{') | Some('*') => Some(rest),
        _ => None,
    }
}

/// Scans every export statement so importers can bind to the right symbol.
fn scan_exports(root: &Path, path: &str, source: &str) -> Result<(Exports, Vec<ReExport>), String> {
    let mut exports = Exports::default();
    let mut re_exports = Vec::new();
    for (index, line) in source.lines().enumerate() {
        let trimmed = line.trim();
        let Some(rest) = trimmed.strip_prefix("export") else {
            continue;
        };
        match rest.chars().next() {
            Some(character)
                if character.is_whitespace() || character == '{' || character == '*' => {}
            _ => continue,
        }
        let context = |message: &str| format!("{path}:{}: {message}", index + 1);
        let rest = rest.trim_start();

        if let Some(after) = rest.strip_prefix("default") {
            if after.starts_with(|character: char| character.is_whitespace()) {
                if after.trim().is_empty() {
                    return Err(context("export default needs a value"));
                }
                exports.default = Some(default_symbol(path));
                continue;
            }
        }

        if let Some(after) = rest.strip_prefix('*') {
            let after = after.trim_start();
            let specifier = after
                .strip_prefix("from")
                .map(str::trim)
                .and_then(|tail| quoted(tail.trim_end_matches(';').trim()));
            let specifier = specifier.ok_or_else(|| context("`export *` needs `from \"...\"`"))?;
            let resolved =
                resolve_specifier(root, path, specifier).map_err(|error| context(&error))?;
            re_exports.push(ReExport {
                resolved,
                kind: ReExportKind::All,
            });
            continue;
        }

        if rest.starts_with('{') {
            let close = rest
                .find('}')
                .ok_or_else(|| context("export list must end with `}`"))?;
            let pairs = parse_binding_list(&rest[1..close]).map_err(|error| context(&error))?;
            let tail = rest[close + 1..].trim().trim_end_matches(';').trim();
            if tail.is_empty() {
                for (imported, exported) in pairs {
                    exports.named.insert(exported, imported);
                }
            } else {
                let specifier = tail.strip_prefix("from").map(str::trim).and_then(quoted);
                let specifier =
                    specifier.ok_or_else(|| context("re-exports need `from \"...\"`"))?;
                let resolved =
                    resolve_specifier(root, path, specifier).map_err(|error| context(&error))?;
                re_exports.push(ReExport {
                    resolved,
                    kind: ReExportKind::Named(pairs),
                });
            }
            continue;
        }

        let declaration = rest.strip_prefix("async ").unwrap_or(rest);
        if let Some(after) = declaration.strip_prefix("function ") {
            let name = identifier_prefix(after);
            if name.is_empty() {
                return Err(context("exported function needs a name"));
            }
            exports.named.insert(name.clone(), name);
            continue;
        }
        if let Some(after) = declaration.strip_prefix("class ") {
            let name = identifier_prefix(after);
            if name.is_empty() {
                return Err(context("exported class needs a name"));
            }
            exports.named.insert(name.clone(), name);
            continue;
        }
        let mut matched = false;
        for keyword in ["const ", "let ", "var "] {
            if let Some(after) = rest.strip_prefix(keyword) {
                for name in parse_declarators(after).map_err(|error| context(&error))? {
                    exports.named.insert(name.clone(), name);
                }
                matched = true;
                break;
            }
        }
        if matched {
            continue;
        }
        return Err(context(&format!(
            "unsupported export statement `{trimmed}`"
        )));
    }
    Ok((exports, re_exports))
}

fn parse_declarators(rest: &str) -> Result<Vec<String>, String> {
    let rest = rest.trim().trim_end_matches(';');
    let mut names = Vec::new();
    for part in split_top_level(rest, ',') {
        let part = part.trim();
        if part.is_empty() {
            continue;
        }
        let binding = before_top_level(part, '=').trim();
        if binding.starts_with('{') || binding.starts_with('[') {
            names.extend(parse_binding_pattern(binding)?);
            continue;
        }
        let name = identifier_prefix(binding);
        if name.is_empty() {
            return Err(format!("malformed export declaration `{part}`"));
        }
        names.push(name);
    }
    Ok(names)
}

/// Returns the identifier names introduced by a destructuring binding pattern.
///
/// Only the binding side is inspected; property keys in object patterns and
/// computed keys are ignored, defaults are skipped, and nested patterns are
/// visited recursively.
fn parse_binding_pattern(pattern: &str) -> Result<Vec<String>, String> {
    let pattern = pattern.trim();
    let elements = if pattern.starts_with('{') {
        let close = match_brace(pattern, '{', '}')?;
        &pattern[1..close - 1]
    } else if pattern.starts_with('[') {
        let close = match_brace(pattern, '[', ']')?;
        &pattern[1..close - 1]
    } else {
        let name = identifier_prefix(before_top_level(pattern, '='));
        if name.is_empty() {
            return Err(format!("malformed binding pattern `{pattern}`"));
        }
        return Ok(vec![name]);
    };
    let object = pattern.starts_with('{');
    let mut names = Vec::new();
    for element in split_top_level(elements, ',') {
        let element = element.trim();
        if element.is_empty() {
            // Array holes are allowed; empty object entries are not meaningful.
            continue;
        }
        if let Some(rest) = element.strip_prefix("...") {
            names.extend(parse_binding_pattern(rest)?);
            continue;
        }
        if object {
            if let Some((key, value)) = split_once_top_level(element, ':') {
                let key = key.trim();
                let value = value.trim();
                if key.starts_with('[') {
                    // Computed key: only the binding on the right side counts.
                    names.extend(parse_binding_pattern(before_top_level(value, '='))?);
                } else if value.starts_with('{') || value.starts_with('[') {
                    names.extend(parse_binding_pattern(before_top_level(value, '='))?);
                } else {
                    let name = identifier_prefix(before_top_level(value, '='));
                    if name.is_empty() {
                        return Err(format!("malformed binding pattern `{element}`"));
                    }
                    names.push(name);
                }
            } else {
                let name = identifier_prefix(before_top_level(element, '='));
                if name.is_empty() {
                    return Err(format!("malformed binding pattern `{element}`"));
                }
                names.push(name);
            }
        } else {
            names.extend(parse_binding_pattern(before_top_level(element, '='))?);
        }
    }
    Ok(names)
}

/// Returns the offset of the opening bracket's matching close, relative to the
/// start of `text` (which must begin with `open`).
fn match_brace(text: &str, open: char, close: char) -> Result<usize, String> {
    let mut depth = 0i32;
    let mut quote: Option<char> = None;
    let mut escaped = false;
    for (index, character) in text.char_indices() {
        if let Some(active) = quote {
            if escaped {
                escaped = false;
            } else if character == '\\' {
                escaped = true;
            } else if character == active {
                quote = None;
            }
            continue;
        }
        match character {
            '"' | '\'' | '`' => quote = Some(character),
            _ if character == open => depth += 1,
            _ if character == close => {
                depth -= 1;
                if depth == 0 {
                    return Ok(index + character.len_utf8());
                }
            }
            _ => {}
        }
    }
    Err(format!("unbalanced binding pattern `{text}`"))
}

/// Returns the part of `text` before the first top-level `separator`.
fn before_top_level(text: &str, separator: char) -> &str {
    split_once_top_level(text, separator)
        .map(|(head, _)| head)
        .unwrap_or(text)
}

/// Splits at the first top-level `separator`, ignoring brackets and strings.
fn split_once_top_level(text: &str, separator: char) -> Option<(&str, &str)> {
    let mut depth = 0i32;
    let mut quote: Option<char> = None;
    let mut escaped = false;
    for (index, character) in text.char_indices() {
        if let Some(active) = quote {
            if escaped {
                escaped = false;
            } else if character == '\\' {
                escaped = true;
            } else if character == active {
                quote = None;
            }
            continue;
        }
        match character {
            '"' | '\'' | '`' => quote = Some(character),
            '(' | '[' | '{' => depth += 1,
            ')' | ']' | '}' => depth -= 1,
            _ if character == separator && depth == 0 => {
                return Some((&text[..index], &text[index + character.len_utf8()..]));
            }
            _ => {}
        }
    }
    None
}

fn identifier_prefix(text: &str) -> String {
    let candidate: String = text
        .trim_start()
        .chars()
        .take_while(|character| {
            character.is_ascii_alphanumeric() || *character == '_' || *character == '$'
        })
        .collect();
    if is_identifier(&candidate) {
        candidate
    } else {
        String::new()
    }
}

/// Splits on `separator` at bracket depth zero, ignoring string literals.
fn split_top_level(text: &str, separator: char) -> Vec<&str> {
    let mut parts = Vec::new();
    let mut start = 0;
    let mut depth = 0i32;
    let mut quote: Option<char> = None;
    let mut escaped = false;
    for (index, character) in text.char_indices() {
        if let Some(active) = quote {
            if escaped {
                escaped = false;
            } else if character == '\\' {
                escaped = true;
            } else if character == active {
                quote = None;
            }
            continue;
        }
        match character {
            '"' | '\'' | '`' => quote = Some(character),
            '(' | '[' | '{' => depth += 1,
            ')' | ']' | '}' => depth -= 1,
            _ if character == separator && depth == 0 => {
                parts.push(&text[start..index]);
                start = index + character.len_utf8();
            }
            _ => {}
        }
    }
    parts.push(&text[start..]);
    parts
}

struct DynamicCall {
    start: usize,
    end: usize,
    specifier: String,
}

/// Finds literal `import("...")` expressions on one line.
fn scan_dynamic_calls(line: &str) -> Result<Vec<DynamicCall>, String> {
    let bytes = line.as_bytes();
    let mut calls = Vec::new();
    let mut index = 0;
    let mut previous: Option<u8> = None;
    while index < bytes.len() {
        let byte = bytes[index];
        if byte == b'/' && index + 1 < bytes.len() {
            if bytes[index + 1] == b'/' {
                break;
            }
            if bytes[index + 1] == b'*' {
                index = block_comment_end(bytes, index);
                continue;
            }
            if starts_regex(previous) {
                index = skip_regex(bytes, index);
                previous = Some(b'0');
                continue;
            }
            index += 1;
            previous = Some(b'/');
            continue;
        }
        if byte == b'"' || byte == b'\'' {
            index = skip_string(bytes, index, byte);
            previous = Some(b'0');
            continue;
        }
        if byte == b'`' {
            index = skip_template(bytes, index);
            previous = Some(b'0');
            continue;
        }
        if is_ident_start(byte) {
            let start = index;
            index += 1;
            while index < bytes.len() && is_ident_continue(bytes[index]) {
                index += 1;
            }
            let token = &line[start..index];
            if token == "import" && previous != Some(b'.') {
                if let Some(call) = parse_dynamic_at(line, start, index)? {
                    index = call.end;
                    calls.push(call);
                    previous = Some(b')');
                    continue;
                }
            }
            let keyword = matches!(
                token,
                "return"
                    | "typeof"
                    | "case"
                    | "in"
                    | "of"
                    | "delete"
                    | "void"
                    | "new"
                    | "do"
                    | "else"
                    | "yield"
                    | "await"
                    | "instanceof"
                    | "throw"
            );
            previous = Some(if keyword { b'=' } else { b'a' });
            continue;
        }
        if !byte.is_ascii_whitespace() {
            previous = Some(byte);
        }
        index += 1;
    }
    Ok(calls)
}

fn parse_dynamic_at(
    line: &str,
    start: usize,
    mut index: usize,
) -> Result<Option<DynamicCall>, String> {
    let bytes = line.as_bytes();
    index = skip_ascii_space(bytes, index);
    if index >= bytes.len() || bytes[index] != b'(' {
        return Ok(None);
    }
    index += 1;
    index = skip_ascii_space(bytes, index);
    if index >= bytes.len() || (bytes[index] != b'"' && bytes[index] != b'\'') {
        return Err("dynamic import() needs a string literal argument".to_owned());
    }
    let quote = bytes[index];
    let specifier_start = index + 1;
    index += 1;
    while index < bytes.len() && bytes[index] != quote {
        if bytes[index] == b'\\' {
            return Err("dynamic import specifiers cannot contain escapes".to_owned());
        }
        index += 1;
    }
    if index >= bytes.len() {
        return Err("unterminated dynamic import specifier".to_owned());
    }
    let specifier = line[specifier_start..index].to_owned();
    index += 1;
    index = skip_ascii_space(bytes, index);
    if index >= bytes.len() || bytes[index] != b')' {
        return Err("dynamic import() takes exactly one string literal".to_owned());
    }
    Ok(Some(DynamicCall {
        start,
        end: index + 1,
        specifier,
    }))
}

fn skip_ascii_space(bytes: &[u8], mut index: usize) -> usize {
    while index < bytes.len() && bytes[index].is_ascii_whitespace() {
        index += 1;
    }
    index
}

fn next_significant(bytes: &[u8], mut index: usize) -> Option<u8> {
    while index < bytes.len() {
        if !bytes[index].is_ascii_whitespace() {
            return Some(bytes[index]);
        }
        index += 1;
    }
    None
}

fn skip_string(bytes: &[u8], start: usize, quote: u8) -> usize {
    let mut index = start + 1;
    while index < bytes.len() {
        match bytes[index] {
            b'\\' => index += 2,
            byte if byte == quote => return index + 1,
            _ => index += 1,
        }
    }
    bytes.len()
}

fn skip_template(bytes: &[u8], start: usize) -> usize {
    let mut index = start + 1;
    while index < bytes.len() {
        match bytes[index] {
            b'\\' => index += 2,
            b'`' => return index + 1,
            _ => index += 1,
        }
    }
    bytes.len()
}

fn block_comment_end(bytes: &[u8], start: usize) -> usize {
    let mut index = start + 2;
    while index + 1 < bytes.len() {
        if bytes[index] == b'*' && bytes[index + 1] == b'/' {
            return index + 2;
        }
        index += 1;
    }
    bytes.len()
}

fn skip_regex(bytes: &[u8], start: usize) -> usize {
    let mut index = start + 1;
    let mut in_class = false;
    while index < bytes.len() {
        match bytes[index] {
            b'\\' => index += 2,
            b'[' => {
                in_class = true;
                index += 1;
            }
            b']' => {
                in_class = false;
                index += 1;
            }
            b'/' if !in_class => {
                index += 1;
                while index < bytes.len() && bytes[index].is_ascii_alphabetic() {
                    index += 1;
                }
                return index;
            }
            _ => index += 1,
        }
    }
    bytes.len()
}

/// Approximates whether `/` starts a regular expression instead of division.
fn starts_regex(previous: Option<u8>) -> bool {
    match previous {
        None => true,
        Some(byte) => matches!(
            byte,
            b'(' | b','
                | b'='
                | b':'
                | b';'
                | b'!'
                | b'&'
                | b'|'
                | b'?'
                | b'{'
                | b'}'
                | b'['
                | b'+'
                | b'-'
                | b'*'
                | b'%'
                | b'<'
                | b'>'
                | b'~'
                | b'^'
        ),
    }
}

fn is_ident_start(byte: u8) -> bool {
    byte.is_ascii_alphabetic() || byte == b'_' || byte == b'$'
}

fn is_ident_continue(byte: u8) -> bool {
    byte.is_ascii_alphanumeric() || byte == b'_' || byte == b'$'
}

/// Resolves a relative or bare specifier against the package root.
fn resolve_specifier(root: &Path, importer: &str, specifier: &str) -> Result<String, String> {
    if specifier.is_empty()
        || specifier.contains('\\')
        || specifier.contains(':')
        || specifier.starts_with('/')
    {
        return Err(format!("unsupported import specifier `{specifier}`"));
    }
    if specifier.starts_with("./") || specifier.starts_with("../") {
        return resolve_relative(importer, specifier);
    }
    if specifier.starts_with('.') {
        return Err(format!(
            "unsupported import specifier `{specifier}` (use ./ or ../)"
        ));
    }
    resolve_bare(root, specifier)
}

fn resolve_relative(importer: &str, specifier: &str) -> Result<String, String> {
    let mut segments: Vec<&str> = importer.split('/').collect();
    segments.pop();
    for part in specifier.split('/') {
        match part {
            "" => return Err(format!("invalid import specifier `{specifier}`")),
            "." => {}
            ".." => {
                if segments.pop().is_none() {
                    return Err(format!("import `{specifier}` escapes the package root"));
                }
            }
            other => segments.push(other),
        }
    }
    if segments.is_empty() {
        return Err(format!("invalid import specifier `{specifier}`"));
    }
    Ok(segments.join("/"))
}

/// Resolves a bare specifier from the package's `node_modules` directory.
fn resolve_bare(root: &Path, specifier: &str) -> Result<String, String> {
    if specifier
        .split('/')
        .any(|segment| segment.is_empty() || segment == "." || segment == "..")
    {
        return Err(format!("unsafe bare import `{specifier}`"));
    }
    let base = format!("node_modules/{specifier}");
    resolve_target(root, &base)?
        .ok_or_else(|| format!("cannot resolve bare import `{specifier}` from node_modules"))
}

fn resolve_target(root: &Path, base: &str) -> Result<Option<String>, String> {
    if is_file(root, base) {
        return Ok(Some(base.to_owned()));
    }
    let with_extension = format!("{base}.js");
    if is_file(root, &with_extension) {
        return Ok(Some(with_extension));
    }
    if !is_dir(root, base) {
        return Ok(None);
    }
    let manifest = format!("{base}/package.json");
    if is_file(root, &manifest) {
        let text = read_module(root, &manifest)?;
        let value = crate::json::parse(&text).map_err(|error| format!("{manifest}: {error}"))?;
        for key in ["module", "main"] {
            let Some(entry) = value.get(key).and_then(|entry| entry.as_str()) else {
                continue;
            };
            let entry = entry.trim();
            let entry = entry.strip_prefix("./").unwrap_or(entry);
            if !is_safe_package_path(entry) {
                continue;
            }
            if let Some(found) = resolve_target(root, &format!("{base}/{entry}"))? {
                return Ok(Some(found));
            }
        }
    }
    let index = format!("{base}/index.js");
    if is_file(root, &index) {
        return Ok(Some(index));
    }
    Ok(None)
}

fn is_safe_package_path(entry: &str) -> bool {
    !entry.is_empty()
        && entry != "."
        && entry != ".."
        && !entry.starts_with('/')
        && !entry.contains('\\')
        && !entry.contains(':')
        && !entry
            .split('/')
            .any(|segment| segment.is_empty() || segment == "." || segment == "..")
}

/// Validates a manifest-provided relative file path.
fn validate_relative(path: &str) -> Result<(), String> {
    if path.is_empty()
        || path.starts_with('/')
        || path.contains('\\')
        || path.contains(':')
        || path
            .split('/')
            .any(|segment| segment.is_empty() || segment == "." || segment == "..")
    {
        return Err(format!("unsafe module path: {path}"));
    }
    Ok(())
}

fn package_path(root: &Path, relative: &str) -> PathBuf {
    let mut path = root.to_path_buf();
    for segment in relative.split('/') {
        path.push(segment);
    }
    path
}

fn is_file(root: &Path, relative: &str) -> bool {
    package_path(root, relative).is_file()
}

fn is_dir(root: &Path, relative: &str) -> bool {
    package_path(root, relative).is_dir()
}

fn read_module(root: &Path, relative: &str) -> Result<String, String> {
    validate_relative(relative)?;
    let bytes = std::fs::read(package_path(root, relative))
        .map_err(|error| format!("failed to read {relative}: {error}"))?;
    String::from_utf8(bytes).map_err(|_| format!("{relative} is not valid UTF-8"))
}

/// Joins the continuation lines of multi-line `import`/`export` statements so
/// the line-oriented parser sees one statement. Ordinary code lines are copied
/// unchanged.
fn join_module_statements(source: &str) -> String {
    let mut output = String::with_capacity(source.len());
    // `(buffer, is_export_default)` for the statement being accumulated.
    let mut pending: Option<(String, bool)> = None;
    let mut depth = 0i32;
    for line in source.lines() {
        if let Some((buffer, export_default)) = pending.as_mut() {
            if !buffer.is_empty() {
                buffer.push(' ');
            }
            buffer.push_str(line.trim());
            depth += bracket_delta(line);
            if depth <= 0 {
                depth = 0;
                let complete = if *export_default {
                    export_default_complete(buffer)
                } else {
                    module_statement_complete(buffer)
                };
                if complete {
                    output.push_str(buffer);
                    output.push('\n');
                    pending = None;
                }
            }
            continue;
        }
        let trimmed = line.trim();
        let opening = bracket_delta(line);
        let export_default = trimmed.starts_with("export default")
            && !export_default_complete(trimmed)
            && !(opening == 0 && trimmed.ends_with('}'));
        if export_default || (opening > 0 && starts_module_statement(trimmed)) {
            pending = Some((trimmed.to_owned(), export_default));
            depth = opening;
        } else {
            output.push_str(line);
            output.push('\n');
        }
    }
    if let Some((buffer, _)) = pending {
        output.push_str(&buffer);
        output.push('\n');
    }
    output
}

/// A multi-line `export default` value is complete at a semicolon, or at a
/// closed brace for a function/class/object declaration.
fn export_default_complete(statement: &str) -> bool {
    let statement = statement.trim();
    statement.ends_with(';') || (bracket_delta(statement) == 0 && statement.ends_with('}'))
}

fn starts_module_statement(line: &str) -> bool {
    let Some(rest) = line
        .strip_prefix("import")
        .or_else(|| line.strip_prefix("export"))
    else {
        return false;
    };
    matches!(
        rest.chars().next(),
        Some(character) if character.is_whitespace() || character == '{' || character == '*'
    )
}

fn module_statement_complete(statement: &str) -> bool {
    let statement = statement.trim();
    if statement.starts_with("export") {
        return true;
    }
    // Static imports are complete once a `from` clause or a side-effect
    // specifier is present.
    statement.contains(" from ") || statement.contains(" from\"") || {
        let rest = statement.trim_start_matches("import").trim();
        rest.starts_with('"') || rest.starts_with('\'')
    }
}

/// Net bracket depth change on one line, ignoring strings and comments.
fn bracket_delta(line: &str) -> i32 {
    let bytes = line.as_bytes();
    let mut index = 0;
    let mut depth = 0i32;
    let mut quote: Option<u8> = None;
    while index < bytes.len() {
        if let Some(active) = quote {
            if bytes[index] == b'\\' {
                index += 2;
                continue;
            }
            if bytes[index] == active {
                quote = None;
            }
            index += 1;
            continue;
        }
        match bytes[index] {
            b'"' | b'\'' | b'`' => quote = Some(bytes[index]),
            b'/' if index + 1 < bytes.len() && bytes[index + 1] == b'/' => break,
            b'/' if index + 1 < bytes.len() && bytes[index + 1] == b'*' => {
                index = block_comment_end(bytes, index);
                continue;
            }
            b'{' | b'[' | b'(' => depth += 1,
            b'}' | b']' | b')' => depth -= 1,
            _ => {}
        }
        index += 1;
    }
    depth
}

/// Stable symbol name holding a module's `export default` value.
fn default_symbol(path: &str) -> String {
    let mut symbol = String::from("__vhe_default_");
    for character in path.chars() {
        if character.is_ascii_alphanumeric() {
            symbol.push(character);
        } else {
            symbol.push('_');
        }
    }
    symbol.push('_');
    symbol.push_str(&format!("{:08x}", fnv1a(path.as_bytes())));
    symbol
}

fn fnv1a(bytes: &[u8]) -> u32 {
    let mut hash: u32 = 0x811c_9dc5;
    for byte in bytes {
        hash ^= u32::from(*byte);
        hash = hash.wrapping_mul(0x0100_0193);
    }
    hash
}

fn is_identifier(value: &str) -> bool {
    let mut characters = value.chars();
    match characters.next() {
        Some(first) if first.is_ascii_alphabetic() || first == '_' || first == '$' => {}
        _ => return false,
    }
    characters
        .all(|character| character.is_ascii_alphanumeric() || character == '_' || character == '$')
}

#[cfg(test)]
mod tests {
    use super::*;

    fn package(name: &str, files: &[(&str, &str)]) -> PathBuf {
        let root = std::env::temp_dir().join(format!(
            "vhe-module-{name}-{}-{}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        std::fs::create_dir_all(&root).unwrap();
        for (path, contents) in files {
            let target = root.join(path);
            if let Some(parent) = target.parent() {
                std::fs::create_dir_all(parent).unwrap();
            }
            std::fs::write(target, contents).unwrap();
        }
        root
    }

    fn is_statement(bundle: &str, keyword: &str) -> bool {
        bundle
            .lines()
            .any(|line| line.trim_start().starts_with(keyword))
    }

    #[test]
    fn bundles_named_default_namespace_and_dynamic_imports() {
        let root = package(
            "bundle",
            &[
                (
                    "background.js",
                    "import { helper, twice as double } from './lib/helper.js';\n\
                     import greet, { helper as h2 } from './lib/greet.js';\n\
                     import * as ns from './lib/helper.js';\n\
                     const later = import('./lib/greet.js');\n\
                     export default function main() {\n\
                     return greet + helper() + double() + h2() + ns.helper() + later;\n\
                     }",
                ),
                (
                    "lib/helper.js",
                    "export function helper() { return 'h'; }\n\
                     export function twice() { return 't'; }",
                ),
                (
                    "lib/greet.js",
                    "export default 'g';\n\
                     export function helper() { return 'g2'; }",
                ),
            ],
        );
        let bundle = bundle(&root, "background.js").unwrap();
        assert!(bundle.contains("const ns = {"));
        assert!(bundle.contains("Promise(function (resolve) { resolve({"));
        assert!(bundle.contains(&format!(
            "const {} = function main()",
            default_symbol("background.js")
        )));
        // Aliases are rewritten to the exported binding rather than copied.
        assert!(!bundle.contains("double()"));
        assert!(!bundle.contains("h2()"));
        assert!(bundle.contains("twice() + helper()"));
        assert!(!is_statement(&bundle, "import "));
        assert!(!is_statement(&bundle, "export "));
        std::fs::remove_dir_all(&root).ok();
    }

    #[test]
    fn allows_import_cycles() {
        let root = package(
            "cycle",
            &[
                (
                    "a.js",
                    "import { b } from './b.js';\n\
                     export const a = 'a';\n\
                     export function fromB() { return b; }",
                ),
                (
                    "b.js",
                    "import { a } from './a.js';\n\
                     export const b = 'b';\n\
                     export function fromA() { return a; }",
                ),
            ],
        );
        let bundle = bundle(&root, "a.js").unwrap();
        assert_eq!(bundle.matches("const a = 'a';").count(), 1);
        assert_eq!(bundle.matches("const b = 'b';").count(), 1);
        assert!(bundle.contains("function fromA()"));
        assert!(bundle.contains("function fromB()"));
        std::fs::remove_dir_all(&root).ok();
    }

    #[test]
    fn exports_destructured_bindings() {
        let root = package(
            "destructure",
            &[(
                "background.js",
                "export const { answer, nested: { value }, list: [first, second], ...rest } = source;\n\
                 export const [alpha, , beta = 2] = items;\n\
                 export function use() { return answer + value + first + second + rest + alpha + beta; }",
            )],
        );
        let bundle = bundle(&root, "background.js").unwrap();
        assert!(bundle.contains(
            "const { answer, nested: { value }, list: [first, second], ...rest } = source;"
        ));
        assert!(bundle.contains("const [alpha, , beta = 2] = items;"));
        assert!(bundle.contains("function use()"));
        std::fs::remove_dir_all(&root).ok();
    }

    #[test]
    fn rewrites_identifiers_inside_template_expressions() {
        let root = package(
            "template",
            &[
                (
                    "background.js",
                    "import { helper as h } from './lib.js';\n\
                     const text = `value ${h()} ${`nested ${h}`} done`;",
                ),
                ("lib.js", "export function helper() { return 'h'; }"),
            ],
        );
        let bundle = bundle(&root, "background.js").unwrap();
        assert!(bundle.contains("`value ${helper()} ${`nested ${helper}`} done`"));
        assert!(!bundle.contains("${h("));
        std::fs::remove_dir_all(&root).ok();
    }

    #[test]
    fn joins_multiline_import_and_export_statements() {
        let root = package(
            "multiline",
            &[
                (
                    "background.js",
                    "import {\n  helper as h,\n  twice\n} from './lib.js';\n\
                     const total = h() + twice();\n\
                     export {\n  total\n};",
                ),
                (
                    "lib.js",
                    "export function helper() { return 1; }\n\
                     export function twice() { return 2; }",
                ),
            ],
        );
        let bundle = bundle(&root, "background.js").unwrap();
        assert!(bundle.contains("const total = helper() + twice();"));
        assert!(!is_statement(&bundle, "import "));
        assert!(!is_statement(&bundle, "export "));
        std::fs::remove_dir_all(&root).ok();
    }

    #[test]
    fn joins_multiline_export_default_expression() {
        let root = package(
            "default-multiline",
            &[(
                "background.js",
                "const left = 1;\n\
                 export default left +\n  2;",
            )],
        );
        let bundle = bundle(&root, "background.js").unwrap();
        assert!(bundle.contains("const __vhe_default_"));
        assert!(bundle.contains("= left + 2;"));
        std::fs::remove_dir_all(&root).ok();
    }

    #[test]
    fn resolves_bare_specifiers_and_re_exports_from_node_modules() {
        let root = package(
            "bare",
            &[
                (
                    "node_modules/dep/package.json",
                    r#"{"module": "lib/index.js"}"#,
                ),
                ("node_modules/dep/lib/index.js", "export const answer = 42;"),
                ("reexport.js", "export { answer as result } from 'dep';"),
                (
                    "background.js",
                    "import { result } from './reexport.js';\nresult;",
                ),
            ],
        );
        let bundle = bundle(&root, "background.js").unwrap();
        assert_eq!(bundle.matches("const answer = 42;").count(), 1);
        // The re-exported alias resolves straight to the package binding.
        assert!(bundle.lines().any(|line| line.trim() == "answer;"));
        assert!(!bundle.contains("result;"));
        std::fs::remove_dir_all(&root).ok();
    }

    #[test]
    fn rejects_escapes_and_malformed_dynamic_imports() {
        let escape = package(
            "escape",
            &[
                ("a.js", "import './../outside.js';"),
                ("outside.js", "export const x = 1;"),
            ],
        );
        assert!(
            bundle(&escape, "a.js")
                .unwrap_err()
                .contains("escapes the package root")
        );
        std::fs::remove_dir_all(&escape).ok();

        let dynamic = package("dynamic", &[("a.js", "const p = import(name);")]);
        assert!(
            bundle(&dynamic, "a.js")
                .unwrap_err()
                .contains("string literal")
        );
        std::fs::remove_dir_all(&dynamic).ok();

        let namespace = package(
            "namespace",
            &[
                ("a.js", "import * from './b.js';"),
                ("b.js", "export const x = 1;"),
            ],
        );
        assert!(
            bundle(&namespace, "a.js")
                .unwrap_err()
                .contains("namespace imports use")
        );
        std::fs::remove_dir_all(&namespace).ok();
    }
}
