#![cfg_attr(windows, windows_subsystem = "windows")]

use pinyin_engine::worker_protocol::{receive, send, Request, Response};
use pinyin_engine::{Engine, KeyResult};
use std::io;

fn main() -> io::Result<()> {
    if std::env::args().nth(1).as_deref() != Some("--stdio-v1") {
        return Ok(());
    }
    let mut input = io::stdin().lock();
    let mut output = io::stdout().lock();
    let mut engine = None;
    while let Some(request) = receive(&mut input)? {
        let result = match request {
            Request::BeginSession {
                entries,
                settings,
                frequencies,
            } => {
                let mut session = match entries {
                    Some(entries) => Engine::load_with_entries(entries)?,
                    None => started(&mut engine)?.new_session(),
                };
                session.set_settings(settings);
                session.restore_frequencies(frequencies);
                current_view(engine.insert(session))
            }
            Request::Key(event) => started(&mut engine)?.handle_key(event),
            Request::Configure {
                settings,
                frequencies,
            } => {
                let active = started(&mut engine)?;
                active.set_settings(settings);
                active.restore_frequencies(frequencies);
                current_view(active)
            }
        };
        let active = started(&mut engine)?;
        let response = Response {
            corrected: (0..result.preedit.candidates.len())
                .filter(|&index| active.corrected_spelling(index).is_some())
                .collect(),
            result,
            settings: active.settings().clone(),
            rare_active: active.rare_active(),
            commit_info: active.take_commit_info(),
        };
        send(&mut output, &response)?;
    }
    Ok(())
}

fn started(engine: &mut Option<Engine>) -> io::Result<&mut Engine> {
    engine
        .as_mut()
        .ok_or_else(|| io::Error::new(io::ErrorKind::InvalidData, "Worker has not started"))
}

fn current_view(engine: &Engine) -> KeyResult {
    KeyResult {
        handled: false,
        commit: None,
        preedit: engine.preedit(),
    }
}
