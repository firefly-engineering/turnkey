//! The generator command each rule's target was last generated with
//!
//! A change of flake options can change a generator's arguments and touch no
//! source file, which modification times can't show. So each checkout keeps
//! an untracked record of the commands, and a rule whose command differs
//! from its record is stale.

use std::collections::BTreeMap;
use std::path::Path;

use anyhow::{Context, Result};

/// Where the record is, relative to the project root
pub const PATH: &str = ".turnkey/sync-generators.toml";

/// Each rule's generator command, by rule name
type Commands = BTreeMap<String, Vec<String>>;

fn load(root: &Path) -> Result<Commands> {
    let content = match std::fs::read_to_string(root.join(PATH)) {
        Ok(content) => content,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(Commands::new()),
        Err(e) => return Err(anyhow::Error::new(e).context(format!("read {PATH}"))),
    };
    toml::from_str(&content).with_context(|| format!("parse {PATH}"))
}

/// The command recorded for the rule named name, if any
pub fn get(root: &Path, name: &str) -> Result<Option<Vec<String>>> {
    Ok(load(root)?.remove(name))
}

/// Records command for the rule named name
pub fn set(root: &Path, name: &str, command: &[String]) -> Result<()> {
    let mut commands = load(root)?;
    commands.insert(name.to_owned(), command.to_vec());
    let path = root.join(PATH);
    // Written aside and renamed, so a concurrent tk never reads half a file
    let aside = path.with_extension(format!("toml.{}", std::process::id()));
    let write = || -> Result<()> {
        std::fs::create_dir_all(path.parent().expect("PATH has a directory"))?;
        std::fs::write(&aside, toml::to_string(&commands)?)?;
        std::fs::rename(&aside, &path)?;
        Ok(())
    };
    write().with_context(|| format!("write {PATH}"))
}
