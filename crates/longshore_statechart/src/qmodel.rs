// Copyright 2026 Carver Automation Corporation.
//
// Licensed under the Apache License, Version 2.0 (the "License").
// SPDX-License-Identifier: Apache-2.0

//! A machine as a QModel file (contract S6), the text format of the
//! Linear Statechart Notation's reference implementation, `qmodel-1`:
//! flat states that name their superstate, a state's items in the order
//! of its rows, structural elements in column 0 and all others indented
//! by four spaces. Guards and actions are their briefs, as comments, and
//! no code: the file is for drawing there, not for generating code.
//!
//! The format has no `pass` and no choice of `[else]` alone, so a
//! signal's outcomes are first made a tree, and the tree is put in the
//! format's terms: see [`Node::settle`].

use crate::graph::{Kind, Memory, Outcome, Row};

/// A signal's outcome, or a branch's: a guard or none, the actions on
/// the way, where it leads, and the branches below it.
#[derive(Debug, Default)]
struct Node {
    /// The guard; none for a signal's own row and for `[else]`.
    guard: Option<&'static str>,
    /// Whether it is an `[else]`.
    last: bool,
    actions: Vec<String>,
    /// The target, and whether it is entered through its history.
    target: Option<(&'static str, bool)>,
    /// Whether the event is left to the parent here.
    pass: bool,
    branches: Vec<Node>,
}

impl Node {
    /// The tree of the row at `*at` and of what is nested in it; `*at` is
    /// then the row after them.
    fn read(rows: &[Row], at: &mut usize) -> Node {
        let row = &rows[*at];
        let branch = row.depth > 0;
        let mut node = Node {
            guard: (branch && row.name != "else").then_some(row.name),
            last: branch && row.name == "else",
            actions: Vec::new(),
            target: match row.outcome {
                Outcome::Target => Some((row.target, false)),
                Outcome::History => Some((row.target, true)),
                Outcome::None | Outcome::Internal | Outcome::Pass | Outcome::Choice => None,
            },
            pass: row.outcome == Outcome::Pass,
            branches: Vec::new(),
        };
        if !row.action.is_empty() {
            node.actions.push(format!("// {}", brief(row.action)));
        }
        *at += 1;
        let nested = |r: &Row| r.kind != Kind::State && r.depth == row.depth + 1;
        while row.outcome == Outcome::Choice && rows.get(*at).is_some_and(nested) {
            node.branches.push(Node::read(rows, at));
        }
        node
    }

    /// Put the tree in the format's terms, from the leaves up:
    ///
    /// - a choice of `[else]` alone is its `[else]`'s outcome, the
    ///   actions of the two one after the other;
    /// - a choice every outcome of which leaves the event to the parent
    ///   leaves it to the parent;
    /// - an `[else]` that leaves the event to the parent is left out: a
    ///   choice without `else` leaves the event to the superstate there;
    /// - a guard that does has no like: it keeps its branch, whose
    ///   action says so.
    fn settle(&mut self) {
        for branch in &mut self.branches {
            branch.settle();
        }
        if self.branches.len() == 1 && self.branches[0].last {
            let mut only = self.branches.remove(0);
            self.actions.append(&mut only.actions);
            self.target = only.target;
            self.pass = only.pass;
            self.branches = only.branches;
        }
        if !self.branches.is_empty() && self.branches.iter().all(|b| b.pass) {
            self.pass = true;
            self.branches.clear();
        }
        self.branches.retain(|b| !(b.last && b.pass));
        if self.pass && self.guard.is_some() {
            self.actions
                .push(String::from("// pass: left to the superstate"));
        }
    }

    /// The element `tag` of this node: self-closed if it holds nothing.
    fn write(&self, out: &mut String, tag: &str, attributes: &str) {
        let mut open = format!("    <{tag}{attributes}");
        if let Some((target, history)) = self.target {
            open.push_str(&format!(" target=\"{}\"", plain(target)));
            if history {
                open.push_str(" via=\"history\"");
            }
        }
        if self.guard.is_none() && self.actions.is_empty() && self.branches.is_empty() {
            out.push_str(&format!("{open}/>\n"));
            return;
        }
        out.push_str(&format!("{open}>\n"));
        if let Some(guard) = self.guard {
            block(out, "guard", &format!("// {}", brief(guard)));
        }
        if !self.actions.is_empty() {
            block(out, "action", &self.actions.join("\n"));
        }
        for branch in &self.branches {
            branch.write(out, if branch.last { "else" } else { "choice" }, "");
        }
        out.push_str(&format!("    </{tag}>\n"));
    }
}

/// A name as the format takes it: without the `r#` of a raw identifier.
fn plain(name: &str) -> &str {
    name.strip_prefix("r#").unwrap_or(name)
}

/// A method's name as its brief: spaces for underscores.
fn brief(name: &str) -> String {
    plain(name).replace('_', " ")
}

/// A block: its text on lines of its own, in a CDATA section.
fn block(out: &mut String, tag: &str, text: &str) {
    out.push_str(&format!("    <{tag}><![CDATA[\n{text}\n    ]]></{tag}>\n"));
}

/// One row of a state, from `*at`; `*at` is then the row after it and
/// after what is nested in it.
fn item(out: &mut String, rows: &[Row], at: &mut usize) {
    let row = &rows[*at];
    match row.kind {
        Kind::Entry | Kind::Exit => {
            let tag = if row.kind == Kind::Entry {
                "entry"
            } else {
                "exit"
            };
            block(out, tag, &format!("// {}", brief(row.action)));
            *at += 1;
        }
        Kind::Initial => Node::read(rows, at).write(out, "initial", ""),
        Kind::History => {
            let kind = if row.memory == Memory::Deep {
                "deep"
            } else {
                "shallow"
            };
            Node::read(rows, at).write(out, "history", &format!(" type=\"{kind}\""));
        }
        Kind::Transition | Kind::Choice | Kind::Branch => {
            let triggers: Vec<&str> = row.triggers.iter().map(|t| plain(t)).collect();
            let mut node = Node::read(rows, at);
            node.settle();
            node.write(out, "tran", &format!(" trig=\"{}\"", triggers.join(", ")));
        }
        Kind::State => *at += 1,
    }
}

/// Whether the format takes `name` as a name: letters of ASCII, digits
/// and `_`, not a digit first.
fn is_name(name: &str) -> bool {
    let mut bytes = plain(name).bytes();
    bytes
        .next()
        .is_some_and(|b| b.is_ascii_alphabetic() || b == b'_')
        && bytes.all(|b| b.is_ascii_alphanumeric() || b == b'_')
}

/// The first name of the machine that the format does not take.
fn not_a_name<'a>(name: &'a str, rows: &'a [Row]) -> Option<&'a str> {
    let of_row = |row: &'a Row| {
        let own = (row.kind == Kind::State).then_some(row.name);
        let named = [row.target, row.parent];
        own.into_iter()
            .chain(named.into_iter().filter(|n| !n.is_empty()))
            .chain(row.triggers.iter().copied())
    };
    core::iter::once(name)
        .chain(rows.iter().flat_map(of_row))
        .find(|n| !is_name(n))
}

/// The format's trigger that stands for any signal: no signal's name.
const CATCH_ALL: &str = "CATCH_ALL";

/// The machine named `name`, whose rows are `rows`, as a QModel file.
///
/// The format's schema allows only QP's frameworks, so the file names
/// `qpc`, which is not true of the machine, and says so in its `doc`
/// element. A guard whose outcome is `pass` has no like in the format:
/// it is written as a branch whose action says so.
///
/// # Errors
/// The first name, of the machine, a state or a signal, that the format
/// does not take: it takes letters of ASCII, digits and `_`. A raw
/// identifier is written without its `r#`. A signal named `CATCH_ALL`,
/// which in the format is the trigger of any signal.
pub fn to_qmodel(name: &str, rows: &[Row]) -> Result<String, String> {
    if let Some(bad) = not_a_name(name, rows) {
        return Err(format!("`{bad}` is no name of the QModel format"));
    }
    let triggers = rows.iter().flat_map(|r| r.triggers.iter());
    if triggers.map(|t| plain(t)).any(|t| t == CATCH_ALL) {
        return Err(format!(
            "`{CATCH_ALL}` is the QModel format's trigger of any signal, and no signal's name"
        ));
    }
    let name = plain(name);
    let mut out = format!(
        "<?xml version=\"1.0\" encoding=\"UTF-8\"?>\n\
         <model format=\"qmodel-1\" framework=\"qpc\">\n    <doc><![CDATA[\n\
         The machine {name}, exported from its declaration in Rust (longshore_statechart)\n\
         to be drawn. The framework named is not the machine's: the format allows only\n\
         QP's. Guards and actions are their names, as comments, and no code; the file is\n\
         not for validation against QP and not for generating code.\n    ]]></doc>\n\n\
         <package name=\"SMs\">\n\n<class name=\"{name}\" super=\"QHsm\">\n\n<statechart>\n"
    );
    let mut at = 0;
    while at < rows.len() {
        let row = &rows[at];
        if row.kind != Kind::State {
            // The machine's initial transition.
            item(&mut out, rows, &mut at);
            continue;
        }
        let above = if row.parent.is_empty() {
            String::new()
        } else {
            format!(" super=\"{}\"", plain(row.parent))
        };
        at += 1;
        let empty = rows.get(at).is_none_or(|r| r.kind == Kind::State);
        let close = if empty { "/" } else { "" };
        out.push_str(&format!(
            "\n<state name=\"{}\"{above}{close}>\n",
            plain(row.name)
        ));
        while rows.get(at).is_some_and(|r| r.kind != Kind::State) {
            item(&mut out, rows, &mut at);
        }
        if !empty {
            out.push_str("</state>\n");
        }
    }
    out.push_str("</statechart>\n</class>\n</package>\n\n</model>\n");
    Ok(out)
}
