// SPDX-License-Identifier: MPL-2.0

//! Choose an organization or node and explain the selected installation.

use crate::{home, trust};

/// `node list`: every node filed here, the one in use marked.
pub(crate) fn node_list() -> Result<(), String> {
    let nodes = host::nodes::all();
    // Said after the list, or alone: what a locked organization hides.
    let locked = home::locked_note();
    if let Some(note) = &locked
        && nodes.is_empty()
    {
        println!("{note}");
        return Ok(());
    }
    if nodes.is_empty() {
        println!(
            "No node is filed: {} node add ADDRESS files one.",
            host::NAME
        );
        return Ok(());
    }
    let in_use = host::nodes::in_use();
    let rows: Vec<[String; 6]> = nodes
        .iter()
        .map(|(organization, node)| {
            let full = host::nodes::label(organization, node);
            let mark = if in_use.as_deref() == Some(full.as_str()) {
                "*"
            } else {
                " "
            };
            let (organization, name) = full.split_once('/').unwrap_or(("", &full));
            [
                format!("{mark} {name}"),
                organization.to_owned(),
                host::nodes::short(&node.serial),
                node.get("address").unwrap_or("—").to_owned(),
                node.get("release").unwrap_or("—").to_owned(),
                node.get("verified")
                    .map_or("never".to_owned(), host::nodes::ago),
            ]
        })
        .collect();
    let headings = [
        "  NODE",
        "ORGANIZATION",
        "SERIAL",
        "ADDRESS",
        "RELEASE",
        "VERIFIED",
    ];
    let widths: Vec<usize> = (0..6)
        .map(|column| {
            rows.iter()
                .map(|row| row[column].chars().count())
                .chain([headings[column].len()])
                .max()
                .unwrap_or(0)
        })
        .collect();
    let line = |cells: Vec<&str>| {
        cells
            .iter()
            .zip(&widths)
            .map(|(cell, width)| format!("{cell:width$}"))
            .collect::<Vec<_>>()
            .join("  ")
            .trim_end()
            .to_owned()
    };
    println!("{}", line(headings.to_vec()));
    for row in &rows {
        println!("{}", line(row.iter().map(String::as_str).collect()));
    }
    if let Some(note) = locked {
        println!("\n{note}");
    }
    Ok(())
}

/// `node add`: files the node at `address`, attests it, which pins its
/// key, and puts it in use when none is.
pub(crate) fn node_add(address: &str, name: Option<&str>) -> Result<(), String> {
    let full = host::nodes::add(address, name)?;
    println!("Filed {full}.");
    if host::nodes::in_use().is_none() {
        host::nodes::set_in_use(Some(&full))?;
        println!("In use: {full}");
    }
    // Its key pinned now, by the node and not its address, then every
    // check its trust rests on.
    let endpoint = host::nodes::resolve(Some(&full), None)?;
    let verified = trust::attest(&endpoint)?;
    let pin = trust::Pin {
        key: trust::hex(&verified.key),
        image: verified
            .image
            .map(|image| format!("sha256:{}", trust::hex(&image)))
            .unwrap_or_default(),
    };
    trust::pin(&endpoint, &pin).map_err(|err| err.to_string())?;
    println!("Pinned its key.");
    trust::verify(&endpoint)
}

/// `use`: puts a node in use, takes it out, or says which is.
pub(crate) fn use_node(none: bool, name: Option<&str>) -> Result<(), String> {
    if none {
        host::nodes::set_in_use(None)?;
        println!("No node is in use.");
        return Ok(());
    }
    let Some(name) = name else {
        match host::nodes::in_use() {
            Some(full) => println!("In use: {full}"),
            None => println!(
                "No node is in use: {} use NAME puts one in use.",
                host::NAME
            ),
        }
        return Ok(());
    };
    let (organization, node) = host::nodes::find(name)?;
    let full = host::nodes::label(&organization, &node);
    host::nodes::set_in_use(Some(&full))?;
    println!("In use: {full}");
    Ok(())
}

/// `organization use`: keeps an organization in use, takes it out, or
/// says which is.
pub(crate) fn use_organization(none: bool, name: Option<&str>) -> Result<(), String> {
    if none {
        home::set_organization_in_use(None)?;
        println!("No organization is in use.");
        return Ok(());
    }
    let Some(name) = name else {
        match home::organization() {
            Some(folder) => println!("In use: {}", folder.display()),
            None => println!(
                "No organization is in use: {} organization use NAME puts one in use.",
                host::NAME
            ),
        }
        return Ok(());
    };
    home::set_organization_in_use(Some(name))?;
    println!("In use: {name}");
    Ok(())
}
