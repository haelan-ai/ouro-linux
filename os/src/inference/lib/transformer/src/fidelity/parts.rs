// SPDX-License-Identifier: MPL-2.0

//! A logical GGUF with each range confined to the file that declared it.

use std::{
    collections::HashSet,
    fs::File,
    io::{BufReader, Read, Seek, SeekFrom},
    ops::Range,
    os::unix::fs::FileExt,
    path::PathBuf,
    sync::Arc,
};

use crate::hybrid::Storage;
use gguf::Header;

use super::Result;

#[derive(Clone)]
pub struct Parts {
    files: Arc<[(Range<usize>, File, u64)]>,
    pub length: usize,
}

impl Parts {
    pub fn open(paths: &[PathBuf]) -> Result<(Header, Self)> {
        let mut inputs = Vec::new();
        for path in paths {
            let file = File::open(path)?;
            let len = file.metadata()?.len();
            inputs.push((file, 0, len));
        }
        Self::extents(inputs)
    }

    /// Handles must have independent file positions while reading the headers.
    pub fn extents(inputs: Vec<(File, u64, u64)>) -> Result<(Header, Self)> {
        let mut files = Vec::new();
        let mut headers = Vec::new();
        let mut length = 0usize;
        let mut names = HashSet::new();
        for (mut file, offset, len) in inputs {
            offset.checked_add(len).ok_or("part offset overflow")?;
            file.seek(SeekFrom::Start(offset))?;
            let header = gguf::read(BufReader::new((&file).take(len)))?;
            if header.data > len {
                return Err("truncated model header".into());
            }
            for t in &header.tensors {
                if !names.insert(t.name.clone()) {
                    return Err(format!("duplicate tensor {}", t.name).into());
                }
                let end = header
                    .data
                    .checked_add(t.offset)
                    .and_then(|at| at.checked_add(t.size()?));
                if !matches!(end, Some(end) if end <= len) {
                    return Err(format!("{} does not fit in its part", t.name).into());
                }
            }
            let start = length;
            length = start
                .checked_add(usize::try_from(len)?)
                .ok_or("model too large")?;
            files.push((start..length, file, offset));
            headers.push((header, len));
        }
        for (header, _) in &headers {
            if let Some(count) = header.get("split.tensors.count")
                && count.as_u64() != Some(names.len() as u64)
            {
                return Err("incomplete split tensor table".into());
            }
        }
        let header = gguf::ordered_parts(headers)?;
        if files.len() > 1 && !crate::hybrid::is(&header) {
            return Err("split qualification requires a hybrid model".into());
        }
        Ok((
            header,
            Self {
                files: files.into(),
                length,
            },
        ))
    }

    pub fn nano_cpu(&self, threads: usize) -> Result<crate::nemochonk::Cpu<File>> {
        match &self.files[..] {
            [(range, file, offset)] => Ok(crate::nemochonk::Cpu::extent(
                file.try_clone()?,
                *offset,
                range.len(),
                threads,
            )),
            _ => Err("expected one weight file".into()),
        }
    }
}

impl Storage for Parts {
    fn read(&self, range: Range<usize>) -> gguf::Result<Vec<u8>> {
        let (part, file, offset) = self
            .files
            .iter()
            .find(|(r, _, _)| super::verdict::contains(r.start, r.end, range.start, range.end))
            .ok_or(gguf::Error::Size)?;
        let mut bytes = vec![0; range.len()];
        file.read_exact_at(&mut bytes, offset + (range.start - part.start) as u64)?;
        Ok(bytes)
    }
}
