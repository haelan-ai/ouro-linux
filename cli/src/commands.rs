// SPDX-License-Identifier: MPL-2.0

//! Follow one parsed command from its variant to the operation it selects.
//! Shared changes, reviews and receipts live in the Linux host library.
//! This layer chooses which operation to request and how to report it.

use crate::{
    arguments::*, cluster, completion, console, diff, envelopes, focus, get, home, intents,
    locking, logs, media, model, navigate, player, rotation, shell, trust,
};
use std::path::PathBuf;

pub(crate) mod configuration;
pub(crate) mod identity;
mod inference;
mod installation;
pub(crate) mod release;
mod selection;

use configuration::apply;
use identity::{ceremony, credentials, made, project_add, project_ceremony, revocation, signer};
use installation::{install, install_over};
use release::{
    add_extensions, add_releases, pack, show_layers, stage, stamp, upgrade, upgrade_staged,
};
use selection::{node_add, node_list, use_node, use_organization};

pub(super) fn run(command: Command) -> Result<(), String> {
    match command {
        Command::Get {
            node,
            address,
            output: None,
        } => get::get(&node.endpoint(), address.as_ref()),
        Command::Get {
            node,
            address,
            output: Some(Output::Yaml),
        } => get::get_yaml(&node.endpoint(), address.as_ref()),
        Command::Get {
            node,
            address,
            output: Some(Output::Tree),
        } => get::get_tree(&node.endpoint(), address.as_ref()),
        Command::Get {
            node,
            address,
            output: Some(Output::Facets),
        } => get::get_facets(&node.endpoint(), address.as_ref()),
        Command::Get {
            node,
            address,
            output: Some(Output::Reference),
        } => get::get_reference(&node.endpoint(), address.as_ref()),
        Command::Get {
            node,
            address,
            output: Some(Output::Schema),
        } => get::get_schema(&node.endpoint(), address.as_ref()),
        Command::Navigate(question) => navigate::run(question),
        Command::Search(question) => navigate::search(question),
        Command::Fetch { node, address } => get::fetch(&node.endpoint(), address.as_ref()),
        Command::Focus {
            node,
            watch,
            address,
        } => focus::run(&node.endpoint(), &address, watch),
        Command::Console { node, level } => {
            console::run(&node.endpoint(), level).map_err(|err| err.to_string())
        }
        Command::Upgrade { node, release } => match release {
            Some(release) => {
                let endpoint = node.endpoint();
                upgrade(&endpoint, &home::release(&release))
            }
            None => upgrade_staged(&node.endpoint()),
        },
        Command::Stage { node, release } => {
            let endpoint = node.endpoint();
            stage(&endpoint, &home::release(&release))
        }
        Command::Verify { node } => trust::verify(&node.endpoint()),
        Command::Logs {
            node,
            follow,
            lines,
            program,
        } => logs::logs(&node.endpoint(), program.as_deref(), lines, follow),
        Command::Apply {
            node,
            signer,
            based_on,
            replace,
            output,
            yes,
            via,
            target,
        } => signer.credentials_for(&node).and_then(|signer| {
            // A name is an intent's or an envelope's, never both.
            if let intents::Target::Named(name) = &target
                && let Some(envelope) = envelopes::file(name)
            {
                if target.file().is_ok() {
                    return Err(format!(
                        "{name} is both an intent and an envelope: rename one of them"
                    ));
                }
                let signer = signer.ok_or(concat!(
                    "an envelope is signed: make your signer with ",
                    env!("CLI"),
                    " organization signer admin"
                ))?;
                return envelopes::apply(
                    &node.endpoint(),
                    &signer,
                    name,
                    &envelope,
                    output.as_deref(),
                    yes,
                    &cluster::via(&via)?,
                );
            }
            if !via.is_empty() {
                return Err(
                    "--via is where an envelope reaches its members: name an envelope".to_owned(),
                );
            }
            if output.is_some() {
                return Err(concat!(
                    "--output writes an envelope: name one from ~/.",
                    env!("CLI"),
                    "/envelopes"
                )
                .to_owned());
            }
            target.file().and_then(|file| {
                let text = std::fs::read_to_string(&file)
                    .map_err(|err| format!("{}: {err}", file.display()))?;
                config::parse(&text).map_err(|why| format!("{}: {why}", file.display()))?;
                apply(
                    &node.endpoint(),
                    signer.as_ref(),
                    based_on.as_deref(),
                    &text,
                    replace,
                )
            })
        }),
        Command::Delete {
            node,
            signer,
            document,
        } => signer.credentials_for(&node).and_then(|signer| {
            let deletion = config::Document::deletion(&host::address::document_on_node(
                &node.endpoint(),
                &document,
            )?)?;
            // The node takes deleting what isn't there as no change; a
            // person is told instead.
            let current = node
                .endpoint()
                .connect(None)
                .map_err(|err| err.to_string())?
                .config(Some(&deletion.namespace))
                .map_err(|err| err.to_string())?;
            if !config::parse(&current)?
                .iter()
                .any(|d| d.id() == deletion.id())
            {
                return Err(format!("{} isn't in the applied config", deletion.id()));
            }
            apply(
                &node.endpoint(),
                signer.as_ref(),
                None,
                &deletion.to_string(),
                false,
            )
        }),
        Command::Drill(Drill::Start {
            node,
            signer,
            seed,
            drill,
        }) => signer
            .credentials_for(&node)
            .and_then(|signer| player::start(&node.endpoint(), signer.as_ref(), &drill, seed)),
        Command::Drill(Drill::Stop { node, signer, yes }) => signer
            .credentials_for(&node)
            .and_then(|signer| player::stop(&node.endpoint(), signer.as_ref(), yes)),
        Command::Config(Config::Diff { node, from, to }) => diff::run(&node.endpoint(), from, to),
        Command::Config(Config::Sign {
            node,
            signer,
            yes,
            all,
        }) => signer
            .credentials_for(&node)
            .and_then(|signer| diff::sign(&node.endpoint(), signer.as_ref(), yes, all)),
        Command::Config(Config::Revert {
            node,
            signer,
            yes,
            change,
        }) => signer.credentials_for(&node).and_then(|signer| {
            diff::revert(
                &node.endpoint(),
                signer.as_ref(),
                change,
                yes,
                (
                    &mut std::io::stdout(),
                    &mut std::io::stderr(),
                    &mut std::io::stdin().lock(),
                ),
            )
            .map(drop)
        }),
        Command::Inference(Inference::Verify {
            node,
            signer,
            model,
            trace,
            sha256,
        }) => inference::verify(&node, &signer, &model, &trace, &sha256),
        Command::Model(Model::Chat {
            node,
            temperature,
            seed,
            tokens,
            model,
        }) => model::chat(
            &node.endpoint(),
            &model,
            &model::Options {
                temperature,
                seed: seed.unwrap_or_else(model::seed),
                tokens,
            },
            model::TOKEN,
        ),
        Command::Extension(Extension::Pack { dir, file }) => pack(&dir, file),
        Command::Extension(Extension::Add { files }) => add_extensions(&files),
        Command::Release(Release::Add { files }) => add_releases(&files),
        Command::Shell { node, signer } => signer
            .credentials_for(&node)
            .and_then(|signer| shell::Shell::new(node.endpoint(), signer).run()),
        Command::Cluster(Cluster::Candidates { node, all_nodes }) => {
            endpoints(&node, all_nodes).and_then(|nodes| cluster::candidates(&nodes))
        }
        Command::Cluster(Cluster::Admit {
            node,
            signer,
            all_nodes,
            yes,
            via,
            permit,
            id,
        }) => signer.credentials_for(&node).and_then(|signer| {
            let signer = signer.ok_or(concat!(
                "a Member document is signed: make your signer with ",
                env!("CLI"),
                " organization signer admin"
            ))?;
            let via = cluster::via(&via)?;
            cluster::admit(
                &endpoints(&node, all_nodes)?,
                &signer,
                &id,
                yes,
                &via,
                &permit,
            )
        }),
        Command::Unlock(sealed) => sealed.folder().and_then(|folder| locking::unlock(&folder)),
        Command::Lock(sealed) => sealed.folder().and_then(|folder| locking::lock(&folder)),
        Command::Project(Project::Seal) => {
            project_folder().and_then(|folder| locking::seal(&folder))
        }
        Command::Project(Project::Enroll) => {
            project_folder().and_then(|folder| locking::enroll(&folder))
        }
        Command::Project(Project::Unenroll { way, clear }) => {
            project_folder().and_then(|folder| locking::unenroll(&folder, way.as_deref(), clear))
        }
        Command::Organization(Organization::Seal(which)) => {
            home::ceremony(which.ceremony.as_deref())
                .and_then(|organization| locking::seal(&organization))
        }
        Command::Organization(Organization::Use { none, name }) => {
            use_organization(none, name.as_deref())
        }
        Command::Organization(Organization::Hold {
            terminal,
            organization,
        }) => locking::hold(&organization, terminal.as_deref()),
        Command::Organization(Organization::Enroll(which)) => {
            home::ceremony(which.ceremony.as_deref())
                .and_then(|organization| locking::enroll(&organization))
        }
        Command::Organization(Organization::Unenroll { which, way, clear }) => {
            home::ceremony(which.ceremony.as_deref())
                .and_then(|organization| locking::unenroll(&organization, way.as_deref(), clear))
        }
        Command::Organization(Organization::Keys { clear }) => locking::keys(clear.as_deref()),
        Command::Organization(Organization::Secrets(which)) => {
            home::ceremony(which.ceremony.as_deref()).map(|organization| {
                let kept = host::secrets::all(&organization);
                if kept.is_empty() {
                    println!("No node has handed anything out to this organization yet.");
                }
                for (node, record, text) in kept {
                    println!("{node}  {record}\n{}", text.trim_end());
                    println!();
                }
            })
        }
        Command::Media(Media::Write {
            ceremony,
            release,
            disk,
        }) => home::ceremony(ceremony.as_deref())
            .and_then(|dir| made(&dir))
            .and_then(|ceremony| {
                media::write(&ceremony, &home::release(&release), disk.as_deref())
            }),
        Command::Intents(Intents::Install) => intents::install(),
        Command::Completion(Completion::Install { shell }) => shell
            .map_or_else(completion::Shell::current, Ok)
            .and_then(completion::install),
        Command::Completion(Completion::Remove { shell }) => shell
            .map_or_else(completion::Shell::current, Ok)
            .and_then(completion::remove),
        Command::Organization(Organization::Ceremony {
            name,
            yubikey,
            project,
        }) => home::founding(name.as_deref())
            .and_then(|dir| ceremony(&dir, yubikey, project.as_deref())),
        Command::Project(Project::Ceremony { folder, yubikey }) => {
            project_ceremony(&folder.unwrap_or_else(home::project), yubikey)
        }
        Command::Project(Project::Add {
            source,
            root,
            replace,
        }) => project_add(&source, root.as_deref(), replace),
        Command::Release(Release::Stamp {
            ceremony,
            extensions,
            yes,
            generic,
            stamped,
        }) => home::ceremony(ceremony.as_deref()).and_then(|ceremony| {
            let generic = home::generic(&generic);
            let extensions: Vec<PathBuf> = extensions
                .iter()
                .map(|given| home::extension(given))
                .collect();
            // Named as the release says it is, then the organization.
            let stamped = match stamped {
                Some(stamped) => stamped,
                None => {
                    let organization = ceremony
                        .file_name()
                        .map(|name| name.to_string_lossy().into_owned())
                        .unwrap_or_default();
                    ceremony
                        .join("releases")
                        .join(host::stamp::named(&generic, Some(&organization))?)
                }
            };
            stamp(&ceremony, &extensions, yes, &generic, &stamped)
        }),
        Command::Release(Release::Show { release, node }) => match release {
            Some(given) => {
                let stamped = home::release(&given);
                let file = if stamped.exists() {
                    stamped
                } else {
                    home::generic(&given)
                };
                host::layers::of_file(&file)
            }
            None => host::layers::running(&node.endpoint()),
        }
        .map(|layers| show_layers(&layers)),
        Command::Node(Nodes::List) => node_list(),
        Command::Node(Nodes::Add { name, address }) => node_add(&address, name.as_deref()),
        Command::Node(Nodes::Remove { name }) => host::nodes::remove(&name).map(|full| {
            println!("{full} is off file");
        }),
        Command::Use { none, name } => use_node(none, name.as_deref()),
        Command::Node(Nodes::Install {
            ceremony,
            node: Some(node),
            size: _,
            state_size,
            config,
            signer,
            release,
            disk,
        }) => home::ceremony(ceremony.as_deref()).and_then(|ceremony| {
            install_over(
                &ceremony,
                &node,
                state_size,
                config.as_deref(),
                &signer,
                &home::release(&release),
                disk.as_deref().unwrap_or(std::path::Path::new("")),
            )
        }),
        Command::Node(Nodes::Install {
            ceremony,
            node: None,
            size,
            state_size,
            config,
            signer,
            release,
            disk,
        }) => home::ceremony(ceremony.as_deref()).and_then(|ceremony| {
            disk.ok_or_else(|| {
                "name the disk to install on: a file, made new, or a device".to_owned()
            })
            .and_then(|disk| {
                install(
                    &ceremony,
                    size,
                    state_size,
                    config.as_deref(),
                    &signer,
                    &home::release(&release),
                    &disk,
                )
            })
        }),
        Command::Organization(Organization::Signer {
            ceremony,
            permit,
            name,
            file,
        }) => home::ceremony(ceremony.as_deref()).and_then(|ceremony| {
            let file = file.unwrap_or_else(|| ceremony.join(format!("{name}.signer.pki")));
            signer(&ceremony, &name, &permit.0, &file)
        }),
        Command::Organization(Organization::Rotate {
            ceremony,
            nodes,
            yes,
            revoke_with,
            key,
        }) => home::ceremony(ceremony.as_deref()).and_then(|ceremony| {
            rotation::rotate(&ceremony, &key, &nodes, yes, revoke_with.as_deref())
        }),
        Command::Organization(Organization::Revoke { file, reason }) => {
            revocation(&file, reason.as_deref()).map(|document| print!("{document}"))
        }
        Command::Organization(Organization::Credentials {
            ceremony,
            permit,
            name,
            file,
        }) => home::ceremony(ceremony.as_deref()).and_then(|ceremony| {
            let file = file.unwrap_or_else(|| ceremony.join(format!("{name}.pki")));
            credentials(&ceremony, &permit.0, &name, &file)
        }),
    }
}
