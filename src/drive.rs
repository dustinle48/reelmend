//! The computer's drives, and which of them a folder is on. Nothing here reads
//! what a drive holds.

use std::fs::OpenOptions;
use std::io;
use std::os::windows::fs::OpenOptionsExt;
use std::os::windows::io::AsRawHandle;
use std::path::Path;
use windows::Win32::Foundation::{ERROR_NOT_READY, ERROR_PATH_NOT_FOUND, HANDLE};
use windows::Win32::Storage::FileSystem::{
    FILE_FLAG_BACKUP_SEMANTICS, GetFinalPathNameByHandleW, GetLogicalDrives, GetVolumeInformationW,
    GetVolumeNameForVolumeMountPointW, VOLUME_NAME_GUID,
};
use windows::Win32::System::Diagnostics::Debug::{SEM_FAILCRITICALERRORS, SetThreadErrorMode};
use windows::core::HSTRING;

/// The longest path Windows can return.
const LONGEST_PATH: usize = 1 << 15;

#[derive(Clone, Debug, PartialEq)]
pub struct Drive {
    letter: char,
    label: String,
    /// `\\?\Volume{…}\`. Stays the same when the letter changes.
    volume: String,
}

impl Drive {
    /// Leaves out network drives and empty card readers.
    pub fn list() -> Vec<Self> {
        // Otherwise Windows may ask for a disk to be put into an empty reader.
        let _ = unsafe { SetThreadErrorMode(SEM_FAILCRITICALERRORS, None) };
        let present = unsafe { GetLogicalDrives() };
        ('A'..='Z')
            .enumerate()
            .filter(|(n, _)| present & (1 << n) != 0)
            .filter_map(|(_, letter)| Self::at(letter))
            .collect()
    }

    fn at(letter: char) -> Option<Self> {
        let root = HSTRING::from(format!("{letter}:\\"));
        let mut volume = [0; 64];
        unsafe { GetVolumeNameForVolumeMountPointW(&root, &mut volume) }.ok()?;
        let mut label = [0; 261];
        match unsafe { GetVolumeInformationW(&root, Some(&mut label), None, None, None, None) } {
            Err(e) if e.code() == ERROR_NOT_READY.to_hresult() => return None,
            // Damaged or unformatted, which makes it a likely one to choose.
            Err(_) => label = [0; 261],
            Ok(()) => {}
        }
        Some(Self {
            letter,
            label: text(&label),
            volume: text(&volume),
        })
    }

    pub fn name(&self) -> String {
        if self.label.is_empty() {
            format!("{}:", self.letter)
        } else {
            format!("{}: ({})", self.letter, self.label)
        }
    }

    /// Whether files saved in `folder` end up on this drive, also when the
    /// folder is a link to it.
    pub fn holds(&self, folder: &Path) -> io::Result<bool> {
        let folder = OpenOptions::new()
            .access_mode(0)
            .custom_flags(FILE_FLAG_BACKUP_SEMANTICS.0)
            .open(folder)?;
        let mut path = vec![0; LONGEST_PATH];
        let handle = HANDLE(folder.as_raw_handle());
        if unsafe { GetFinalPathNameByHandleW(handle, &mut path, VOLUME_NAME_GUID) } == 0 {
            let error = io::Error::last_os_error();
            // The folder is open, so it exists: it's on the network.
            return match error.raw_os_error() {
                Some(code) if code == ERROR_PATH_NOT_FOUND.0 as i32 => Ok(false),
                _ => Err(error),
            };
        }
        Ok(text(&path).starts_with(&self.volume))
    }
}

fn text(buffer: &[u16]) -> String {
    let end = buffer.iter().position(|&c| c == 0);
    String::from_utf16_lossy(&buffer[..end.unwrap_or(buffer.len())])
}
