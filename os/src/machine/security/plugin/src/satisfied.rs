// SPDX-License-Identifier: MPL-2.0

//! Whether a set of programs satisfies itself: every want has a producer,
//! nothing is produced twice, and no programs wait on each other in a
//! loop. One function over plain values, naming no program, type or
//! namespace, so the build, packing, stamping and the node can each ask it
//! of the set they hold.
//!
//! A program produces names (a type it writes, a condition it sets) and
//! wants names (what it reads). Some of what it wants it waits on: it
//! doesn't go on until that holds. A name is matched whole; how a
//! declaration's lines become these names is its caller's.

use std::collections::{BTreeMap, BTreeSet};
use std::fmt;

use crate::Declaration;

/// One program, as its declaration says.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Program {
    pub name: String,
    /// What it produces: each type it writes, each condition it sets.
    pub produces: Vec<String>,
    /// What it wants: each name it reads.
    pub wants: Vec<String>,
    /// What it waits on before it goes on: wants too, whether or not
    /// `wants` repeats them.
    pub waits: Vec<String>,
}

/// Why a program isn't satisfied.
#[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub enum Reason {
    /// Nothing in the set produces what it wants.
    Unproduced,
    /// It produces what another program produces too: each one's name.
    ProducedTwice(Vec<String>),
    /// It waits on what a program produces that waits, through others, on
    /// it: every program in the loop, by name.
    Loop(Vec<String>),
}

/// A program the set doesn't satisfy: its name, the want (or, for a name
/// produced twice, what it produces), and why.
#[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub struct Unsatisfied {
    pub program: String,
    pub want: String,
    pub reason: Reason,
}

impl fmt::Display for Unsatisfied {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let (program, want) = (&self.program, &self.want);
        match &self.reason {
            Reason::Unproduced => write!(f, "{program} wants {want}, which nothing produces"),
            Reason::ProducedTwice(by) => {
                write!(
                    f,
                    "{program} produces {want}, which {} all produce",
                    by.join(", ")
                )
            }
            Reason::Loop(by) => write!(
                f,
                "{program} waits on {want}, in a loop of waits: {}",
                by.join(", ")
            ),
        }
    }
}

/// Each program a declaration of `declarations` reaches that none of them
/// is, as the program and the name it reaches, against every program there may be: the image's and
/// every extension's, as `make wants` holds them. A release, or a node,
/// carries only the extensions it carries, so a program another extension
/// brings (the GPU helper, on a board without CUDA) is checked here, where
/// the whole set is known, and not there.
pub fn unreached(declarations: &[Declaration]) -> Vec<(String, String)> {
    let mut out = Vec::new();
    for declaration in declarations {
        for name in &declaration.reach {
            if !declarations.iter().any(|other| other.name == *name) {
                out.push((declaration.name.clone(), name.clone()));
            }
        }
    }
    out
}

/// A reach [`unreached`] found, in words.
pub fn unreached_said((program, name): &(String, String)) -> String {
    format!("{program} reaches {name}, which no program is")
}

/// The programs `declarations` declare, as [`satisfied`] takes them, and
/// the names of those that read every type, which no want stands for.
/// Record writers produce their declared types. A direct service output
/// can satisfy an exact read only over a declared socket connection.
/// It contributes no record or condition to the provider's namespace.
/// What a program wants is, for
/// each explicit read reach, the types in that namespace or of that kind,
/// or the reach itself when none is declared. A read of a namespace's
/// virtual Condition kind has the same producers as a wait in it.
/// This is a dependency check.
/// The store decides access with the actual registered class. What it waits on is, for each
/// `wait=` condition, every declared type of the condition's namespace,
/// whose writers alone set its conditions, or the condition itself when
/// the namespace has none.
pub fn programs(declarations: &[Declaration]) -> (Vec<Program>, Vec<String>) {
    let declared: Vec<(&str, &str)> = declarations
        .iter()
        .flat_map(|d| d.types.iter().map(|(n, t)| (n.as_str(), t.as_str())))
        .collect();
    let mut generic = Vec::new();
    let programs = declarations
        .iter()
        .map(|d| {
            let mut wants = Vec::new();
            for permission in &d.permissions {
                let Ok((letters, reach)) = pki::letters_and_reach(permission) else {
                    continue;
                };
                if !letters.contains('r') {
                    continue;
                }
                let Some(reach) = reach else {
                    if !generic.contains(&d.name) {
                        generic.push(d.name.clone());
                    }
                    continue;
                };
                let conditions = reach.strip_suffix(".Condition");
                let mut covered: Vec<String> = declared
                    .iter()
                    .filter(|(ns, t)| {
                        conditions == Some(*ns)
                            || reach == protocol::names::namespace(t)
                            || reach == protocol::names::qualified_kind(t)
                    })
                    .map(|(_, t)| (*t).to_owned())
                    .collect();
                for provider in declarations
                    .iter()
                    .filter(|provider| d.reach.contains(&provider.name))
                {
                    covered.extend(
                        provider
                            .serves
                            .iter()
                            .filter(|ty| reach == protocol::names::qualified_kind(ty))
                            .cloned(),
                    );
                }
                match covered.is_empty() {
                    true => wants.push(reach.to_owned()),
                    false => wants.extend(covered),
                }
            }
            let mut waits = Vec::new();
            for wait in &d.waits {
                let namespace = wait.split('/').next().unwrap_or_default();
                let covered: Vec<String> = declared
                    .iter()
                    .filter(|(n, _)| *n == namespace)
                    .map(|(_, t)| (*t).to_owned())
                    .collect();
                match covered.is_empty() {
                    true => waits.push(wait.clone()),
                    false => waits.extend(covered),
                }
            }
            Program {
                name: d.name.clone(),
                produces: d
                    .types
                    .iter()
                    .map(|(_, t)| t.clone())
                    .chain(d.serves.iter().cloned())
                    .collect(),
                wants,
                waits,
            }
        })
        .collect();
    (programs, generic)
}

/// Everything `programs` leaves unsatisfied, in order; nothing when every
/// want has one producer and no programs wait on each other in a loop. A
/// program that waits on what it produces itself waits on no one.
pub fn satisfied(programs: &[Program]) -> Vec<Unsatisfied> {
    let mut found = BTreeSet::new();
    // Who produces each name.
    let mut producers: BTreeMap<&str, BTreeSet<&str>> = BTreeMap::new();
    for program in programs {
        for name in &program.produces {
            producers.entry(name).or_default().insert(&program.name);
        }
    }
    for (name, by) in &producers {
        if by.len() > 1 {
            let all: Vec<String> = by.iter().map(|p| (*p).to_owned()).collect();
            for program in by {
                found.insert(Unsatisfied {
                    program: (*program).to_owned(),
                    want: (*name).to_owned(),
                    reason: Reason::ProducedTwice(all.clone()),
                });
            }
        }
    }
    for program in programs {
        for want in program.wants.iter().chain(&program.waits) {
            if !producers.contains_key(want.as_str()) {
                found.insert(Unsatisfied {
                    program: program.name.clone(),
                    want: want.clone(),
                    reason: Reason::Unproduced,
                });
            }
        }
    }
    // Who each program waits on, through what: an edge to each other
    // program producing a name it waits on.
    let mut waits_on: BTreeMap<&str, Vec<(&str, &str)>> = BTreeMap::new();
    for program in programs {
        let edges = waits_on.entry(&program.name).or_default();
        for want in &program.waits {
            for producer in producers.get(want.as_str()).into_iter().flatten() {
                if *producer != program.name {
                    edges.push((producer, want));
                }
            }
        }
    }
    for group in loops(&waits_on) {
        let names: Vec<String> = group.iter().map(|p| (*p).to_owned()).collect();
        for program in &group {
            for (producer, want) in &waits_on[program] {
                if group.contains(producer) {
                    found.insert(Unsatisfied {
                        program: (*program).to_owned(),
                        want: (*want).to_owned(),
                        reason: Reason::Loop(names.clone()),
                    });
                }
            }
        }
    }
    found.into_iter().collect()
}

/// The programs that wait on each other in a loop, each loop's members
/// together: every strongly connected group of more than one, by
/// Tarjan's algorithm, kept to std and to loops rather than recursion.
fn loops<'a>(edges: &BTreeMap<&'a str, Vec<(&'a str, &'a str)>>) -> Vec<BTreeSet<&'a str>> {
    let mut index: BTreeMap<&str, usize> = BTreeMap::new();
    let mut low: BTreeMap<&str, usize> = BTreeMap::new();
    let mut on_stack: BTreeSet<&str> = BTreeSet::new();
    let mut stack: Vec<&str> = Vec::new();
    let mut groups = Vec::new();
    let mut next = 0;
    for &start in edges.keys() {
        if index.contains_key(start) {
            continue;
        }
        // Each frame: a program and how many of its edges are done.
        let mut frames: Vec<(&str, usize)> = vec![(start, 0)];
        index.insert(start, next);
        low.insert(start, next);
        next += 1;
        stack.push(start);
        on_stack.insert(start);
        while let Some((node, at)) = frames.last_mut() {
            let node = *node;
            let out = edges.get(node).map_or(&[][..], Vec::as_slice);
            if let Some(&(to, _)) = out.get(*at) {
                *at += 1;
                if !index.contains_key(to) {
                    index.insert(to, next);
                    low.insert(to, next);
                    next += 1;
                    stack.push(to);
                    on_stack.insert(to);
                    frames.push((to, 0));
                } else if on_stack.contains(to) {
                    let lower = low[node].min(index[to]);
                    low.insert(node, lower);
                }
                continue;
            }
            frames.pop();
            if let Some(&(parent, _)) = frames.last() {
                let lower = low[parent].min(low[node]);
                low.insert(parent, lower);
            }
            if low[node] == index[node] {
                let mut group = BTreeSet::new();
                while let Some(member) = stack.pop() {
                    on_stack.remove(member);
                    group.insert(member);
                    if member == node {
                        break;
                    }
                }
                if group.len() > 1 {
                    groups.push(group);
                }
            }
        }
    }
    groups
}

/// A role's executable identity is `program-role`. In a namespace those
/// words are separate segments. Never change the signed program name or
/// use a namespace derived this way to grant access to a record.
pub fn program_namespace(declaration: &Declaration) -> String {
    declaration.name.replace('-', ".")
}

/// Two programs can publish types under a common namespace. A derived
/// role description, however, must never stand in for anyone else's.
pub(crate) fn check_program_namespaces(programs: &[Declaration]) -> Result<(), String> {
    for role in programs
        .iter()
        .filter(|p| p.namespaces.is_empty() && p.name.contains('-'))
    {
        let name = program_namespace(role);
        if !protocol::names::is_namespace(&name)
            || programs.iter().any(|other| {
                other.name != role.name
                    && (other.namespaces.contains(&name)
                        || other.namespaces.is_empty() && program_namespace(other) == name)
            })
        {
            return Err(format!("{} needs a distinct program namespace", role.name));
        }
    }
    Ok(())
}

/// What `declarations` leave unsatisfied, told in each program's own
/// namespaces: those of its type lines, or its program namespace.
/// Every program's namespaces are there, each with what keeps it from
/// being satisfied, nothing when it is.
pub fn by_namespace(declarations: &[Declaration]) -> BTreeMap<String, Vec<String>> {
    let (programs, _) = programs(declarations);
    let gaps = satisfied(&programs);
    let mut out: BTreeMap<String, Vec<String>> = BTreeMap::new();
    for declaration in declarations {
        let namespaces: Vec<String> = match declaration.namespaces.is_empty() {
            true => vec![program_namespace(declaration)],
            false => declaration.namespaces.clone(),
        };
        let said: Vec<String> = gaps
            .iter()
            .filter(|gap| gap.program == declaration.name)
            .map(ToString::to_string)
            .collect();
        for namespace in namespaces {
            let each = out.entry(namespace).or_default();
            each.extend(said.iter().cloned());
            each.dedup();
        }
    }
    out
}

#[cfg(test)]
mod tests;
