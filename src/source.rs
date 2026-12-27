//! Where the bytes come from. Everything that judges footage goes through
//! [`Reader`], so it works the same on a file or, later, on a whole drive.

use std::fs::File;
use std::io;
use std::os::windows::fs::FileExt;

pub trait Source: Send + Sync {
    fn size(&self) -> u64;
    /// Reads up to `buffer.len()` bytes; fewer only at the end.
    fn read_at(&self, position: u64, buffer: &mut [u8]) -> io::Result<usize>;
}

pub struct FileSource {
    file: File,
    size: u64,
}

impl FileSource {
    pub fn open(path: &std::path::Path) -> io::Result<Self> {
        let file = File::open(path)?;
        let size = file.metadata()?.len();
        Ok(Self { file, size })
    }
}

impl Source for FileSource {
    fn size(&self) -> u64 {
        self.size
    }

    fn read_at(&self, position: u64, buffer: &mut [u8]) -> io::Result<usize> {
        let mut done = 0;
        while done < buffer.len() {
            match self
                .file
                .seek_read(&mut buffer[done..], position + done as u64)?
            {
                0 => break,
                n => done += n,
            }
        }
        Ok(done)
    }
}

/// Reads a source through a window, so large files never have to fit in memory.
pub struct Reader<'a> {
    source: &'a dyn Source,
    window: Vec<u8>,
    start: u64,
}

const WINDOW: usize = 1 << 20;

impl<'a> Reader<'a> {
    pub fn new(source: &'a dyn Source) -> Self {
        Self {
            source,
            window: Vec::new(),
            start: 0,
        }
    }

    pub fn size(&self) -> u64 {
        self.source.size()
    }

    /// The bytes at `position`, or `None` if they reach past the end.
    pub fn bytes(&mut self, position: u64, length: usize) -> io::Result<Option<&[u8]>> {
        if position
            .checked_add(length as u64)
            .is_none_or(|end| end > self.size())
        {
            return Ok(None);
        }
        let end = self.start + self.window.len() as u64;
        if position < self.start || position + length as u64 > end {
            self.window.resize(length.max(WINDOW), 0);
            let read = self.source.read_at(position, &mut self.window)?;
            self.window.truncate(read);
            self.start = position;
            if read < length {
                return Err(io::ErrorKind::UnexpectedEof.into());
            }
        }
        let at = (position - self.start) as usize;
        Ok(Some(&self.window[at..at + length]))
    }

    /// Up to `length` bytes at `position`, fewer near the end.
    pub fn up_to(&mut self, position: u64, length: usize) -> io::Result<&[u8]> {
        let left = self.size().saturating_sub(position);
        let length = length.min(left.min(usize::MAX as u64) as usize);
        Ok(self
            .bytes(position.min(self.size()), length)?
            .unwrap_or(&[]))
    }
}
