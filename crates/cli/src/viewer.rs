use minifb::{Key, MouseButton, MouseMode, Window, WindowOptions};
use ra_client::{FrameReceiver, FrameStats};
use ra_protocol::*;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use tokio::sync::mpsc;

struct FrameBuffer {
    buf: Vec<u32>,
    width: usize,
    height: usize,
    dirty: bool,
    stats: Option<FrameStats>,
}

pub struct WindowedReceiver {
    frame: Arc<Mutex<FrameBuffer>>,
    connected: Arc<AtomicBool>,
}

impl WindowedReceiver {
    pub fn new(width: usize, height: usize) -> Self {
        Self {
            frame: Arc::new(Mutex::new(FrameBuffer {
                buf: vec![0; width * height],
                width,
                height,
                dirty: false,
                stats: None,
            })),
            connected: Arc::new(AtomicBool::new(true)),
        }
    }
}

impl FrameReceiver for WindowedReceiver {
    fn on_frame(&self, _width: u32, _height: u32, bgra: &[u8], stats: &FrameStats) {
        if bgra.is_empty() {
            return;
        }
        let mut fb = self.frame.lock().unwrap();
        let pixel_count = fb.width * fb.height;
        let available = bgra.len() / 4;
        let count = pixel_count.min(available);

        if fb.buf.len() != pixel_count {
            fb.buf.resize(pixel_count, 0);
        }

        // BGRA → 0RGB (minifb format)
        for i in 0..count {
            let off = i * 4;
            let b = bgra[off] as u32;
            let g = bgra[off + 1] as u32;
            let r = bgra[off + 2] as u32;
            fb.buf[i] = (r << 16) | (g << 8) | b;
        }
        fb.dirty = true;
        fb.stats = Some(stats.clone());
    }

    fn on_display_info(&self, displays: &[DisplayDesc]) {
        for d in displays {
            tracing::info!(
                "Host display [{}] {} ({}x{}){}",
                d.index, d.name, d.width, d.height,
                if d.is_primary { " *primary*" } else { "" },
            );
        }
    }

    fn on_clipboard(&self, _data: &ClipboardData) {}

    fn on_disconnect(&self, reason: &str) {
        tracing::info!("Disconnected: {}", reason);
        self.connected.store(false, Ordering::Relaxed);
    }
}

/// Run the windowed viewer on the main thread. Returns when the window is closed.
pub fn run_window(
    receiver: Arc<WindowedReceiver>,
    input_tx: mpsc::Sender<InputEvent>,
    width: usize,
    height: usize,
) {
    let mut window = Window::new(
        "Remote Access",
        width,
        height,
        WindowOptions {
            resize: true,
            scale_mode: minifb::ScaleMode::AspectRatioStretch,
            ..WindowOptions::default()
        },
    )
    .expect("failed to create window");

    // ~60fps window refresh
    window.set_target_fps(60);

    let mut last_mouse_pos: (f32, f32) = (0.0, 0.0);
    let mut last_mouse_down = false;
    let mut last_title_update = std::time::Instant::now();

    while window.is_open() && !window.is_key_down(Key::Escape) {
        if !receiver.connected.load(Ordering::Relaxed) {
            break;
        }

        // Update frame
        {
            let mut fb = receiver.frame.lock().unwrap();
            if fb.dirty {
                let _ = window.update_with_buffer(&fb.buf, fb.width, fb.height);
                fb.dirty = false;

                // Update title with stats
                if last_title_update.elapsed().as_millis() > 500 {
                    if let Some(stats) = &fb.stats {
                        window.set_title(&format!(
                            "Remote Access — {:.0} fps | {:.0}ms | {} kbps",
                            stats.fps, stats.latency_ms, stats.bitrate_kbps,
                        ));
                    }
                    last_title_update = std::time::Instant::now();
                }
            } else {
                window.update();
            }
        }

        // Mouse input
        if let Some((mx, my)) = window.get_mouse_pos(MouseMode::Clamp) {
            let (win_w, win_h) = window.get_size();
            // Normalize to 0.0–1.0 relative to window
            let nx = mx / win_w as f32;
            let ny = my / win_h as f32;
            // Scale to host display coordinates
            let hx = (nx * width as f32) as i32;
            let hy = (ny * height as f32) as i32;

            if (mx - last_mouse_pos.0).abs() > 0.5 || (my - last_mouse_pos.1).abs() > 0.5 {
                last_mouse_pos = (mx, my);
                let _ = input_tx.try_send(InputEvent::MouseMove { x: hx, y: hy, absolute: true });
            }

            let left_down = window.get_mouse_down(MouseButton::Left);
            if left_down != last_mouse_down {
                last_mouse_down = left_down;
                let _ = input_tx.try_send(InputEvent::MouseButton {
                    button: ra_protocol::MouseButton::Left,
                    pressed: left_down,
                });
            }
        }

        // Keyboard input
        for key in window.get_keys_pressed(minifb::KeyRepeat::No) {
            if let Some(kc) = minifb_key_to_keycode(key) {
                let _ = input_tx.try_send(InputEvent::KeyEvent { scancode: kc, pressed: true });
            }
        }
        for key in window.get_keys_released() {
            if let Some(kc) = minifb_key_to_keycode(key) {
                let _ = input_tx.try_send(InputEvent::KeyEvent { scancode: kc, pressed: false });
            }
        }
    }
}

fn minifb_key_to_keycode(key: Key) -> Option<u32> {
    // Map minifb keys to X11-style keycodes (a reasonable cross-platform subset)
    Some(match key {
        Key::A => 0x41, Key::B => 0x42, Key::C => 0x43, Key::D => 0x44,
        Key::E => 0x45, Key::F => 0x46, Key::G => 0x47, Key::H => 0x48,
        Key::I => 0x49, Key::J => 0x4A, Key::K => 0x4B, Key::L => 0x4C,
        Key::M => 0x4D, Key::N => 0x4E, Key::O => 0x4F, Key::P => 0x50,
        Key::Q => 0x51, Key::R => 0x52, Key::S => 0x53, Key::T => 0x54,
        Key::U => 0x55, Key::V => 0x56, Key::W => 0x57, Key::X => 0x58,
        Key::Y => 0x59, Key::Z => 0x5A,
        Key::Key0 => 0x30, Key::Key1 => 0x31, Key::Key2 => 0x32, Key::Key3 => 0x33,
        Key::Key4 => 0x34, Key::Key5 => 0x35, Key::Key6 => 0x36, Key::Key7 => 0x37,
        Key::Key8 => 0x38, Key::Key9 => 0x39,
        Key::Space => 0x20, Key::Enter => 0x0D, Key::Escape => 0x1B,
        Key::Backspace => 0x08, Key::Tab => 0x09,
        Key::Up => 0x26, Key::Down => 0x28, Key::Left => 0x25, Key::Right => 0x27,
        Key::LeftShift | Key::RightShift => 0x10,
        Key::LeftCtrl | Key::RightCtrl => 0x11,
        Key::LeftAlt | Key::RightAlt => 0x12,
        _ => return None,
    })
}
