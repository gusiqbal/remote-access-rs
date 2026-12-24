use anyhow::{Context, Result};
use ra_protocol::DisplayDesc;
use scrap::{Capturer, Display};
use std::time::{Duration, Instant};
use tracing::debug;

/// Screen capturer that grabs frames as BGRA pixel data.
pub struct ScreenCapture {
    capturer: Capturer,
    width: u32,
    height: u32,
    display_index: usize,
}

impl ScreenCapture {
    pub fn new(display_index: usize) -> Result<Self> {
        let displays = Display::all().context("failed to enumerate displays")?;
        let display = displays
            .into_iter()
            .nth(display_index)
            .context("display not found")?;
        let width = display.width() as u32;
        let height = display.height() as u32;
        let capturer = Capturer::new(display).context("failed to create capturer")?;
        debug!("Capturing display {} ({}x{})", display_index, width, height);
        Ok(Self {
            capturer,
            width,
            height,
            display_index,
        })
    }

    pub fn width(&self) -> u32 {
        self.width
    }

    pub fn height(&self) -> u32 {
        self.height
    }

    /// Grab one frame. Returns BGRA pixel data, or None if the frame wasn't ready.
    pub fn grab(&mut self) -> Result<Option<Vec<u8>>> {
        match self.capturer.frame() {
            Ok(frame) => {
                let data = frame.to_vec();
                Ok(Some(data))
            }
            Err(e) if e.kind() == std::io::ErrorKind::WouldBlock => Ok(None),
            Err(e) => Err(e.into()),
        }
    }

    /// Grab with retry, waiting up to `timeout` for a frame.
    pub fn grab_wait(&mut self, timeout: Duration) -> Result<Option<Vec<u8>>> {
        let deadline = Instant::now() + timeout;
        loop {
            if let Some(frame) = self.grab()? {
                return Ok(Some(frame));
            }
            if Instant::now() >= deadline {
                return Ok(None);
            }
            std::thread::sleep(Duration::from_millis(1));
        }
    }
}

/// List available displays.
pub fn list_displays() -> Result<Vec<DisplayDesc>> {
    let displays = Display::all().context("failed to enumerate displays")?;
    Ok(displays
        .iter()
        .enumerate()
        .map(|(i, d)| DisplayDesc {
            index: i as u32,
            name: format!("Display {}", i),
            width: d.width() as u32,
            height: d.height() as u32,
            is_primary: i == 0,
        })
        .collect())
}
