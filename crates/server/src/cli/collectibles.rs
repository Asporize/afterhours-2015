// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

//! Offline test-account completion for exercising the real menu and parts inbox.
use nfs_content::{Kind, Options, assets::AssetIndex};
use nfs_services::{collectibles, item_content::ItemContent};
use nfs_storage::{SqliteRepository, Timestamp};
use std::{ffi::OsString, path::Path, process::ExitCode};
const USAGE: &str =
    "Usage: nfs-server collectibles <game-dir> <data-dir> <local-account-hex> <installed-spot-id>";
pub(super) fn main(args: impl Iterator<Item = OsString>) -> ExitCode {
    let args: Vec<_> = args.collect();
    if args.len() == 1 && args[0] == "--help" {
        println!("{USAGE}");
        return ExitCode::SUCCESS;
    }
    let [game, data, account, spot] = args.as_slice() else {
        eprintln!("{USAGE}");
        return ExitCode::from(2);
    };
    match run(Path::new(game), Path::new(data), account, spot) {
        Ok(changed) => {
            println!("{}", serde_json::json!({"newly_collected":changed}));
            ExitCode::SUCCESS
        }
        Err(err) => {
            eprintln!("collectibles: {err}");
            ExitCode::FAILURE
        }
    }
}
fn run(
    game: &Path,
    data: &Path,
    account: &OsString,
    spot: &OsString,
) -> Result<bool, Box<dyn std::error::Error>> {
    let account = super::account(account.to_str().ok_or("invalid account")?)?;
    let data = std::path::absolute(data)?;
    let directory = data.join("artifacts/account");
    let cache = data.join("artifacts/content");
    crate::local_setup::validate_paths(&directory, game)?;
    crate::local_setup::validate_paths(&cache, game)?;
    let repository = SqliteRepository::open_existing_directory(&directory)?;
    if !repository.path(account).is_file() {
        return Err("existing local account required".into());
    }
    let options = Options::default();
    let mut index = AssetIndex::open(game, &options)?;
    let roster = index.collectible_spots()?;
    let spot = roster
        .get(spot.to_str().ok_or("invalid spot")?)
        .ok_or("unknown collectible spot")?;
    let prepared = nfs_content::prepare(game, &cache, &options)?;
    let content = ItemContent::load(&prepared.path(Kind::ItemContent))?;
    let catalog = content.inventory().ok_or("missing inventory catalog")?;
    let _lease = repository.writer_lease(account)?;
    let now = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH)?;
    Ok(collectibles::complete(
        &repository,
        account,
        catalog,
        *spot,
        Timestamp(now.as_millis().try_into()?),
    )?)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn refuses_installation_and_missing_account_without_writing() {
        let root = std::env::temp_dir().join(format!(
            "afterhours-collectibles-cli-{}",
            std::process::id()
        ));
        let game = root.join("Game");
        let data = root.join("data");
        std::fs::create_dir_all(&game).unwrap();
        let account = OsString::from("00000000000000000000000000000001");
        let spot = OsString::from("fixture");
        let error = run(&game, &game, &account, &spot).unwrap_err();
        assert!(error.to_string().contains("outside the installation"));
        assert!(!game.join("artifacts").exists());
        assert!(run(&game, &data, &account, &spot).is_err());
        assert!(!data.exists());
        std::fs::remove_dir_all(root).unwrap();
    }
}
