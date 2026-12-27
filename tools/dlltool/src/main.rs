//! Stand-in for the `dlltool.exe` of Rust's self-contained Windows toolchain.
//!
//! The bundled one needs GNU `as`, which the toolchain doesn't include. rustc
//! only uses it to turn a list of function names into an import library, so
//! that is all this does, with the library rustc uses on other targets.

use ar_archive_writer::{COFFShortExport, MachineTypes, write_import_library};
use std::io::Cursor;

fn main() {
    let args: Vec<String> = std::env::args().collect();
    let value = |flag: &str| {
        let at = args.iter().position(|a| a == flag);
        at.and_then(|at| args.get(at + 1)).unwrap_or_else(|| panic!("missing {flag}")).clone()
    };
    // Each line after EXPORTS is `name` or `name @ordinal NONAME`.
    let definition = std::fs::read_to_string(value("-d")).unwrap();
    let exports: Vec<_> = definition
        .lines()
        .skip_while(|line| line.trim() != "EXPORTS")
        .skip(1)
        .filter_map(|line| {
            let mut words = line.split_whitespace();
            let name = words.next()?.trim_matches('"').to_string();
            let ordinal = words.next().map(|w| w.trim_start_matches('@').parse().unwrap());
            Some(COFFShortExport {
                name,
                ext_name: None,
                symbol_name: None,
                import_name: None,
                export_as: None,
                ordinal: ordinal.unwrap_or(0),
                noname: ordinal.is_some(),
                data: false,
                private: false,
                constant: false,
            })
        })
        .collect();
    let mut library = Cursor::new(Vec::new());
    write_import_library(&mut library, &value("-D"), &exports, MachineTypes::AMD64, true, false, &[]).unwrap();
    std::fs::write(value("-l"), library.into_inner()).unwrap();
}
