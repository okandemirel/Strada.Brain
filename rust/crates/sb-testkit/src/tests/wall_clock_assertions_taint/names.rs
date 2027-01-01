//! The names one file declares and imports, so that a clock is known by what it is and not by the
//! word a line spells: `use std::time::Instant as Tick` is a clock, a stand-in the crate or the
//! file declares as `Instant` is not.

use std::collections::{BTreeMap, BTreeSet};

use syn::visit::{self, Visit};

use super::CLOCK_TYPES;

#[derive(Default)]
pub(super) struct Names {
    pub(super) functions: BTreeSet<String>,
    types: BTreeSet<String>,
    /// The paths a name is imported from, by the name the file spells.
    uses: BTreeMap<String, Vec<Vec<String>>>,
}

/// `Arc::clone(&x)`, `Rc::clone(&x)`.
pub(super) fn shares(path: &syn::Path) -> bool {
    let names: Vec<String> = path.segments.iter().map(|s| s.ident.to_string()).collect();
    matches!(names.as_slice(), [.., of, last] if last == "clone" && (of == "Arc" || of == "Rc"))
}

impl Names {
    /// The paths `name` stands for: what it is imported from, or itself.
    pub(super) fn spelled(&self, name: &str) -> Vec<Vec<String>> {
        match self.uses.get(name) {
            Some(paths) => paths.clone(),
            None => vec![vec![name.to_owned()]],
        }
    }

    /// Whether `of`, the last type of the path `names`, is a clock: one of the known names, from a
    /// crate outside.
    pub(super) fn clock_type(&self, names: &[String], of: &str) -> bool {
        let paths = match names {
            [_, _] if self.types.contains(of) => return false,
            [_, _] => self.spelled(of),
            _ => vec![names.get(..names.len() - 1).unwrap_or_default().to_vec()],
        };
        paths.iter().any(|p| {
            let ours = matches!(
                p.first().map(String::as_str),
                Some("crate" | "self" | "super")
            );
            !ours && p.last().is_some_and(|l| CLOCK_TYPES.contains(&l.as_str()))
        })
    }

    fn import(&mut self, tree: &syn::UseTree, above: &[String]) {
        let with = |name: &syn::Ident| [above, &[name.to_string()]].concat();
        match tree {
            syn::UseTree::Path(p) => self.import(&p.tree, &with(&p.ident)),
            syn::UseTree::Name(n) => self
                .uses
                .entry(n.ident.to_string())
                .or_default()
                .push(with(&n.ident)),
            syn::UseTree::Rename(r) => self
                .uses
                .entry(r.rename.to_string())
                .or_default()
                .push(with(&r.ident)),
            syn::UseTree::Group(g) => g.items.iter().for_each(|t| self.import(t, above)),
            syn::UseTree::Glob(_) => {}
        }
    }
}

impl<'ast> Visit<'ast> for Names {
    fn visit_item_fn(&mut self, f: &'ast syn::ItemFn) {
        self.functions.insert(f.sig.ident.to_string());
        visit::visit_item_fn(self, f);
    }

    fn visit_item_struct(&mut self, s: &'ast syn::ItemStruct) {
        self.types.insert(s.ident.to_string());
    }

    fn visit_item_enum(&mut self, e: &'ast syn::ItemEnum) {
        self.types.insert(e.ident.to_string());
    }

    fn visit_item_use(&mut self, u: &'ast syn::ItemUse) {
        self.import(&u.tree, &[]);
    }
}
