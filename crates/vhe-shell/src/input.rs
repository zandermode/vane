//! Input event model and Win32 message translation.
//!
//! Translating window messages here (instead of inside the window backend)
//! keeps the mapping pure and unit-testable on every host.

/// Keyboard modifier state captured with an event.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Modifiers {
    pub shift: bool,
    pub control: bool,
    pub alt: bool,
}

impl Modifiers {
    /// Decodes Win32 `MK_*`/`MOD_*` flag bits.
    pub fn from_flags(flags: u32) -> Self {
        Self {
            shift: flags & 0x0004 != 0,
            control: flags & 0x0008 != 0,
            alt: flags & 0x0002 != 0,
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum MouseButton {
    Left,
    Right,
    Middle,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Key {
    Char(char),
    Enter,
    Tab,
    Backspace,
    Delete,
    Escape,
    Left,
    Right,
    Up,
    Down,
    Home,
    End,
    PageUp,
    PageDown,
    F(u8),
    Unknown(u32),
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum InputEvent {
    MouseMove {
        x: i32,
        y: i32,
        modifiers: Modifiers,
    },
    MouseDown {
        x: i32,
        y: i32,
        button: MouseButton,
        modifiers: Modifiers,
    },
    MouseUp {
        x: i32,
        y: i32,
        button: MouseButton,
        modifiers: Modifiers,
    },
    /// `delta` is measured in wheel notches (positive is away from the user).
    Wheel {
        delta: i32,
        modifiers: Modifiers,
    },
    KeyDown {
        key: Key,
        modifiers: Modifiers,
    },
    KeyUp {
        key: Key,
        modifiers: Modifiers,
    },
    Resize {
        width: u32,
        height: u32,
    },
    Focus(bool),
    Close,
}

pub const WM_CLOSE: u32 = 0x0010;
pub const WM_QUIT: u32 = 0x0012;
pub const WM_SIZE: u32 = 0x0005;
pub const WM_SETFOCUS: u32 = 0x0007;
pub const WM_KILLFOCUS: u32 = 0x0008;
pub const WM_KEYDOWN: u32 = 0x0100;
pub const WM_KEYUP: u32 = 0x0101;
pub const WM_SYSKEYDOWN: u32 = 0x0104;
pub const WM_SYSKEYUP: u32 = 0x0105;
pub const WM_MOUSEMOVE: u32 = 0x0200;
pub const WM_LBUTTONDOWN: u32 = 0x0201;
pub const WM_LBUTTONUP: u32 = 0x0202;
pub const WM_RBUTTONDOWN: u32 = 0x0204;
pub const WM_RBUTTONUP: u32 = 0x0205;
pub const WM_MBUTTONDOWN: u32 = 0x0207;
pub const WM_MBUTTONUP: u32 = 0x0208;
pub const WM_MOUSEWHEEL: u32 = 0x020A;

/// Maps a Win32 virtual-key code to the browser key model.
pub fn virtual_key(code: u32, shift: bool) -> Key {
    match code {
        0x0D => Key::Enter,
        0x09 => Key::Tab,
        0x08 => Key::Backspace,
        0x2E => Key::Delete,
        0x1B => Key::Escape,
        0x25 => Key::Left,
        0x26 => Key::Up,
        0x27 => Key::Right,
        0x28 => Key::Down,
        0x24 => Key::Home,
        0x23 => Key::End,
        0x21 => Key::PageUp,
        0x22 => Key::PageDown,
        0x20 => Key::Char(' '),
        0x30..=0x39 => Key::Char(char::from(b'0' + (code as u8 - 0x30))),
        0x41..=0x5A => {
            let lower = char::from(b'a' + (code as u8 - 0x41));
            Key::Char(if shift {
                lower.to_ascii_uppercase()
            } else {
                lower
            })
        }
        0x70..=0x7B => Key::F((code - 0x70 + 1) as u8),
        other => Key::Unknown(other),
    }
}

fn signed_low_word(value: i64) -> i32 {
    (value as u32 & 0xffff) as u16 as i16 as i32
}

fn signed_high_word(value: i64) -> i32 {
    ((value as u64 >> 16) & 0xffff) as u16 as i16 as i32
}

/// Translates a Win32 window message into an [`InputEvent`].
///
/// Key events carry default modifiers because the message does not include the
/// live shift/control state; callers that need it should consult the OS.
pub fn from_windows_message(message: u32, wparam: u64, lparam: i64) -> Option<InputEvent> {
    let x = signed_low_word(lparam);
    let y = signed_high_word(lparam);
    let flags = (wparam & 0xffff) as u32;
    match message {
        WM_MOUSEMOVE => Some(InputEvent::MouseMove {
            x,
            y,
            modifiers: Modifiers::from_flags(flags),
        }),
        WM_LBUTTONDOWN | WM_RBUTTONDOWN | WM_MBUTTONDOWN => {
            let button = match message {
                WM_LBUTTONDOWN => MouseButton::Left,
                WM_RBUTTONDOWN => MouseButton::Right,
                _ => MouseButton::Middle,
            };
            Some(InputEvent::MouseDown {
                x,
                y,
                button,
                modifiers: Modifiers::from_flags(flags),
            })
        }
        WM_LBUTTONUP | WM_RBUTTONUP | WM_MBUTTONUP => {
            let button = match message {
                WM_LBUTTONUP => MouseButton::Left,
                WM_RBUTTONUP => MouseButton::Right,
                _ => MouseButton::Middle,
            };
            Some(InputEvent::MouseUp {
                x,
                y,
                button,
                modifiers: Modifiers::from_flags(flags),
            })
        }
        WM_MOUSEWHEEL => {
            let raw = ((wparam >> 16) & 0xffff) as u16 as i16 as i32;
            Some(InputEvent::Wheel {
                delta: raw / 120,
                modifiers: Modifiers::from_flags(flags),
            })
        }
        WM_KEYDOWN | WM_SYSKEYDOWN => Some(InputEvent::KeyDown {
            key: virtual_key(wparam as u32, false),
            modifiers: Modifiers::default(),
        }),
        WM_KEYUP | WM_SYSKEYUP => Some(InputEvent::KeyUp {
            key: virtual_key(wparam as u32, false),
            modifiers: Modifiers::default(),
        }),
        WM_SIZE => Some(InputEvent::Resize {
            width: (lparam as u64 & 0xffff) as u32,
            height: ((lparam as u64 >> 16) & 0xffff) as u32,
        }),
        WM_SETFOCUS => Some(InputEvent::Focus(true)),
        WM_KILLFOCUS => Some(InputEvent::Focus(false)),
        WM_CLOSE => Some(InputEvent::Close),
        _ => None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn lparam(x: i32, y: i32) -> i64 {
        (((y as u32 as u64) << 16) | (x as u32 as u64)) as i64
    }

    #[test]
    fn maps_letters_with_shift() {
        assert_eq!(virtual_key(0x41, false), Key::Char('a'));
        assert_eq!(virtual_key(0x41, true), Key::Char('A'));
        assert_eq!(virtual_key(0x35, false), Key::Char('5'));
        assert_eq!(virtual_key(0x1B, false), Key::Escape);
        assert_eq!(virtual_key(0x25, false), Key::Left);
        assert_eq!(virtual_key(0x70, false), Key::F(1));
        assert_eq!(virtual_key(0xFF, false), Key::Unknown(0xFF));
    }

    #[test]
    fn decodes_pointer_coordinates() {
        let event = from_windows_message(WM_MOUSEMOVE, 0, lparam(100, 50)).expect("move");
        assert_eq!(
            event,
            InputEvent::MouseMove {
                x: 100,
                y: 50,
                modifiers: Modifiers::default()
            }
        );
        let event = from_windows_message(WM_MOUSEMOVE, 0, lparam(-1, -1)).expect("negative");
        assert_eq!(
            event,
            InputEvent::MouseMove {
                x: -1,
                y: -1,
                modifiers: Modifiers::default()
            }
        );
    }

    #[test]
    fn decodes_buttons_and_modifiers() {
        let event = from_windows_message(WM_LBUTTONDOWN, 0x0008, lparam(4, 5)).expect("down");
        assert_eq!(
            event,
            InputEvent::MouseDown {
                x: 4,
                y: 5,
                button: MouseButton::Left,
                modifiers: Modifiers {
                    shift: false,
                    control: true,
                    alt: false
                }
            }
        );
        assert_eq!(
            from_windows_message(WM_RBUTTONUP, 0, lparam(0, 0)),
            Some(InputEvent::MouseUp {
                x: 0,
                y: 0,
                button: MouseButton::Right,
                modifiers: Modifiers::default()
            })
        );
    }

    #[test]
    fn decodes_wheel_resize_focus_and_close() {
        let wheel = from_windows_message(WM_MOUSEWHEEL, 120u64 << 16, 0).expect("wheel");
        assert_eq!(
            wheel,
            InputEvent::Wheel {
                delta: 1,
                modifiers: Modifiers::default()
            }
        );
        assert_eq!(
            from_windows_message(WM_SIZE, 0, lparam(1024, 768)),
            Some(InputEvent::Resize {
                width: 1024,
                height: 768
            })
        );
        assert_eq!(
            from_windows_message(WM_SETFOCUS, 0, 0),
            Some(InputEvent::Focus(true))
        );
        assert_eq!(
            from_windows_message(WM_CLOSE, 0, 0),
            Some(InputEvent::Close)
        );
        assert_eq!(from_windows_message(0x1234, 0, 0), None);
    }
}
