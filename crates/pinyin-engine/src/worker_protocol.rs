//! Version 1 of the private stdio protocol between a TSF host and its worker.
use crate::{CommitInfo, Entry, FrequencySnapshot, KeyEvent, KeyResult, Settings};
use serde::{de::DeserializeOwned, Deserialize, Serialize};
use std::io::{self, Read, Write};

const MAX_FRAME_BYTES: usize = 64 * 1024 * 1024;

#[derive(Deserialize, Serialize)]
pub enum Request {
    BeginSession {
        /// A reused worker keeps its matcher when the account's entries are unchanged.
        entries: Option<Vec<Entry>>,
        settings: Settings,
        frequencies: FrequencySnapshot,
    },
    Configure {
        settings: Settings,
        frequencies: FrequencySnapshot,
    },
    Key(KeyEvent),
}

#[derive(Deserialize, Serialize)]
pub struct Response {
    pub result: KeyResult,
    pub settings: Settings,
    pub rare_active: bool,
    pub corrected: Vec<usize>,
    pub commit_info: Option<CommitInfo>,
}

pub fn receive<T: DeserializeOwned>(reader: &mut impl Read) -> io::Result<Option<T>> {
    let mut length = [0; 4];
    if reader.read(&mut length[..1])? == 0 {
        return Ok(None);
    }
    reader.read_exact(&mut length[1..])?;
    let length = u32::from_le_bytes(length) as usize;
    if length > MAX_FRAME_BYTES {
        return Err(io::Error::new(
            io::ErrorKind::InvalidData,
            "Worker frame too large",
        ));
    }
    let mut frame = vec![0; length];
    reader.read_exact(&mut frame)?;
    Ok(Some(serde_json::from_slice(&frame)?))
}

pub fn send<T: Serialize>(writer: &mut impl Write, message: &T) -> io::Result<()> {
    let frame = serde_json::to_vec(message)?;
    if frame.len() > MAX_FRAME_BYTES {
        return Err(io::Error::new(
            io::ErrorKind::InvalidData,
            "Worker frame too large",
        ));
    }
    writer.write_all(&(frame.len() as u32).to_le_bytes())?;
    writer.write_all(&frame)?;
    writer.flush()
}
