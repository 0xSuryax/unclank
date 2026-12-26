//! The templates in layout/, a small subset of Mustache:
//!   {{x}} escaped   {{{x}}} HTML as is   {{>parts/x}} another template   {{! note }}
//!   {{#x}}...{{/x}} if x, or once per item of x   {{^x}}...{{/x}} if not x, or x is empty
//! In a loop, {{first}}, {{last}} and {{.}} (the item) are also available.
//! Naming something that does not exist is an error, so typing mistakes do not go unnoticed.
use crate::files::{DEFAULTS, Files};
use crate::util::{esc, walk};
use regex::Regex;
use std::collections::HashMap;
use std::rc::Rc;
use std::sync::LazyLock;

#[derive(Clone)]
pub enum Val<'a> {
    Str(Rc<str>),
    Bool(bool),
    List(Vec<Val<'a>>),
    Obj(Rc<dyn Scope + 'a>),
    Error(String),
}

pub trait Scope {
    /// None means there is no such name here.
    fn get(&self, key: &str) -> Option<Val<'_>>;
}

impl From<&str> for Val<'_> {
    fn from(s: &str) -> Self {
        Val::Str(s.into())
    }
}
impl From<String> for Val<'_> {
    fn from(s: String) -> Self {
        Val::Str(s.into())
    }
}
impl From<bool> for Val<'_> {
    fn from(b: bool) -> Self {
        Val::Bool(b)
    }
}

impl<T: Scope + ?Sized> Scope for &T {
    fn get(&self, key: &str) -> Option<Val<'_>> {
        (**self).get(key)
    }
}

/// A plain set of names and values.
pub struct Map<'a>(pub Vec<(&'static str, Val<'a>)>);
impl Scope for Map<'_> {
    fn get(&self, key: &str) -> Option<Val<'_>> {
        self.0
            .iter()
            .find(|(k, _)| *k == key)
            .map(|(_, v)| v.clone())
    }
}
impl Scope for HashMap<String, String> {
    fn get(&self, key: &str) -> Option<Val<'_>> {
        HashMap::get(self, key).map(|v| v.as_str().into())
    }
}
pub fn map<'a>(pairs: Vec<(&'static str, Val<'a>)>) -> Val<'a> {
    Val::Obj(Rc::new(Map(pairs)))
}

impl Val<'_> {
    fn truthy(&self) -> bool {
        match self {
            Val::Str(s) => !s.is_empty() && &**s != "0",
            Val::Bool(b) => *b,
            Val::List(l) => !l.is_empty(),
            Val::Obj(_) | Val::Error(_) => true,
        }
    }
    fn text(&self) -> Rc<str> {
        match self {
            Val::Str(s) => s.clone(),
            Val::Bool(true) => "true".into(),
            _ => "".into(),
        }
    }
}

enum Node {
    Text(String),
    Var(String),
    Raw(String),
    Partial(String),
    If(String, Vec<Node>),
    Unless(String, Vec<Node>),
}

fn parse(text: &str) -> Result<Vec<Node>, String> {
    static ALONE: LazyLock<Regex> =
        LazyLock::new(|| Regex::new(r"(?m)^[ \t]*(\{\{[#^/!>][^}]*\}\})[ \t]*\n").unwrap());
    static TAG: LazyLock<Regex> = LazyLock::new(|| {
        Regex::new(r"\{\{\{\s*([\w.-]+)\s*\}\}\}|\{\{([#^/!>]?)\s*([^}]*?)\s*\}\}").unwrap()
    });
    let source = ALONE.replace_all(text, "$1");
    let mut stack: Vec<(String, bool, Vec<Node>)> = vec![(String::new(), true, vec![])];
    let mut at = 0;
    for m in TAG.captures_iter(&source) {
        let whole = m.get(0).unwrap();
        if whole.start() > at {
            stack
                .last_mut()
                .unwrap()
                .2
                .push(Node::Text(source[at..whole.start()].into()));
        }
        at = whole.end();
        if let Some(raw) = m.get(1) {
            stack
                .last_mut()
                .unwrap()
                .2
                .push(Node::Raw(raw.as_str().into()));
            continue;
        }
        let name = m[3].to_string();
        match &m[2] {
            "#" => stack.push((name, true, vec![])),
            "^" => stack.push((name, false, vec![])),
            "/" => {
                let (open, yes, nodes) = stack.pop().unwrap();
                if stack.is_empty() || open != name {
                    return Err(format!("{{{{/{name}}}}} does not close {{{{#{open}}}}}"));
                }
                stack.last_mut().unwrap().2.push(if yes {
                    Node::If(name, nodes)
                } else {
                    Node::Unless(name, nodes)
                });
            }
            ">" => stack.last_mut().unwrap().2.push(Node::Partial(name)),
            "!" => {}
            _ => stack.last_mut().unwrap().2.push(Node::Var(name)),
        }
    }
    let (open, _, mut nodes) = stack.pop().unwrap();
    if !stack.is_empty() {
        return Err(format!("{{{{#{open}}}}} is never closed"));
    }
    nodes.push(Node::Text(source[at..].into()));
    Ok(nodes)
}

pub struct Templates(HashMap<String, Vec<Node>>);

impl Templates {
    /// Reads every template once, up front.
    pub fn load(files: &Files, errors: &mut Vec<String>) -> Templates {
        let mut names: Vec<String> = DEFAULTS
            .iter()
            .filter_map(|(n, _)| n.strip_prefix("layout/"))
            .map(String::from)
            .collect();
        names.extend(walk(&files.root.join("layout")));
        names.retain(|n| n.ends_with(".html") || n.ends_with(".xml") || n == "new.md");
        names.sort();
        names.dedup();
        let mut all = HashMap::new();
        for file in names {
            match parse(&files.get(&format!("layout/{file}")).unwrap_or_default()) {
                Ok(nodes) => {
                    all.insert(
                        file.strip_suffix(".html").unwrap_or(&file).to_string(),
                        nodes,
                    );
                }
                Err(e) => errors.push(format!("layout/{file}: {e}")),
            }
        }
        Templates(all)
    }
    pub fn has(&self, name: &str) -> bool {
        self.0.contains_key(name)
    }
    pub fn names(&self, folder: &str) -> String {
        let mut n: Vec<_> = self
            .0
            .keys()
            .filter_map(|k| k.strip_prefix(folder)?.strip_prefix('/'))
            .collect();
        n.sort_unstable();
        n.join(", ")
    }
    pub fn render(&self, name: &str, scopes: &[&dyn Scope]) -> Result<String, String> {
        let nodes = self
            .0
            .get(name)
            .ok_or_else(|| format!("layout/{name}.html is missing"))?;
        let mut out = String::new();
        self.run(nodes, scopes, name, 0, &mut out)?;
        Ok(out)
    }
    /// A template that does not come from layout/.
    pub fn render_text(
        &self,
        text: &str,
        name: &str,
        scopes: &[&dyn Scope],
    ) -> Result<String, String> {
        let mut out = String::new();
        self.run(
            &parse(text).map_err(|e| format!("{name}: {e}"))?,
            scopes,
            name,
            0,
            &mut out,
        )?;
        Ok(out)
    }

    fn run(
        &self,
        nodes: &[Node],
        scopes: &[&dyn Scope],
        at: &str,
        depth: usize,
        out: &mut String,
    ) -> Result<(), String> {
        if depth > 50 {
            return Err(format!(
                "layout/{at}: templates include each other without end"
            ));
        }
        for node in nodes {
            match node {
                Node::Text(t) => out.push_str(t),
                Node::Var(n) => find(n, scopes, at, |v| {
                    out.push_str(&esc(&v.text()));
                    Ok(())
                })?,
                Node::Raw(n) => find(n, scopes, at, |v| {
                    out.push_str(&v.text());
                    Ok(())
                })?,
                Node::Partial(n) => {
                    let inner = self
                        .0
                        .get(n)
                        .ok_or_else(|| format!("layout/{at}: there is no layout/{n}.html"))?;
                    self.run(inner, scopes, n, depth + 1, out)?;
                }
                Node::Unless(n, inner) => {
                    let mut yes = false;
                    find(n, scopes, at, |v| {
                        yes = !v.truthy();
                        Ok(())
                    })?;
                    if yes {
                        self.run(inner, scopes, at, depth, out)?;
                    }
                }
                Node::If(n, inner) => find(n, scopes, at, |v| match v {
                    v if !v.truthy() => Ok(()),
                    Val::List(items) => {
                        for (i, item) in items.iter().enumerate() {
                            let position = Map(vec![
                                (".", item.clone()),
                                ("first", (i == 0).into()),
                                ("last", (i + 1 == items.len()).into()),
                            ]);
                            let mut inside = scopes.to_vec();
                            inside.push(&position);
                            if let Val::Obj(o) = item {
                                inside.push(&**o);
                            }
                            self.run(inner, &inside, at, depth, out)?;
                        }
                        Ok(())
                    }
                    Val::Obj(o) => {
                        let mut inside = scopes.to_vec();
                        inside.push(&**o);
                        self.run(inner, &inside, at, depth, out)
                    }
                    _ => self.run(inner, scopes, at, depth, out),
                })?,
            }
        }
        Ok(())
    }
}

/// Looks a dotted name up, innermost scope first, and hands the value to `then`.
fn find(
    name: &str,
    scopes: &[&dyn Scope],
    at: &str,
    then: impl FnOnce(&Val) -> Result<(), String>,
) -> Result<(), String> {
    fn step(
        v: &Val,
        rest: &[&str],
        missing: &dyn Fn() -> String,
        then: &mut dyn FnMut(&Val) -> Result<(), String>,
    ) -> Result<(), String> {
        if let Val::Error(e) = v {
            return Err(e.clone());
        }
        let Some((key, rest)) = rest.split_first() else {
            return then(v);
        };
        match v {
            Val::List(l) if *key == "length" => {
                step(&Val::from(l.len().to_string()), rest, missing, then)
            }
            Val::Obj(o) => step(&o.get(key).ok_or_else(missing)?, rest, missing, then),
            v if !v.truthy() => then(&Val::from("")),
            _ => Err(missing()),
        }
    }
    let missing = || format!("layout/{at}: there is no {{{{{name}}}}} here");
    let parts: Vec<&str> = if name == "." {
        vec!["."]
    } else {
        name.split('.').collect()
    };
    let value = scopes
        .iter()
        .rev()
        .find_map(|s| s.get(parts[0]))
        .ok_or_else(missing)?;
    let mut then = Some(then);
    step(&value, &parts[1..], &missing, &mut |v| {
        (then.take().unwrap())(v)
    })
}
