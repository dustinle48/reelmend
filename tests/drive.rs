use reelmend::drive::Drive;
use std::path::Path;

const PROJECT: &str = env!("CARGO_MANIFEST_DIR");

#[test]
fn a_folder_is_on_one_drive() {
    let drives = Drive::list();
    let holding: Vec<_> = drives
        .iter()
        .filter(|d| d.holds(Path::new(PROJECT)).unwrap())
        .collect();
    assert_eq!(holding.len(), 1, "{drives:?}");
    let letter = PROJECT[..2].to_uppercase();
    assert!(holding[0].name().starts_with(&letter), "{holding:?}");
}

#[test]
fn a_missing_folder_is_reported() {
    let missing = Path::new(PROJECT).join("target/no such folder");
    let error = Drive::list()[0].holds(&missing).unwrap_err();
    assert_eq!(error.kind(), std::io::ErrorKind::NotFound);
}
