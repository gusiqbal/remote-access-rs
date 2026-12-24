use anyhow::Result;
use ra_protocol::InputEvent;
use tracing::debug;

/// Inject input events into the host OS.
pub struct InputInjector {
    screen_width: u32,
    screen_height: u32,
}

impl InputInjector {
    pub fn new(screen_width: u32, screen_height: u32) -> Self {
        Self {
            screen_width,
            screen_height,
        }
    }

    pub fn inject(&self, event: &InputEvent) -> Result<()> {
        match event {
            InputEvent::MouseMove { x, y, absolute } => {
                if *absolute {
                    self.move_mouse_abs(*x, *y)?;
                } else {
                    self.move_mouse_rel(*x, *y)?;
                }
            }
            InputEvent::MouseButton { button, pressed } => {
                debug!("Mouse {:?} {}", button, if *pressed { "down" } else { "up" });
                self.mouse_button(button, *pressed)?;
            }
            InputEvent::MouseScroll { dx, dy } => {
                self.mouse_scroll(*dx, *dy)?;
            }
            InputEvent::KeyEvent { scancode, pressed } => {
                debug!("Key {} {}", scancode, if *pressed { "down" } else { "up" });
                self.key_event(*scancode, *pressed)?;
            }
            InputEvent::TouchEvent { id, x, y, phase } => {
                // Map touch to mouse for desktop hosts
                let abs_x = (*x * self.screen_width as f32) as i32;
                let abs_y = (*y * self.screen_height as f32) as i32;
                self.move_mouse_abs(abs_x, abs_y)?;
                match phase {
                    ra_protocol::TouchPhase::Start => {
                        self.mouse_button(&ra_protocol::MouseButton::Left, true)?;
                    }
                    ra_protocol::TouchPhase::End | ra_protocol::TouchPhase::Cancel => {
                        self.mouse_button(&ra_protocol::MouseButton::Left, false)?;
                    }
                    _ => {}
                }
            }
        }
        Ok(())
    }

    #[cfg(target_os = "macos")]
    fn move_mouse_abs(&self, x: i32, y: i32) -> Result<()> {
        use core_graphics::event::{CGEvent, CGEventTapLocation, CGEventType, CGMouseButton};
        use core_graphics::event_source::{CGEventSource, CGEventSourceStateID};
        use core_graphics::geometry::CGPoint;

        let source = CGEventSource::new(CGEventSourceStateID::HIDSystemState)
            .map_err(|_| anyhow::anyhow!("failed to create event source"))?;
        let point = CGPoint::new(x as f64, y as f64);
        let event = CGEvent::new_mouse_event(
            source,
            CGEventType::MouseMoved,
            point,
            CGMouseButton::Left,
        )
        .map_err(|_| anyhow::anyhow!("failed to create mouse event"))?;
        event.post(CGEventTapLocation::HID);
        Ok(())
    }

    #[cfg(target_os = "windows")]
    fn move_mouse_abs(&self, x: i32, y: i32) -> Result<()> {
        use winapi::um::winuser::{SendInput, INPUT, INPUT_MOUSE, MOUSEEVENTF_ABSOLUTE, MOUSEEVENTF_MOVE, MOUSEINPUT};
        unsafe {
            let nx = (x as f64 / self.screen_width as f64 * 65535.0) as i32;
            let ny = (y as f64 / self.screen_height as f64 * 65535.0) as i32;
            let mut input = INPUT {
                type_: INPUT_MOUSE,
                u: std::mem::zeroed(),
            };
            *input.u.mi_mut() = MOUSEINPUT {
                dx: nx,
                dy: ny,
                mouseData: 0,
                dwFlags: MOUSEEVENTF_MOVE | MOUSEEVENTF_ABSOLUTE,
                time: 0,
                dwExtraInfo: 0,
            };
            SendInput(1, &mut input, std::mem::size_of::<INPUT>() as i32);
        }
        Ok(())
    }

    #[cfg(not(any(target_os = "macos", target_os = "windows")))]
    fn move_mouse_abs(&self, _x: i32, _y: i32) -> Result<()> {
        tracing::warn!("Mouse input not implemented for this platform");
        Ok(())
    }

    fn move_mouse_rel(&self, dx: i32, dy: i32) -> Result<()> {
        // ponytail: relative mouse via same API, offset from current position
        #[cfg(target_os = "macos")]
        {
            use core_graphics::event::{CGEvent, CGEventTapLocation, CGEventType, CGMouseButton};
            use core_graphics::event_source::{CGEventSource, CGEventSourceStateID};
            use core_graphics::geometry::CGPoint;

            let source = CGEventSource::new(CGEventSourceStateID::HIDSystemState)
                .map_err(|_| anyhow::anyhow!("failed to create event source"))?;
            let event = CGEvent::new_mouse_event(
                source,
                CGEventType::MouseMoved,
                CGPoint::new(0.0, 0.0), // ignored for relative
                CGMouseButton::Left,
            )
            .map_err(|_| anyhow::anyhow!("failed to create mouse event"))?;
            // Set relative delta fields
            event.set_integer_value_field(
                core_graphics::event::EventField::MOUSE_EVENT_DELTA_X,
                dx as i64,
            );
            event.set_integer_value_field(
                core_graphics::event::EventField::MOUSE_EVENT_DELTA_Y,
                dy as i64,
            );
            event.post(CGEventTapLocation::HID);
        }
        #[cfg(not(target_os = "macos"))]
        {
            let _ = (dx, dy);
            tracing::warn!("Relative mouse not implemented for this platform");
        }
        Ok(())
    }

    #[cfg(target_os = "macos")]
    fn mouse_button(&self, button: &ra_protocol::MouseButton, pressed: bool) -> Result<()> {
        use core_graphics::event::{CGEvent, CGEventTapLocation, CGEventType, CGMouseButton};
        use core_graphics::event_source::{CGEventSource, CGEventSourceStateID};
        use core_graphics::geometry::CGPoint;

        let source = CGEventSource::new(CGEventSourceStateID::HIDSystemState)
            .map_err(|_| anyhow::anyhow!("failed to create event source"))?;
        let (cg_button, event_type) = match (button, pressed) {
            (ra_protocol::MouseButton::Left, true) => (CGMouseButton::Left, CGEventType::LeftMouseDown),
            (ra_protocol::MouseButton::Left, false) => (CGMouseButton::Left, CGEventType::LeftMouseUp),
            (ra_protocol::MouseButton::Right, true) => (CGMouseButton::Right, CGEventType::RightMouseDown),
            (ra_protocol::MouseButton::Right, false) => (CGMouseButton::Right, CGEventType::RightMouseUp),
            _ => (CGMouseButton::Left, if pressed { CGEventType::LeftMouseDown } else { CGEventType::LeftMouseUp }),
        };
        let event = CGEvent::new_mouse_event(source, event_type, CGPoint::new(0.0, 0.0), cg_button)
            .map_err(|_| anyhow::anyhow!("failed to create button event"))?;
        event.post(CGEventTapLocation::HID);
        Ok(())
    }

    #[cfg(not(target_os = "macos"))]
    fn mouse_button(&self, _button: &ra_protocol::MouseButton, _pressed: bool) -> Result<()> {
        tracing::warn!("Mouse button not implemented for this platform");
        Ok(())
    }

    fn mouse_scroll(&self, _dx: i32, _dy: i32) -> Result<()> {
        // ponytail: scroll injection, add when needed
        Ok(())
    }

    #[cfg(target_os = "macos")]
    fn key_event(&self, scancode: u32, pressed: bool) -> Result<()> {
        use core_graphics::event::{CGEvent, CGEventTapLocation};
        use core_graphics::event_source::{CGEventSource, CGEventSourceStateID};

        let source = CGEventSource::new(CGEventSourceStateID::HIDSystemState)
            .map_err(|_| anyhow::anyhow!("failed to create event source"))?;
        let event = CGEvent::new_keyboard_event(source, scancode as u16, pressed)
            .map_err(|_| anyhow::anyhow!("failed to create key event"))?;
        event.post(CGEventTapLocation::HID);
        Ok(())
    }

    #[cfg(not(target_os = "macos"))]
    fn key_event(&self, _scancode: u32, _pressed: bool) -> Result<()> {
        tracing::warn!("Key input not implemented for this platform");
        Ok(())
    }
}
