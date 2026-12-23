// SPDX-License-Identifier: MPL-2.0

//! The command vocabulary. Each variant names the inputs a command needs.
//! Clap builds help and shell completion from these same declarations.
//! Resolving a name selects an endpoint. Its owner checks the connection.

use crate::{completion, console::Level, envelopes, get, home, intents, logs};
use clap::{Args, Parser, Subcommand};
use clap_complete::ArgValueCompleter;
use host::endpoint::Endpoint;
use std::{ffi::OsStr, path::PathBuf, process};
use store::{Collection, client::navigation};

/// The node's command-line client.
#[derive(Debug, PartialEq, Parser)]
#[command(name = concat!(env!("CLI")), version, about)]
pub(super) struct Cli {
    #[command(subcommand)]
    pub(super) command: Command,
}

/// What the command line asks for.
#[derive(Debug, PartialEq, Subcommand)]
pub(super) enum Command {
    /// Print what the store keeps: its namespaces, a namespace's
    /// records, a type's, or one
    Get {
        #[command(flatten)]
        node: Node,
        #[arg(
            value_name = "NAMESPACE | TYPE[/ID]",
            value_parser = get::Address::parse,
            add = ArgValueCompleter::new(|current: &OsStr| get::complete(current, false)),
        )]
        address: Option<get::Address>,
        /// Print records as YAML, a permission tree, facets, a readable reference or generated schema YAML
        #[arg(short = 'o', long = "output", value_enum, value_name = "FORMAT")]
        output: Option<Output>,
    },
    /// Read one record, its schema or one page of relationships
    ///
    /// Start with `cli navigate why network/resolvable` to see what the
    /// network controller cites. Then choose one address to follow.
    #[command(subcommand)]
    Navigate(Navigate),
    /// Find literal phrases and fields in disclosed records or retained history
    Search(Search),
    /// Take what the node hands out once, such as
    /// trust.Recovery.v1.secret, its break-glass recovery phrase; list
    /// what is waiting without one
    Fetch {
        #[command(flatten)]
        node: Node,
        #[arg(
            value_name = "NAMESPACE | TYPE[/ID]",
            value_parser = get::Address::parse,
            add = ArgValueCompleter::new(|current: &OsStr| get::complete(current, true)),
        )]
        address: Option<get::Address>,
    },
    /// Apply intents from a file, `-` for standard input, or by name from
    /// ~/.cli/intents: config documents, each setting the one with its name
    /// and leaving the rest, or a reboot
    Apply {
        #[command(flatten)]
        node: Node,
        #[command(flatten)]
        signer: Signer,
        /// Link this change to its proposal by record address, <type>[/<id>]
        #[arg(long, value_name = "RECORD")]
        based_on: Option<String>,
        /// Make the file each namespace's whole config: what it leaves out
        /// of a namespace it names is deleted
        #[arg(long)]
        replace: bool,
        /// For an envelope: write it, signed, to FILE instead of sending it
        #[arg(long, value_name = "FILE")]
        output: Option<PathBuf>,
        /// For an envelope: sign and send it without asking first
        #[arg(long)]
        yes: bool,
        /// For an envelope: where cli reaches a member the cluster knows at
        /// another address, as through a port forward: ADDRESS=WHERE, once
        /// each
        #[arg(long, value_name = "ADDRESS=WHERE")]
        via: Vec<String>,
        /// A file of YAML documents, separated by ---, or an intent's name
        #[arg(
            value_name = "FILE | NAME",
            value_parser = intents::Target::parse,
            add = ArgValueCompleter::new(complete_target),
        )]
        target: intents::Target,
    },
    /// Delete a config document, such as network.Address.v1.configuration/static, or
    /// network.Hostname.v1.configuration for a kind without names
    Delete {
        #[command(flatten)]
        node: Node,
        #[command(flatten)]
        signer: Signer,
        /// The document, TYPE/NAME, or TYPE alone
        #[arg(value_name = "TYPE[/NAME]")]
        document: String,
    },
    /// Show the node live: its records as tables to move through, starting
    /// at NAMESPACE or TYPE, and what you may do to them
    Console {
        #[command(flatten)]
        node: Node,
        #[arg(value_name = "NAMESPACE | TYPE", value_parser = parse_level)]
        level: Option<Level>,
    },
    /// One record in all its facets and everything connected to it: what
    /// it points to, what points at it, its namespace's conditions and its
    /// history; once, or followed live with --watch. The console's Focus
    /// tab is the same, to walk from record to record
    Focus {
        #[command(flatten)]
        node: Node,
        /// Follow it: drawn again each time it, or anything connected to
        /// it, changes
        #[arg(long)]
        watch: bool,
        /// The type alone for the unnamed record or TYPE/ID for a named record
        #[arg(value_name = "TYPE[/ID]")]
        address: String,
    },
    /// Boot a release on the node, the one given or, without one, the one
    /// staged, and follow the reboot into it
    Upgrade {
        #[command(flatten)]
        node: Node,
        /// The stamped release: its name, as the organization filed it
        /// (releases/NAME.tar), or its file
        /// [default: the release staged on the node]
        release: Option<PathBuf>,
    },
    /// Attest the node and print every check its trust rests on, a line
    /// each; fails if any doesn't hold
    Verify {
        #[command(flatten)]
        node: Node,
    },
    /// Print what the node's programs logged, every program's merged in
    /// time order unless one is named; `dmesg` is the kernel's messages
    Logs {
        #[command(flatten)]
        node: Node,
        /// Keep printing each new line as it's written, until interrupted
        #[arg(short, long)]
        follow: bool,
        /// Only the last N lines kept, then any new ones [default: all]
        #[arg(
            short = 'n',
            long,
            value_name = "N",
            default_value_t = 0,
            hide_default_value = true
        )]
        lines: u32,
        /// The program, such as api, or dmesg for the kernel
        #[arg(add = ArgValueCompleter::new(logs::complete))]
        program: Option<String>,
    },
    /// Send a release to the node to keep staged, without booting it: what
    /// `upgrade` with no release boots later, such as in a maintenance window
    Stage {
        #[command(flatten)]
        node: Node,
        /// The stamped release: its name, as the organization filed it
        /// (releases/NAME.tar), or its file
        release: PathBuf,
    },
    /// Use the node's models
    #[command(subcommand)]
    Model(Model),
    /// Check the node's inference engines
    #[command(subcommand)]
    Inference(Inference),
    /// Walk the node's records as folders, with cd, ls, cat, edit, run and
    /// the rest: every line a call cli makes anyway, nothing run on the
    /// node
    Shell {
        #[command(flatten)]
        node: Node,
        #[command(flatten)]
        signer: Signer,
    },
    /// Grow the cluster: members propose the nodes they hear, you sign
    #[command(subcommand)]
    Cluster(Cluster),
    /// Pack images, of plugins and extensions, for an organization to add
    /// to a release when it stamps it
    #[command(subcommand)]
    Extension(Extension),
    /// Open a sealed organization, or with --project the project, for a while: your passphrase or its
    /// recovery key, once, then every command until cli lock, 30
    /// minutes with nothing asked of it, or this terminal closes
    Unlock(Sealed),
    /// Close a sealed organization, or the project, again
    Lock(Sealed),
    /// The organization's own folder: seal it into one encrypted file
    #[command(subcommand)]
    Organization(Organization),
    /// The project's own keys, its maintainer's: the root, and the release
    /// key that signs every release it builds
    #[command(subcommand)]
    Project(Project),
    /// Releases: stamp one for the organization
    #[command(subcommand)]
    Release(Release),
    /// Nodes: file one, list them, take one off file, or install one
    #[command(subcommand)]
    Node(Nodes),
    /// Keep a node in use, for the commands typed at this computer's
    /// terminals; with none named, say which is; --none for none
    Use {
        /// Put none in use
        #[arg(long, conflicts_with = "name")]
        none: bool,
        /// The node, as node list names it
        name: Option<String>,
    },
    /// Make install media: a USB stick a node boots in install mode from
    #[command(subcommand)]
    Media(Media),
    /// Look into the node's config history
    #[command(subcommand)]
    Config(Config),
    /// Practice on a node marked for it (node.Practice): break one thing
    /// on purpose, find it by hand, put the config back
    #[command(subcommand)]
    Drill(Drill),
    /// Keep intents to apply by name, in ~/.cli/intents
    #[command(subcommand)]
    Intents(Intents),
    /// Put tab completion in the shell, or take it out
    #[command(subcommand)]
    Completion(Completion),
}

/// Only a question about relationships can have a second page.
#[derive(Debug, PartialEq, Subcommand)]
pub(super) enum Navigate {
    /// Read the current contents of one record
    Get(Subject),
    /// Read the published schema for a record or collection
    Describe(Subject),
    /// See what a record or condition points to
    Links(Relationships),
    /// Find what points to a record, collection or condition
    References(Relationships),
    /// List the direct members a record declares
    Members(Relationships),
    /// Find published changes to this record, newest numbered change first
    History(Relationships),
    /// Follow evidence cited by a record or condition
    Why(Relationships),
}

#[derive(Debug, PartialEq, Args)]
pub(super) struct Search {
    #[command(flatten)]
    pub(super) node: Node,
    /// Case-sensitive literal substring of a scalar value
    pub(super) text: Option<String>,
    /// Which records to examine
    #[arg(long, default_value="live", value_parser=["live","history","both"])]
    pub(super) scope: String,
    /// Restrict history to this change
    #[arg(long)]
    pub(super) change: Option<u64>,
    /// Full namespace
    #[arg(long)]
    pub(super) namespace: Option<String>,
    /// Full type including version and facet
    #[arg(long = "type")]
    pub(super) kind: Option<String>,
    /// Exact record ID
    #[arg(long)]
    pub(super) id: Option<String>,
    /// Field name or full JSON Pointer path
    #[arg(long)]
    pub(super) field: Option<String>,
    /// Exact scalar value
    #[arg(long)]
    pub(super) value: Option<String>,
    /// Number of visible matches to skip
    #[arg(long, default_value_t = 0)]
    pub(super) skip: u64,
    /// Maximum locations to return
    #[arg(long,default_value_t=20,value_parser=clap::value_parser!(u32).range(1..=128))]
    pub(super) limit: u32,
}

#[derive(Debug, PartialEq, Args)]
pub(super) struct Subject {
    #[command(flatten)]
    pub(super) node: Node,
    /// Use TYPE[/ID] for a record, document:TYPE[/NAME] for a setting,
    /// TYPE/* for a collection or NAMESPACE/NAME for a condition
    #[arg(value_name = "ADDRESS", value_parser = navigation::parse)]
    pub(super) address: navigation::Point,
}

#[derive(Debug, PartialEq, Args)]
pub(super) struct Relationships {
    #[command(flatten)]
    pub(super) subject: Subject,
    /// Maximum number of relationships to show, from 1 to 128
    #[arg(long, value_name = "N", default_value_t = 16)]
    pub(super) limit: u32,
    /// Continue the same question with the token printed on its previous page
    #[arg(long, value_name = "TOKEN")]
    pub(super) after: Option<String>,
}

/// `cli config`.
#[derive(Debug, PartialEq, Subcommand)]
pub(super) enum Config {
    /// What changed: with no change named, the config and the node's state
    /// since the node was last marked good; with one, that change; with
    /// two, the config between them
    Diff {
        #[command(flatten)]
        node: Node,
        /// A change's number, as `get history.Change.v1.state` lists them
        from: Option<u64>,
        /// A later change's number
        to: Option<u64>,
    },
    /// Sign off config a break-glass apply left unsigned, as it is; it
    /// shows it and asks first
    Sign {
        #[command(flatten)]
        node: Node,
        #[command(flatten)]
        signer: Signer,
        /// Sign without asking
        #[arg(long)]
        yes: bool,
        /// Sign every namespace's applied config again, signed or not, as
        /// after a signer is replaced. The node takes only a signer its
        /// image's config CA issued: one from the same ceremony as the
        /// config it holds now; after a new ceremony, sign once the node
        /// runs an image stamped with it
        #[arg(long)]
        all: bool,
    },
    /// Put the config back as it was after a change, the newest the node
    /// was marked good at unless named, as a new change; it asks first
    Revert {
        #[command(flatten)]
        node: Node,
        #[command(flatten)]
        signer: Signer,
        /// Apply without asking
        #[arg(long)]
        yes: bool,
        /// A change's number
        change: Option<u64>,
    },
}

/// `cli drill`.
#[derive(Debug, PartialEq, Subcommand)]
pub(super) enum Drill {
    /// Break the one thing a drill file describes, picked by a seed, as
    /// one ordinary signed change, and wait until the node shows it; the
    /// node must be marked for practice and every condition must hold.
    /// Ctrl-C while it waits puts the config back
    Start {
        #[command(flatten)]
        node: Node,
        #[command(flatten)]
        signer: Signer,
        /// The seed that picks the wrong value, to give a drill again
        /// [default: one picked, and said]
        #[arg(long)]
        seed: Option<u64>,
        /// The drill file
        #[arg(value_name = "FILE")]
        drill: PathBuf,
    },
    /// Put the config back as it was when the drill started on this
    /// computer, as config revert does, asking first; then wait until
    /// every condition holds
    Stop {
        #[command(flatten)]
        node: Node,
        #[command(flatten)]
        signer: Signer,
        /// Apply without asking
        #[arg(long)]
        yes: bool,
    },
}

/// `cli intents`.
#[derive(Debug, PartialEq, Subcommand)]
pub(super) enum Intents {
    /// Put the reboot and shutdown intents in ~/.cli/intents,
    /// keeping any of yours by those names
    Install,
}

/// `cli inference`.
#[derive(Debug, PartialEq, Subcommand)]
pub(super) enum Inference {
    /// Compare CPU layers and scores and CUDA scores with a pinned Qwen4 or Nano reference
    Verify {
        #[command(flatten)]
        node: Node,
        #[command(flatten)]
        signer: Signer,
        /// A loaded GPU model, by its name in config
        model: String,
        /// Public HTTPS URL of the reference trace, recorded in history
        #[arg(long, value_name = "URL")]
        trace: String,
        /// SHA-256 of the trace from the independent exporter
        #[arg(long, value_name = "HEX")]
        sha256: String,
    },
}

/// `cli model`.
#[derive(Debug, PartialEq, Subcommand)]
pub(super) enum Model {
    /// Chat with a model the node has loaded, a line a turn
    Chat {
        #[command(flatten)]
        node: Node,
        /// How freely to pick tokens: 0 picks the likeliest each time, which
        /// small models repeat themselves with
        #[arg(long, default_value_t = 0.7, value_parser = temperature)]
        temperature: f32,
        /// The seed picking at random starts from, to have the same answers
        /// again [default: a new one each chat]
        #[arg(long)]
        seed: Option<u64>,
        /// The most tokens one answer takes; 0 leaves it to the node (512)
        #[arg(long, default_value_t = 0)]
        tokens: u32,
        /// The model, by its name in config
        model: String,
    },
}

/// `cli extension`.
#[derive(Debug, PartialEq, Subcommand)]
pub(super) enum Extension {
    /// Pack the image in DIR as one file, with a declaration for each
    /// program DIR/plugins holds, if any
    Pack {
        /// The image's folder, named as the image: the files it brings, as
        /// the node sees them under /extensions/NAME
        dir: PathBuf,
        /// Where to write it [default: NAME.tar, NAME being DIR's]
        file: Option<PathBuf>,
    },
    /// File packed images in this home (~/.cli/extensions/NAME.tar), for
    /// release stamp --extension NAME
    Add {
        /// Each image, as `cli extension pack` packed it: its file, or an
        /// http(s) URL to download it from
        #[arg(required = true)]
        files: Vec<String>,
    },
}

/// `cli release`.
#[derive(Debug, PartialEq, Subcommand)]
pub(super) enum Release {
    /// File generic releases in this home (~/.cli/releases), as their
    /// maintainer built them, for release stamp to find by name
    Add {
        /// Each release: its file, such as ouro-linux-spark-v0.1.0-arm64.tar,
        /// or an http(s) URL to download it from
        #[arg(required = true)]
        files: Vec<String>,
    },
    /// Stamp a generic release with the ceremony's trust anchors and the
    /// images it adds, and sign its boot image with its db key
    Stamp {
        /// The organization: its name in this home, or its folder
        /// [default: the node's, the one in use, or the only one]
        #[arg(long = "organization", value_name = "NAME")]
        ceremony: Option<String>,
        /// An image to add: its name, as extension add filed it, or its
        /// file; once for each. What each of its programs may do is shown
        /// first, to accept
        #[arg(long = "extension", value_name = "NAME")]
        extensions: Vec<PathBuf>,
        /// Add the images without asking
        #[arg(long)]
        yes: bool,
        /// The generic release: its name, as release add filed it (spark,
        /// the newest; spark-v0.1.0, that one), or its file
        generic: PathBuf,
        /// Where to write the stamped release [default: the organization's
        /// releases/, named as the release with the organization's name
        /// added, such as ouro-linux-spark-v0.1.0-arm64.haelan.tar]
        stamped: Option<PathBuf>,
    },
    /// Show what a release holds, in the layers it was made in, each with
    /// who signed it: base, what the project built; added, each image the
    /// organization added; stamped, its organization's stamp. Without a
    /// release, the one the node runs
    Show {
        /// The release: its file, or its name as release stamp or release
        /// add filed it
        release: Option<PathBuf>,
        #[command(flatten)]
        node: Node,
    },
}

/// `cli node`.
#[derive(Debug, PartialEq, Subcommand)]
pub(super) enum Nodes {
    /// The nodes filed in every organization here: name, organization,
    /// address, release and when their checks last held; * marks the one
    /// in use
    List,
    /// File the node answering at ADDRESS (HOST:PORT): whose it is, from
    /// which organization's credentials it takes; its name, its own
    /// hostname unless --name gives one; then attest it and pin its key
    Add {
        /// What to call it [default: its hostname]
        #[arg(long)]
        name: Option<String>,
        /// Where it answers, HOST:PORT
        address: String,
    },
    /// Take a node off file, and out of use if it was
    Remove {
        /// The node, as node list names it
        name: String,
    },
    /// Install a stamped release as a node on a disk, laid out for its board, with the node's identity;
    /// with --node, over the network, on a node in install mode, which writes its own disk
    Install {
        /// The organization: its name in this home, or its folder
        /// [default: the node's, the one in use, or the only one]
        #[arg(long = "organization", value_name = "NAME")]
        ceremony: Option<String>,
        /// A node in install mode, at the address its console shows: the
        /// release goes to it, once you approve the code it presents as the
        /// one its console shows, and DISK names one of its disks as its
        /// console lists them
        #[arg(long, value_name = "ADDRESS")]
        node: Option<String>,
        /// How large a disk to make, such as 8GiB: 768MiB or the least its board takes, unless given
        #[arg(long, value_parser = host::board::size)]
        size: Option<u64>,
        /// How large to make the node's state partition, its config and
        /// history, such as 2GiB: the size its board's file
        /// gives, unless given; at least 128MiB
        #[arg(long, value_parser = host::board::size)]
        state_size: Option<u64>,
        /// The node's first config, documents in a file, which the signer
        /// signs: unless given, loopback and eth0 with DHCP; with --node,
        /// loopback and the links the node says work, with DHCP
        #[arg(long)]
        config: Option<PathBuf>,
        #[command(flatten)]
        signer: Signer,
        /// The stamped release: its name, as the organization filed it
        /// (releases/NAME.tar), or its file
        release: PathBuf,
        /// Where the node's disk goes: a file, made new, or a device; with
        /// --node, one of the node's disks, by any name (nvme0n1,
        /// /dev/nvme0n1 or its by-id name), or left out to pick from a list
        disk: Option<PathBuf>,
    },
}

/// `cli project`.
#[derive(Debug, PartialEq, Subcommand)]
pub(super) enum Project {
    /// Found the project: its root, and the release key it certifies, which
    /// signs each release it builds; on software keys unless --yubikey; with
    /// one there, show its fingerprints
    Ceremony {
        /// Its folder [default: this home's project]
        folder: Option<PathBuf>,
        /// Make the project's root on the YubiKey plugged in, in a slot of
        /// its own, where it stays: its management key once, its PIN once,
        /// and a touch each time it signs
        #[arg(long)]
        yubikey: bool,
    },
    /// File a project someone else published, so an organization here
    /// trusts its releases, once its root certificate's SHA-256 is the one
    /// its maintainer gave you apart from the download
    Add {
        /// The project's public folder, as its ceremony wrote it: a folder
        /// here, or the web address its files are under
        source: String,
        /// The SHA-256 of its root certificate, as its maintainer gave it to
        /// you apart from the download and as a node shows its
        /// release-root: sha256: and lower-case hex [default: shown, and
        /// asked]
        #[arg(long, value_name = "SHA256")]
        root: Option<String>,
        /// File it in place of another project filed here before, or of
        /// whatever else its folder holds
        #[arg(long)]
        replace: bool,
    },
    /// Seal the project's private keys into one encrypted file that your
    /// passphrase or a recovery key, shown once, opens; its certificates
    /// stay beside it. cli unlock --project opens it
    Seal,
    /// Make the YubiKey plugged in a way into the unlocked project: cli
    /// makes a key on it, in a slot nothing else uses, and its PIN and a
    /// touch open the project from then on
    Enroll,
    /// Take a way into the project away, such as passphrase or "yubikey
    /// 1234567"; with none named, list them. The last one left stays
    Unenroll {
        way: Option<String>,
        /// Delete a YubiKey's key from the card too, which is plugged in
        /// (firmware 5.7 or later)
        #[arg(long)]
        clear: bool,
    },
}

/// Which organization a command is for.
#[derive(Debug, PartialEq, Args)]
pub(super) struct Which {
    /// The organization: its name in this home, or its folder
    /// [default: the one in use, or the only one]
    #[arg(long = "organization", value_name = "NAME")]
    pub(super) ceremony: Option<String>,
}

/// What `unlock` and `lock` are for: an organization, or the project.
#[derive(Debug, PartialEq, Args)]
pub(super) struct Sealed {
    #[command(flatten)]
    pub(super) which: Which,
    /// The project's keys, in place of an organization's
    #[arg(long, conflicts_with = "ceremony")]
    pub(super) project: bool,
}

impl Sealed {
    /// The folder: the project's, or the organization's.
    pub(super) fn folder(&self) -> Result<PathBuf, String> {
        match self.project {
            true => project_folder(),
            false => home::ceremony(self.which.ceremony.as_deref()),
        }
    }
}

/// The project's folder in this home, which must hold its ceremony.
pub(super) fn project_folder() -> Result<PathBuf, String> {
    let folder = home::project();
    if !folder.join("public/fingerprints").exists() {
        return Err(format!(
            concat!(
                "{} holds no project: ",
                env!("CLI"),
                " project ceremony founds one",
                "; a project someone else published is filed with ",
                env!("CLI"),
                " project add"
            ),
            folder.display()
        ));
    }
    Ok(folder)
}

/// `cli organization`.
#[derive(Debug, PartialEq, Subcommand)]
pub(super) enum Organization {
    /// Seal the organization's private keys, your credentials and signer,
    /// its nodes and what they handed out, into one encrypted file that
    /// your passphrase or a recovery key, shown once, opens; its
    /// certificates and releases stay beside it
    Seal(Which),
    /// Keep a sealed organization open, as cli unlock starts it
    #[command(hide = true)]
    Hold {
        /// The terminal it's held for: it closes when nothing runs on it
        #[arg(long)]
        terminal: Option<String>,
        organization: PathBuf,
    },
    /// Show what nodes handed out once, as cli kept it: each node's
    /// recovery phrase
    Secrets(Which),
    /// Make the YubiKey plugged in a way into the unlocked organization:
    /// cli makes a key on it, in a slot nothing else uses, and its PIN
    /// and a touch open the organization from then on
    Enroll(Which),
    /// Take a way in away, such as passphrase or "yubikey 1234567"; with
    /// none named, list them. The last one left stays
    Unenroll {
        #[command(flatten)]
        which: Which,
        way: Option<String>,
        /// Delete a YubiKey's key from the card too, which is plugged in
        /// (firmware 5.7 or later)
        #[arg(long)]
        clear: bool,
    },
    /// Keep an organization in use, for the commands typed at this
    /// computer that name none; with none named, say which is; --none for
    /// none
    Use {
        /// Put none in use
        #[arg(long, conflicts_with = "name")]
        none: bool,
        /// The organization, by its name in this home
        name: Option<String>,
    },
    /// List the keys on the plugged-in YubiKey's retired slots, and which
    /// organization each opens
    Keys {
        /// Delete the key in this slot, one no organization here uses
        #[arg(long, value_name = "SLOT")]
        clear: Option<String>,
    },
    /// Found an organization: its key ceremony, trusting a project's
    /// releases, on software keys unless --yubikey, then your credentials (admin, rwx) and your signer of
    /// config (admin, w), each unless it's there; with one there, show its
    /// fingerprints
    Ceremony {
        /// The organization: a name for it in this home, or its folder
        /// [default: the one in use, or the only one]
        name: Option<String>,
        /// Make the organization's root on the YubiKey plugged in, in a
        /// slot of its own, where it stays: its management key once, its
        /// PIN once, and a touch each time it signs
        #[arg(long)]
        yubikey: bool,
        /// The project whose releases it trusts: its folder, as its
        /// maintainer published it (public/project-root.crt and
        /// public/release.crt) [default: this home's project]
        #[arg(long, value_name = "FOLDER")]
        project: Option<PathBuf>,
    },
    /// Make the credentials NAME reaches nodes with, signed by the access CA
    Credentials {
        /// The organization: its name in this home, or its folder
        /// [default: the node's, the one in use, or the only one]
        #[arg(long = "organization", value_name = "NAME")]
        ceremony: Option<String>,
        /// What they permit, a list: letters of r (read), w (change config)
        /// and x (run an intent), then a reach, a namespace or one kind,
        /// such as rw:network or x:network.Reset; all for rwx; or a preset:
        /// network (r,w:network,x:network.Offer), inference
        /// (r,w:inference,x:inference.Generation), operations
        /// (r,x:node.Reboot,x:node.Shutdown,x:boot.Upgrade), admin (rwx,
        /// without secrets: give r:trust.Recovery by name for the phrase)
        #[arg(long, required = true, value_parser = permissions)]
        permit: Permissions,
        name: String,
        /// Where to write them [default: the organization's NAME.pki]
        file: Option<PathBuf>,
    },
    /// Make NAME a signer of config, its certificate issued by the config
    /// CA, which nodes stamped from the ceremony take applies from
    Signer {
        /// The organization: its name in this home, or its folder
        /// [default: the node's, the one in use, or the only one]
        #[arg(long = "organization", value_name = "NAME")]
        ceremony: Option<String>,
        /// What it may sign, a list: w for any config, or w with a reach,
        /// such as w:network or w:inference.Model; and x with an intent's
        /// kind for intents an envelope carries, such as x:boot.Upgrade
        #[arg(long, value_parser = permissions, default_value = "w")]
        permit: Permissions,
        name: String,
        /// Where to write it [default: the organization's NAME.signer.pki]
        file: Option<PathBuf>,
    },
    /// Replace a key on every node the organization knows, or those named:
    /// each is given the new one and refuses the old; run it again to reach
    /// the nodes it couldn't. KEY: admin (your credentials), signer (your
    /// signer of config) or recovery (each node's break-glass phrase, kept
    /// in the organization), so far
    Rotate {
        /// The organization: its name in this home, or its folder
        /// [default: the node's, the one in use, or the only one]
        #[arg(long = "organization", value_name = "NAME")]
        ceremony: Option<String>,
        /// Only the node at ADDRESS; once for each
        #[arg(long = "node", value_name = "ADDRESS")]
        nodes: Vec<String>,
        /// Rotate without showing the plan to agree to first
        #[arg(long)]
        yes: bool,
        /// The signer that signs each node's revocation of the old key,
        /// one holding w:trust [default: the new signer, or your signer]
        #[arg(long, value_name = "FILE")]
        revoke_with: Option<PathBuf>,
        /// The key to replace
        key: String,
    },
    /// Print the document that revokes a certificate, a person's
    /// credentials or a signer's, for cli apply: the API refuses the
    /// one, and nodes refuse config the other signs
    Revoke {
        /// Credentials or a signer (.pki), or a certificate (PEM)
        file: PathBuf,
        /// Why
        #[arg(long)]
        reason: Option<String>,
    },
}

/// How `get` prints records.
#[derive(Clone, Copy, Debug, PartialEq, Eq, clap::ValueEnum)]
pub(super) enum Output {
    /// Documents, as config is written
    Yaml,
    /// Each type, and who the node has seen may do what to it
    Tree,
    /// Visible types grouped by facet, with each type's own class and access
    Facets,
    /// Describe visible types, fields and permissions from the node's schemas
    Reference,
    /// Generated schema YAML for each visible type, without live values
    Schema,
}

/// `cli cluster`.
#[derive(Debug, PartialEq, Subcommand)]
pub(super) enum Cluster {
    /// The nodes members heard that aren't members, a line each: its
    /// fingerprint, name, address, tier and why
    Candidates {
        #[command(flatten)]
        node: Node,
        /// Ask every node the organization knows too, and merge
        #[arg(long)]
        all_nodes: bool,
    },
    /// Admit a candidate: cli attests it itself, shows what it runs
    /// and asks, then applies its Member document, signed, to every member
    /// and to it, and waits for each side to affirm the other
    Admit {
        #[command(flatten)]
        node: Node,
        #[command(flatten)]
        signer: Signer,
        /// Ask every node the organization knows too
        #[arg(long)]
        all_nodes: bool,
        /// Admit it without asking first
        #[arg(long)]
        yes: bool,
        /// Where cli reaches a node the cluster knows at another
        /// address, as through a port forward: ADDRESS=WHERE, once each
        #[arg(long, value_name = "ADDRESS=WHERE")]
        via: Vec<String>,
        /// A permission to grant the members' documents beyond what the
        /// cluster needs, such as r:inference.File to share models; once
        /// each, or several with commas
        #[arg(long, value_name = "PERMISSION", value_delimiter = ',')]
        permit: Vec<String>,
        /// The candidate, by its ID or its name, as cluster candidates
        /// lists it
        id: String,
    },
}

/// The node named, and with `all`, every node the organization knows.
pub(super) fn endpoints(node: &Node, all: bool) -> Result<Vec<Endpoint>, String> {
    let first = node.endpoint();
    let mut endpoints = vec![first.clone()];
    if all && let Some(organization) = home::organization() {
        for known in host::fleet::all(&organization) {
            if let Some(address) = known.get("address") {
                let endpoint = Endpoint::named(
                    address.to_owned(),
                    home::credentials(),
                    &organization,
                    &known.serial,
                )
                .map_err(|err| err.to_string())?;
                if !endpoints.contains(&endpoint) {
                    endpoints.push(endpoint);
                }
            }
        }
    }
    Ok(endpoints)
}

/// `cli media`.
#[derive(Debug, PartialEq, Subcommand)]
pub(super) enum Media {
    /// Erase a USB stick and write a stamped release's image to it, for a
    /// node to boot in install mode from, with the ceremony's public
    /// Secure Boot keys and the steps its board's firmware setup takes;
    /// it asks for the disk's name typed before it erases anything
    Write {
        /// The organization: its name in this home, or its folder
        /// [default: the node's, the one in use, or the only one]
        #[arg(long = "organization", value_name = "NAME")]
        ceremony: Option<String>,
        /// The stamped release: its name, as the organization filed it
        /// (releases/NAME.tar), or its file
        release: PathBuf,
        /// The stick, a whole external disk, such as disk4 [default: one
        /// picked from the external disks listed]
        disk: Option<String>,
    },
}

/// `cli completion`.
#[derive(Debug, PartialEq, Subcommand)]
pub(super) enum Completion {
    /// Put tab completion in SHELL, the one you log in with unless named;
    /// it starts in each new shell
    Install {
        #[arg(value_enum)]
        shell: Option<completion::Shell>,
    },
    /// Take tab completion out of SHELL
    Remove {
        #[arg(value_enum)]
        shell: Option<completion::Shell>,
    },
}

/// Who signs what is applied: nodes stamped from a ceremony with a config
/// CA take only config a signer it issued signed.
#[derive(Args, Debug, PartialEq)]
pub(super) struct Signer {
    /// The signer to sign config as, from cli organization signer
    #[arg(long = "signer", env = concat!(env!("CLI_VARIABLE"), "_SIGNER"))]
    pub(super) file: Option<PathBuf>,
}

impl Signer {
    /// The signer's credentials for a command that reaches `node`: its
    /// organization's signer, unless one is named.
    pub(super) fn credentials_for(
        &self,
        node: &Node,
    ) -> Result<Option<platform::pki::Credentials>, String> {
        node.choose_organization();
        self.credentials()
    }

    /// The signer's credentials, if one is named.
    pub(super) fn credentials(&self) -> Result<Option<platform::pki::Credentials>, String> {
        host::signer::credentials(self.file.as_deref())
    }
}

/// Where a node is, for every command that reaches one.
#[derive(Args, Debug, PartialEq)]
pub(super) struct Node {
    /// The node: its name, as `node list` shows it (NAME or
    /// ORGANIZATION/NAME), or, for one not filed, its API's HOST:PORT or a
    /// Unix socket's path [default: the node in use, at a terminal; else
    /// this computer's API]
    #[arg(long = "node", env = concat!(env!("CLI_VARIABLE"), "_NODE"))]
    pub(super) node: Option<String>,
    /// The credentials to reach an address with [default: the
    /// organization's admin.pki]
    #[arg(long, env = concat!(env!("CLI_VARIABLE"), "_CREDENTIALS"))]
    pub(super) credentials: Option<PathBuf>,
}

impl Node {
    /// The node the command line being completed names, from its
    /// `--node` and `--credentials`, or else the defaults.
    pub(super) fn completing() -> Endpoint {
        let args: Vec<String> = std::env::args().collect();
        let after = |flag: &str| {
            args.iter()
                .position(|arg| arg == flag)
                .and_then(|at| args.get(at + 1).cloned())
        };
        Node {
            node: after("--node"),
            credentials: after("--credentials")
                .or_else(|| std::env::var(concat!(env!("CLI_VARIABLE"), "_CREDENTIALS")).ok())
                .map(PathBuf::from),
        }
        .endpoint()
    }

    /// Puts the organization of the node this names, or else of the node
    /// in use, in use for the command, before anything is read of it,
    /// such as the signer: a filed node's own, when there are several.
    pub(super) fn choose_organization(&self) {
        host::signer::choose_organization(self.node.as_deref());
    }

    /// Where the node is, and the credentials to reach it with
    /// (`host::nodes::resolve`); a command can't go on without one.
    pub(super) fn endpoint(&self) -> Endpoint {
        host::nodes::resolve(self.node.as_deref(), self.credentials.clone()).unwrap_or_else(|why| {
            eprintln!("{}: {why}", host::NAME);
            process::exit(1);
        })
    }
}

/// Permissions, as `--permit` takes them.
#[derive(Clone, Debug, PartialEq)]
pub(super) struct Permissions(pub(super) Vec<String>);

/// Sets of permissions with a name, for the usual roles: what each holds,
/// as it held it before the letters. `admin` is everything but secrets:
/// one who should hold the recovery phrase is given `r:trust.Recovery` by
/// name.
const PRESETS: [(&str, &str); 4] = [
    ("network", "r,w:network,x:network.Offer"),
    ("inference", "r,w:inference,x:inference.Generation"),
    (
        "operations",
        "r,x:node.Reboot,x:node.Shutdown,x:boot.Upgrade",
    ),
    ("admin", "all"),
];

/// `--permit`'s list: permissions, letters of `r`, `w` and `x` then a reach
/// (`rw:network`, `x:network.Reset`), or the presets' names, each in place
/// of what it holds, once each.
pub(super) fn permissions(arg: &str) -> Result<Permissions, String> {
    let mut list: Vec<String> = Vec::new();
    for item in arg
        .split(',')
        .map(str::trim)
        .filter(|item| !item.is_empty())
    {
        let preset = PRESETS
            .iter()
            .find(|(name, _)| *name == item)
            .map(|(_, held)| *held)
            .unwrap_or(item);
        let items: Vec<String> = match preset {
            "all" => vec![platform::pki::ALL.to_owned()],
            held => held.split(',').map(String::from).collect(),
        };
        for permission in items {
            platform::pki::valid(&permission).map_err(|why| {
                format!(
                    "{why}; or all, or a preset: {}",
                    PRESETS.map(|(name, _)| name).join(", ")
                )
            })?;
            if !list.contains(&permission) {
                list.push(permission);
            }
        }
    }
    if list.is_empty() {
        return Err("which permissions?".to_owned());
    }
    Ok(Permissions(list))
}

fn temperature(arg: &str) -> Result<f32, String> {
    arg.parse()
        .ok()
        .filter(|t: &f32| t.is_finite() && *t >= 0.0)
        .ok_or_else(|| format!("{arg:?} isn't a temperature: a number from 0"))
}

/// Completes `apply`'s argument: the intents by name, then files.
fn complete_target(current: &OsStr) -> Vec<clap_complete::CompletionCandidate> {
    let typed = current.to_string_lossy();
    let mut names = intents::folder()
        .map(|dir| intents::names(&dir))
        .unwrap_or_default();
    names.extend(envelopes::names());
    names
        .into_iter()
        .filter(|name| name.starts_with(typed.as_ref()))
        .map(clap_complete::CompletionCandidate::new)
        .chain(clap_complete::engine::ValueCompleter::complete(
            &clap_complete::PathCompleter::file(),
            current,
        ))
        .collect()
}

/// Reads `<namespace>` or `<type>`.
fn parse_level(arg: &str) -> Result<Level, String> {
    if arg.is_empty() || arg.contains('/') {
        return Err(format!(
            "{arg:?} is not <namespace> or <type>, such as network or network.Link.v1.configuration"
        ));
    }
    if !arg.contains('.') || store::names::is_namespace(arg) && !arg.ends_with(".schema") {
        return Ok(Level::Namespace(arg.to_owned()));
    }
    // Preserve an explicit facet when entering the console directly.
    let r#type = store::names::described(arg);
    let namespace = store::names::namespace(r#type);
    Ok(Level::Type(Collection::new(namespace, r#type)))
}
