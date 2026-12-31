//! What the sb-codeintel tests share: results written as the fixtures hold them.

#![allow(clippy::unwrap_used, dead_code)]

use sb_codeintel::intelligence::code_quality::{
    FileQualityReport, ProjectQualityReport, QualityIssue,
};
use sb_codeintel::intelligence::csharp_deep_parser::*;
use sb_codeintel::intelligence::csharp_parser::CSharpFileInfo;
use sb_codeintel::intelligence::csharp_tokenizer::Token;
use sb_contracts::vault::symbol_extractor::symbol_extractor_interface::ExtractOutput;
use sb_js::JsString;
use sb_js::json::{Object, Value};
use sb_replay::object;

/// `text` with the folder `root` written `$T`. The recordings are Linux's, where `join` writes
/// `/`: on Windows the separators of a path that starts at `$T`, or at one of `relative`, are
/// read back as `/`, and every other backslash is compared as it is.
pub fn masked(text: &str, root: &str, relative: &[&str]) -> String {
    if !cfg!(windows) {
        return text.replace(root, "$T");
    }
    // A text that is JSON itself holds the folder with its backslashes doubled.
    let mut text = text
        .replace(&root.replace('\\', "\\\\"), "$T")
        .replace(root, "$T");
    for marker in ["$T"].iter().chain(relative) {
        let mut parts = text.split(marker);
        let mut out = parts.next().unwrap_or_default().to_owned();
        for part in parts {
            out.push_str(marker);
            // After a relative start only a separator makes it a path.
            if *marker != "$T" && !part.starts_with('\\') {
                out.push_str(part);
                continue;
            }
            let (path, rest) = match part.find(['"', '\'', '\n']) {
                Some(end) => part.split_at(end),
                None => (part, ""),
            };
            out.push_str(&path.replace("\\\\", "/").replace('\\', "/"));
            out.push_str(rest);
        }
        text = out;
    }
    text
}

pub fn s(text: &str) -> Value {
    Value::from(text)
}

pub fn j(text: &JsString) -> Value {
    Value::from(text.clone())
}

pub fn n(number: usize) -> Value {
    Value::from(number as f64)
}

pub fn b(flag: bool) -> Value {
    Value::from(flag)
}

pub fn array<T>(items: impl IntoIterator<Item = T>, each: impl Fn(T) -> Value) -> Value {
    Value::Array(items.into_iter().map(each).collect())
}

pub fn texts(items: &[JsString]) -> Value {
    array(items, j)
}

/// An object with the properties that are there.
pub fn sparse(properties: Vec<(&str, Option<Value>)>) -> Value {
    Value::Object(
        properties
            .into_iter()
            .filter_map(|(k, v)| Some((k, v?)))
            .collect::<Object>(),
    )
}

pub fn tokens(tokens: &[Token]) -> Value {
    array(tokens, |t| {
        object([
            ("kind", s(t.kind.name())),
            ("value", j(&t.value)),
            ("line", n(t.line)),
            ("col", n(t.col)),
        ])
    })
}

fn attributes(list: &[AttributeDecl]) -> Value {
    array(list, |a| {
        object([
            ("kind", s("attribute")),
            ("name", j(&a.name)),
            ("arguments", j(&a.arguments)),
            ("line", n(a.line)),
        ])
    })
}

fn parameters(list: &[ParameterInfo]) -> Value {
    array(list, |p| {
        object([
            ("name", j(&p.name)),
            ("type", j(&p.type_name)),
            ("hasDefault", b(p.has_default)),
        ])
    })
}

fn member(m: &MemberDecl) -> Value {
    match m {
        MemberDecl::Method(m) => object([
            ("kind", s("method")),
            ("name", j(&m.name)),
            ("returnType", j(&m.return_type)),
            ("modifiers", texts(&m.modifiers)),
            ("parameters", parameters(&m.parameters)),
            ("bodyLineCount", n(m.body_line_count)),
            ("attributes", attributes(&m.attributes)),
            ("line", n(m.line)),
        ]),
        MemberDecl::Property(p) => object([
            ("kind", s("property")),
            ("name", j(&p.name)),
            ("type", j(&p.type_name)),
            ("modifiers", texts(&p.modifiers)),
            ("hasGetter", b(p.has_getter)),
            ("hasSetter", b(p.has_setter)),
            ("attributes", attributes(&p.attributes)),
            ("line", n(p.line)),
        ]),
        MemberDecl::Field(f) => object([
            ("kind", s("field")),
            ("name", j(&f.name)),
            ("type", j(&f.type_name)),
            ("modifiers", texts(&f.modifiers)),
            ("attributes", attributes(&f.attributes)),
            ("line", n(f.line)),
        ]),
        MemberDecl::Constructor(c) => object([
            ("kind", s("constructor")),
            ("className", j(&c.class_name)),
            ("modifiers", texts(&c.modifiers)),
            ("parameters", parameters(&c.parameters)),
            ("bodyLineCount", n(c.body_line_count)),
            ("attributes", attributes(&c.attributes)),
            ("line", n(c.line)),
        ]),
        MemberDecl::Event(e) => object([
            ("kind", s("event")),
            ("name", j(&e.name)),
            ("type", j(&e.type_name)),
            ("modifiers", texts(&e.modifiers)),
            ("line", n(e.line)),
        ]),
    }
}

fn type_decl(t: &TypeDecl) -> Value {
    macro_rules! with_nested {
        ($kind:literal, $t:ident) => {
            object([
                ("kind", s($kind)),
                ("name", j(&$t.name)),
                ("modifiers", texts(&$t.modifiers)),
                ("genericParams", texts(&$t.generic_params)),
                ("baseTypes", texts(&$t.base_types)),
                ("members", array(&$t.members, member)),
                ("nestedTypes", array(&$t.nested_types, type_decl)),
                ("attributes", attributes(&$t.attributes)),
                ("line", n($t.line)),
            ])
        };
    }
    match t {
        TypeDecl::Class(c) => with_nested!("class", c),
        TypeDecl::Struct(c) => with_nested!("struct", c),
        TypeDecl::Interface(i) => object([
            ("kind", s("interface")),
            ("name", j(&i.name)),
            ("modifiers", texts(&i.modifiers)),
            ("genericParams", texts(&i.generic_params)),
            ("baseTypes", texts(&i.base_types)),
            ("members", array(&i.members, member)),
            ("attributes", attributes(&i.attributes)),
            ("line", n(i.line)),
        ]),
        TypeDecl::Enum(e) => object([
            ("kind", s("enum")),
            ("name", j(&e.name)),
            ("modifiers", texts(&e.modifiers)),
            ("values", texts(&e.values)),
            ("attributes", attributes(&e.attributes)),
            ("line", n(e.line)),
        ]),
    }
}

fn not_parsed(found: NotParsed) -> Value {
    object([
        ("reason", s(NotParsed::REASON)),
        ("contentLength", n(found.content_length)),
        ("limit", n(found.limit)),
    ])
}

pub fn ast(ast: &CSharpAst) -> Value {
    sparse(vec![
        ("filePath", Some(s(&ast.file_path))),
        (
            "usings",
            Some(array(&ast.usings, |u| {
                object([
                    ("kind", s("using")),
                    ("namespace", j(&u.namespace)),
                    ("alias", u.alias.as_ref().map_or_else(undefined, j)),
                    ("isStatic", b(u.is_static)),
                    ("line", n(u.line)),
                ])
            })),
        ),
        (
            "namespaces",
            Some(array(&ast.namespaces, |ns| {
                object([
                    ("kind", s("namespace")),
                    ("name", j(&ns.name)),
                    ("isFileScoped", b(ns.is_file_scoped)),
                    ("members", array(&ns.members, type_decl)),
                    ("line", n(ns.line)),
                ])
            })),
        ),
        ("types", Some(array(&ast.types, type_decl))),
        ("notParsed", ast.not_parsed.map(not_parsed)),
    ])
}

pub fn undefined() -> Value {
    object([("$js", s("undefined"))])
}

pub fn file_info(info: &CSharpFileInfo) -> Value {
    object([
        ("filePath", s(&info.file_path)),
        ("namespace", j(&info.namespace)),
        (
            "classes",
            array(&info.classes, |c| {
                object([
                    ("name", j(&c.name)),
                    ("namespace", j(&c.namespace)),
                    ("baseClass", c.base_class.as_ref().map_or_else(undefined, j)),
                    ("interfaces", texts(&c.interfaces)),
                    ("genericArgs", texts(&c.generic_args)),
                    ("isAbstract", b(c.is_abstract)),
                    ("isPartial", b(c.is_partial)),
                    ("isStatic", b(c.is_static)),
                    ("modifiers", texts(&c.modifiers)),
                    ("filePath", s(&c.file_path)),
                    ("lineNumber", n(c.line_number)),
                ])
            }),
        ),
        (
            "structs",
            array(&info.structs, |c| {
                object([
                    ("name", j(&c.name)),
                    ("namespace", j(&c.namespace)),
                    ("interfaces", texts(&c.interfaces)),
                    ("isReadonly", b(c.is_readonly)),
                    ("filePath", s(&c.file_path)),
                    ("lineNumber", n(c.line_number)),
                ])
            }),
        ),
        (
            "methods",
            array(&info.methods, |m| {
                object([
                    ("name", j(&m.name)),
                    ("returnType", j(&m.return_type)),
                    ("parameters", texts(&m.parameters)),
                    ("modifiers", texts(&m.modifiers)),
                    ("lineNumber", n(m.line_number)),
                ])
            }),
        ),
        (
            "attributes",
            array(&info.attributes, |a| {
                object([
                    ("name", j(&a.name)),
                    ("arguments", j(&a.arguments)),
                    ("lineNumber", n(a.line_number)),
                ])
            }),
        ),
        (
            "constructors",
            array(&info.constructors, |c| {
                object([
                    ("className", j(&c.class_name)),
                    ("parameters", texts(&c.parameters)),
                    ("dependencies", texts(&c.dependencies)),
                    ("lineNumber", n(c.line_number)),
                ])
            }),
        ),
    ])
}

fn issue(i: &QualityIssue) -> Value {
    sparse(vec![
        ("severity", Some(s(i.severity.name()))),
        ("category", Some(s(i.category.name()))),
        ("rule", Some(s(i.rule))),
        ("message", Some(j(&i.message))),
        ("filePath", Some(s(&i.file_path))),
        ("line", Some(n(i.line))),
        ("suggestion", i.suggestion.as_ref().map(j)),
    ])
}

pub fn file_report(r: &FileQualityReport) -> Value {
    let m = &r.metrics;
    object([
        ("filePath", s(&r.file_path)),
        ("score", Value::from(r.score as f64)),
        ("issues", array(&r.issues, issue)),
        (
            "metrics",
            object([
                ("lineCount", n(m.line_count)),
                ("classCount", n(m.class_count)),
                ("methodCount", n(m.method_count)),
                ("fieldCount", n(m.field_count)),
                ("maxMethodBodyLines", n(m.max_method_body_lines)),
                ("maxConstructorParams", n(m.max_constructor_params)),
                ("dependencyCount", n(m.dependency_count)),
                ("inheritanceDepth", n(m.inheritance_depth)),
            ]),
        ),
    ])
}

pub fn project_report(r: &ProjectQualityReport) -> Value {
    let sm = &r.summary;
    object([
        (
            "overallScore",
            r.overall_score.map_or(Value::Null, Value::from),
        ),
        ("fileReports", array(&r.file_reports, file_report)),
        (
            "summary",
            object([
                ("totalFiles", n(sm.total_files)),
                ("totalIssues", n(sm.total_issues)),
                ("errorCount", n(sm.error_count)),
                ("warningCount", n(sm.warning_count)),
                ("infoCount", n(sm.info_count)),
                (
                    "categoryBreakdown",
                    Value::Object(
                        sm.category_breakdown
                            .iter()
                            .map(|(c, count)| (c.name(), n(*count)))
                            .collect::<Object>(),
                    ),
                ),
                (
                    "worstFiles",
                    array(&sm.worst_files, |f| {
                        object([
                            ("filePath", s(&f.file_path)),
                            ("score", Value::from(f.score as f64)),
                        ])
                    }),
                ),
                (
                    "skippedFiles",
                    array(&sm.skipped_files, |f| {
                        object([("filePath", s(&f.file_path)), ("reason", s(&f.reason))])
                    }),
                ),
            ]),
        ),
        ("topIssues", array(&r.top_issues, issue)),
    ])
}

/// `withExtras` adds the members only the Markdown extractor's result has.
pub fn extracted(out: &ExtractOutput, with_extras: bool) -> Value {
    let symbols = array(&out.symbols, |y| {
        object([
            ("symbolId", s(&y.symbol_id)),
            ("path", s(&y.path)),
            ("kind", s(y.kind.as_str())),
            ("name", s(&y.name)),
            ("display", s(&y.display)),
            ("startLine", Value::from(y.start_line)),
            ("endLine", Value::from(y.end_line)),
            ("doc", y.doc.as_ref().map_or(Value::Null, j)),
        ])
    });
    let edges = array(&out.edges, |e| {
        object([
            ("fromSymbol", s(&e.from_symbol)),
            ("toSymbol", s(&e.to_symbol)),
            ("kind", s(e.kind.as_str())),
            ("atLine", Value::from(e.at_line)),
        ])
    });
    let wikilinks = array(&out.wikilinks, |w| {
        object([
            ("fromNote", s(&w.from_note)),
            ("target", s(&w.target)),
            ("resolved", b(w.resolved)),
        ])
    });
    let mut result: Object = [
        ("symbols", symbols),
        ("edges", edges),
        ("wikilinks", wikilinks),
    ]
    .into_iter()
    .collect();
    if with_extras {
        result.insert(
            "frontmatter",
            out.frontmatter
                .clone()
                .map_or_else(undefined, Value::Object),
        );
        result.insert(
            "tags",
            out.tags
                .as_ref()
                .map_or_else(undefined, |t| array(t, |t| s(t))),
        );
    }
    Value::Object(result)
}
