use anyhow::Result;
use arboard::Clipboard;
use ra_protocol::ClipboardData;
use std::sync::Mutex;
use tracing::debug;

/// Clipboard sync helper.
pub struct ClipboardSync {
    clipboard: Mutex<Clipboard>,
    last_content: Mutex<String>,
}

impl ClipboardSync {
    pub fn new() -> Result<Self> {
        let clipboard = Clipboard::new().map_err(|e| anyhow::anyhow!("clipboard init: {}", e))?;
        Ok(Self {
            clipboard: Mutex::new(clipboard),
            last_content: Mutex::new(String::new()),
        })
    }

    /// Check if clipboard content changed, return new content if so.
    pub fn poll_changes(&self) -> Result<Option<ClipboardData>> {
        let mut cb = self.clipboard.lock().unwrap();
        match cb.get_text() {
            Ok(text) => {
                let mut last = self.last_content.lock().unwrap();
                if text != *last {
                    *last = text.clone();
                    Ok(Some(ClipboardData {
                        text: Some(text),
                        timestamp: std::time::SystemTime::now()
                            .duration_since(std::time::UNIX_EPOCH)
                            .unwrap_or_default()
                            .as_millis() as u64,
                    }))
                } else {
                    Ok(None)
                }
            }
            Err(_) => Ok(None),
        }
    }

    /// Set clipboard content from remote.
    pub fn set_content(&self, data: &ClipboardData) -> Result<()> {
        if let Some(text) = &data.text {
            let mut cb = self.clipboard.lock().unwrap();
            cb.set_text(text).map_err(|e| anyhow::anyhow!("clipboard set: {}", e))?;
            let mut last = self.last_content.lock().unwrap();
            *last = text.clone();
            debug!("Clipboard synced from remote ({} chars)", text.len());
        }
        Ok(())
    }
}
