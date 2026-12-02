use crate::{ExtractError, corrupt};
use std::sync::mpsc;
use std::time::Duration;

const TIMEOUT: Duration = Duration::from_secs(30);

/// PDF text via `pdf-extract`. Runs on a helper thread with a timeout and panic guard,
/// because malformed PDFs can panic or loop. A timed-out thread is abandoned (it only
/// holds an in-memory copy of the bytes).
pub fn extract(data: &[u8]) -> Result<String, ExtractError> {
    let bytes = data.to_vec();
    let (tx, rx) = mpsc::channel();
    std::thread::Builder::new()
        .name("pdf-extract".into())
        .spawn(move || {
            let r = std::panic::catch_unwind(|| pdf_extract::extract_text_from_mem(&bytes));
            let _ = tx.send(r);
        })
        .map_err(corrupt)?;
    match rx.recv_timeout(TIMEOUT) {
        Ok(Ok(Ok(text))) => Ok(text),
        Ok(Ok(Err(e))) => Err(corrupt(e)),
        Ok(Err(_)) => Err(ExtractError::Corrupt("PDF parser panicked".into())),
        Err(_) => Err(ExtractError::Timeout),
    }
}
