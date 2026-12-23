//! Outbound `ControlMessage` binary serializer for the `scrcpy-server
//! 5.0.1` control socket (desktop -> server).
//!
//! Wire format (all integers big-endian), verified against the
//! `scrcpy-server 5.0.1` Java reader (`ControlMessageReader`) and the
//! desktop serializer (`sc_control_msg_serialize`):
//! - type byte, then per-type payload:
//! - `0` INJECT_KEYCODE: action u8, keycode i32, repeat i32, metastate i32
//!   (14 bytes total)
//! - `1` INJECT_TEXT: u32 text length + UTF-8 text (5 + len bytes;
//!   at most 300 bytes)
//! - `2` INJECT_TOUCH_EVENT: action u8, pointer id u64, x i32, y i32,
//!   screen width u16, screen height u16, pressure u16 (fixed point),
//!   action button i32, buttons i32 (32 bytes total)
//! - `3` INJECT_SCROLL_EVENT: x i32, y i32, screen width u16,
//!   screen height u16, hscroll i16 (fixed point), vscroll i16 (fixed
//!   point), buttons i32 (21 bytes total)
//! - `4` BACK_OR_SCREEN_ON: action u8 (2 bytes total)
//! - `5` / `6` / `7`: single type byte
//! - `8` GET_CLIPBOARD: copy key u8 (2 bytes total)
//! - `9` SET_CLIPBOARD: sequence u64, paste u8, u32 text length,
//!   UTF-8 text (14 + len bytes)
//! - `10` SET_DISPLAY_POWER: on u8 (2 bytes total)
//! - `11` ROTATE_DEVICE: single type byte
//! - `12` UHID_CREATE: id u16, vendor id u16, product id u16,
//!   name length u8 + name, report descriptor size u16 + report
//!   descriptor
//! - `13` UHID_INPUT: id u16, data size u16, data
//! - `14` UHID_DESTROY: id u16

use crate::ScrcpyError;

// Message type constants (scrcpy-server 5.0.1 control wire types).
pub const CONTROL_MSG_TYPE_INJECT_KEYCODE: u8 = 0;
pub const CONTROL_MSG_TYPE_INJECT_TEXT: u8 = 1;
pub const CONTROL_MSG_TYPE_INJECT_TOUCH_EVENT: u8 = 2;
pub const CONTROL_MSG_TYPE_INJECT_SCROLL_EVENT: u8 = 3;
pub const CONTROL_MSG_TYPE_BACK_OR_SCREEN_ON: u8 = 4;
pub const CONTROL_MSG_TYPE_EXPAND_NOTIFICATION_PANEL: u8 = 5;
pub const CONTROL_MSG_TYPE_EXPAND_SETTINGS_PANEL: u8 = 6;
pub const CONTROL_MSG_TYPE_COLLAPSE_PANELS: u8 = 7;
pub const CONTROL_MSG_TYPE_GET_CLIPBOARD: u8 = 8;
pub const CONTROL_MSG_TYPE_SET_CLIPBOARD: u8 = 9;
pub const CONTROL_MSG_TYPE_SET_DISPLAY_POWER: u8 = 10;
pub const CONTROL_MSG_TYPE_ROTATE_DEVICE: u8 = 11;
pub const CONTROL_MSG_TYPE_UHID_CREATE: u8 = 12;
pub const CONTROL_MSG_TYPE_UHID_INPUT: u8 = 13;
pub const CONTROL_MSG_TYPE_UHID_DESTROY: u8 = 14;

/// Maximum `INJECT_TEXT` payload length (scrcpy `SC_CONTROL_MSG_INJECT_TEXT_MAX_LENGTH`).
pub const MAX_INJECT_TEXT_LEN: usize = 300;
/// Maximum `SET_CLIPBOARD` text length (scrcpy `SC_CONTROL_MSG_CLIPBOARD_TEXT_MAX_LENGTH`).
pub const MAX_CLIPBOARD_TEXT_LEN: usize = (1 << 18) - 14;
/// Maximum UHID device name length (one byte length field).
pub const MAX_UHID_NAME_LEN: usize = u8::MAX as usize;
/// Maximum UHID input data length (u16 size field).
pub const MAX_UHID_INPUT_DATA_LEN: usize = u16::MAX as usize;
/// Maximum UHID report descriptor length (u16 size field).
pub const MAX_UHID_REPORT_DESC_LEN: usize = u16::MAX as usize;

/// Standard USB HID Boot Keyboard report descriptor (scrcpy
/// `SC_HID_KEYBOARD_REPORT_DESC`: 8-byte keyboard report with modifiers,
/// reserved, and 6 key slots).
pub const HID_KEYBOARD_REPORT_DESC: &[u8] = &[
    0x05, 0x01, 0x09, 0x06, 0xA1, 0x01, 0x05, 0x07, 0x19, 0xE0, 0x29, 0xE7, 0x15, 0x00, 0x25, 0x01,
    0x75, 0x01, 0x95, 0x08, 0x81, 0x02, 0x75, 0x08, 0x95, 0x01, 0x81, 0x01, 0x05, 0x08, 0x19, 0x01,
    0x29, 0x05, 0x75, 0x01, 0x95, 0x05, 0x91, 0x02, 0x75, 0x03, 0x95, 0x01, 0x91, 0x01, 0x05, 0x07,
    0x19, 0x00, 0x29, 0x65, 0x15, 0x00, 0x25, 0x65, 0x75, 0x08, 0x95, 0x06, 0x81, 0x00, 0xC0,
];

// ---------------------------------------------------------------------------
// Public message enum
// ---------------------------------------------------------------------------

/// An outbound control message from Magpie to `scrcpy-server`.
#[derive(Debug, Clone, PartialEq)]
pub enum ControlMessage {
    /// Inject a keycode (key down / up / multiple).
    InjectKeycode {
        action: u8,
        keycode: i32,
        repeat: i32,
        metastate: i32,
    },
    /// Inject text.
    InjectText { text: String },
    /// Inject a touch or pointer event.
    InjectTouchEvent {
        action: u8,
        pointer_id: u64,
        x: i32,
        y: i32,
        width: i32,
        height: i32,
        pressure: f32,
        action_button: u32,
        buttons: u32,
    },
    /// Inject a scroll event.
    InjectScrollEvent {
        x: i32,
        y: i32,
        width: i32,
        height: i32,
        h_scroll: f32,
        v_scroll: f32,
        buttons: u32,
    },
    /// BACK_OR_SCREEN_ON.
    BackOrScreenOn { action: u8 },
    /// EXPAND_NOTIFICATION_PANEL.
    ExpandNotificationPanel,
    /// EXPAND_SETTINGS_PANEL.
    ExpandSettingsPanel,
    /// COLLAPSE_PANELS.
    CollapsePanels,
    /// GET_CLIPBOARD.
    GetClipboard { copy_key: u8 },
    /// SET_CLIPBOARD (sequence non-zero enables ACK tracking).
    SetClipboard {
        sequence: u64,
        paste: bool,
        text: String,
    },
    /// SET_DISPLAY_POWER.
    SetDisplayPower { on: bool },
    /// ROTATE_DEVICE.
    RotateDevice,
    /// UHID_CREATE.
    UhidCreate {
        id: u16,
        vendor_id: u16,
        product_id: u16,
        name: Option<String>,
        report_desc: Vec<u8>,
    },
    /// UHID_INPUT.
    UhidInput { id: u16, data: Vec<u8> },
    /// UHID_DESTROY.
    UhidDestroy { id: u16 },
}

impl ControlMessage {
    /// Returns the control message type byte.
    pub fn type_byte(&self) -> u8 {
        match self {
            Self::InjectKeycode { .. } => CONTROL_MSG_TYPE_INJECT_KEYCODE,
            Self::InjectText { .. } => CONTROL_MSG_TYPE_INJECT_TEXT,
            Self::InjectTouchEvent { .. } => CONTROL_MSG_TYPE_INJECT_TOUCH_EVENT,
            Self::InjectScrollEvent { .. } => CONTROL_MSG_TYPE_INJECT_SCROLL_EVENT,
            Self::BackOrScreenOn { .. } => CONTROL_MSG_TYPE_BACK_OR_SCREEN_ON,
            Self::ExpandNotificationPanel => CONTROL_MSG_TYPE_EXPAND_NOTIFICATION_PANEL,
            Self::ExpandSettingsPanel => CONTROL_MSG_TYPE_EXPAND_SETTINGS_PANEL,
            Self::CollapsePanels => CONTROL_MSG_TYPE_COLLAPSE_PANELS,
            Self::GetClipboard { .. } => CONTROL_MSG_TYPE_GET_CLIPBOARD,
            Self::SetClipboard { .. } => CONTROL_MSG_TYPE_SET_CLIPBOARD,
            Self::SetDisplayPower { .. } => CONTROL_MSG_TYPE_SET_DISPLAY_POWER,
            Self::RotateDevice => CONTROL_MSG_TYPE_ROTATE_DEVICE,
            Self::UhidCreate { .. } => CONTROL_MSG_TYPE_UHID_CREATE,
            Self::UhidInput { .. } => CONTROL_MSG_TYPE_UHID_INPUT,
            Self::UhidDestroy { .. } => CONTROL_MSG_TYPE_UHID_DESTROY,
        }
    }

    /// Builds a `UhidCreate` for a virtual keyboard with the standard
    /// USB HID Boot Keyboard report descriptor (vendor/product id 0,
    /// no name), as scrcpy does for keyboard devices.
    pub fn uhid_create_keyboard(id: u16) -> Self {
        Self::UhidCreate {
            id,
            vendor_id: 0,
            product_id: 0,
            name: None,
            report_desc: HID_KEYBOARD_REPORT_DESC.to_vec(),
        }
    }

    /// Serializes the message into its exact `scrcpy-server 5.0.1` wire
    /// bytes (type byte first).
    pub fn to_wire(&self) -> Result<Vec<u8>, ScrcpyError> {
        let mut buf: Vec<u8> = Vec::new();
        buf.push(self.type_byte());
        match self {
            Self::InjectKeycode {
                action,
                keycode,
                repeat,
                metastate,
            } => {
                if !matches!(*action, 0..=2) {
                    return Err(invalid_control(format!("invalid keycode action: {action}")));
                }
                buf.push(*action);
                push_i32(&mut buf, *keycode);
                push_i32(&mut buf, *repeat);
                push_i32(&mut buf, *metastate);
            }
            Self::InjectText { text } => {
                let bytes = text.as_bytes();
                if bytes.len() > MAX_INJECT_TEXT_LEN {
                    return Err(invalid_control(format!(
                        "inject text length {} exceeds maximum {MAX_INJECT_TEXT_LEN}",
                        bytes.len()
                    )));
                }
                push_u32(&mut buf, bytes.len() as u32);
                buf.extend_from_slice(bytes);
            }
            Self::InjectTouchEvent {
                action,
                pointer_id,
                x,
                y,
                width,
                height,
                pressure,
                action_button,
                buttons,
            } => {
                if !matches!(*action, 0 | 1 | 2 | 3 | 5 | 6) {
                    return Err(invalid_control(format!("invalid touch action: {action}")));
                }
                buf.push(*action);
                push_u64(&mut buf, *pointer_id);
                // Position: x, y (clamped to the screen bounds) and
                // screen width/height (clamped to 1..=65535).
                let safe_w = clamp_dimension(*width);
                let safe_h = clamp_dimension(*height);
                let safe_x = clamp_coord(*x, safe_w);
                let safe_y = clamp_coord(*y, safe_h);
                push_i32(&mut buf, safe_x);
                push_i32(&mut buf, safe_y);
                push_u16(&mut buf, safe_w);
                push_u16(&mut buf, safe_h);
                // Pressure is 0 for Up/PointerUp/Cancel actions.
                let pressure = if matches!(*action, 1 | 3 | 6) {
                    0.0
                } else {
                    *pressure
                };
                push_u16(&mut buf, float_to_u16fp(pressure));
                push_u32(&mut buf, *action_button);
                // Buttons are 0 for Up/PointerUp/Cancel actions.
                let buttons = if matches!(*action, 1 | 3 | 6) {
                    0
                } else {
                    *buttons
                };
                push_u32(&mut buf, buttons);
            }
            Self::InjectScrollEvent {
                x,
                y,
                width,
                height,
                h_scroll,
                v_scroll,
                buttons,
            } => {
                let safe_w = clamp_dimension(*width);
                let safe_h = clamp_dimension(*height);
                let safe_x = clamp_coord(*x, safe_w);
                let safe_y = clamp_coord(*y, safe_h);
                push_i32(&mut buf, safe_x);
                push_i32(&mut buf, safe_y);
                push_u16(&mut buf, safe_w);
                push_u16(&mut buf, safe_h);
                // Scroll values are floats in [-16, 16]; the wire format
                // stores them as i16 fixed point in [-1, 1] after dividing
                // by 16.
                let h_norm = (*h_scroll / 16.0).clamp(-1.0, 1.0);
                let v_norm = (*v_scroll / 16.0).clamp(-1.0, 1.0);
                push_i16(&mut buf, float_to_i16fp(h_norm));
                push_i16(&mut buf, float_to_i16fp(v_norm));
                push_u32(&mut buf, *buttons);
            }
            Self::BackOrScreenOn { action } => {
                if !matches!(*action, 0 | 1) {
                    return Err(invalid_control(format!(
                        "invalid back-or-screen-on action: {action}"
                    )));
                }
                buf.push(*action);
            }
            Self::ExpandNotificationPanel => {}
            Self::ExpandSettingsPanel => {}
            Self::CollapsePanels => {}
            Self::GetClipboard { copy_key } => {
                if !matches!(*copy_key, 0..=2) {
                    return Err(invalid_control(format!("invalid copy key: {copy_key}")));
                }
                buf.push(*copy_key);
            }
            Self::SetClipboard {
                sequence,
                paste,
                text,
            } => {
                push_u64(&mut buf, *sequence);
                buf.push(u8::from(*paste));
                let bytes = text.as_bytes();
                if bytes.len() > MAX_CLIPBOARD_TEXT_LEN {
                    return Err(invalid_control(format!(
                        "clipboard text length {} exceeds maximum {MAX_CLIPBOARD_TEXT_LEN}",
                        bytes.len()
                    )));
                }
                push_u32(&mut buf, bytes.len() as u32);
                buf.extend_from_slice(bytes);
            }
            Self::SetDisplayPower { on } => {
                buf.push(u8::from(*on));
            }
            Self::RotateDevice => {}
            Self::UhidCreate {
                id,
                vendor_id,
                product_id,
                name,
                report_desc,
            } => {
                push_u16(&mut buf, *id);
                push_u16(&mut buf, *vendor_id);
                push_u16(&mut buf, *product_id);
                match name {
                    Some(name) => {
                        let bytes = name.as_bytes();
                        if bytes.len() > MAX_UHID_NAME_LEN {
                            return Err(invalid_control(format!(
                                "uhid name length {} exceeds maximum {MAX_UHID_NAME_LEN}",
                                bytes.len()
                            )));
                        }
                        buf.push(bytes.len() as u8);
                        buf.extend_from_slice(bytes);
                    }
                    None => buf.push(0),
                }
                if report_desc.len() > MAX_UHID_REPORT_DESC_LEN {
                    return Err(invalid_control(format!(
                        "uhid report descriptor length {} exceeds maximum {MAX_UHID_REPORT_DESC_LEN}",
                        report_desc.len()
                    )));
                }
                push_u16(&mut buf, report_desc.len() as u16);
                buf.extend_from_slice(report_desc);
            }
            Self::UhidInput { id, data } => {
                if data.len() > MAX_UHID_INPUT_DATA_LEN {
                    return Err(invalid_control(format!(
                        "uhid input data length {} exceeds maximum {MAX_UHID_INPUT_DATA_LEN}",
                        data.len()
                    )));
                }
                push_u16(&mut buf, *id);
                push_u16(&mut buf, data.len() as u16);
                buf.extend_from_slice(data);
            }
            Self::UhidDestroy { id } => {
                push_u16(&mut buf, *id);
            }
        }
        Ok(buf)
    }
}

// ---------------------------------------------------------------------------
// Wire helpers
// ---------------------------------------------------------------------------

fn invalid_control(message: String) -> ScrcpyError {
    ScrcpyError::InvalidControlMessage(message)
}

fn push_u16(buf: &mut Vec<u8>, value: u16) {
    buf.extend_from_slice(&value.to_be_bytes());
}

fn push_u32(buf: &mut Vec<u8>, value: u32) {
    buf.extend_from_slice(&value.to_be_bytes());
}

fn push_u64(buf: &mut Vec<u8>, value: u64) {
    buf.extend_from_slice(&value.to_be_bytes());
}

fn push_i32(buf: &mut Vec<u8>, value: i32) {
    buf.extend_from_slice(&value.to_be_bytes());
}

fn push_i16(buf: &mut Vec<u8>, value: i16) {
    buf.extend_from_slice(&value.to_be_bytes());
}

/// Clamps a screen width/height to `1..=65535`.
fn clamp_dimension(value: i32) -> u16 {
    if value < 1 {
        1
    } else if value > 65535 {
        65535
    } else {
        value as u16
    }
}

/// Clamps a coordinate to `0..=max`.
fn clamp_coord(value: i32, max: u16) -> i32 {
    if value < 0 {
        0
    } else if value > max as i32 {
        max as i32
    } else {
        value
    }
}

/// Encodes a float in `[0, 1]` as a u16 fixed point value.
fn float_to_u16fp(f: f32) -> u16 {
    let scaled = (f * 65536.0).round() as u32;
    if scaled >= 0xFFFF {
        0xFFFF
    } else {
        scaled as u16
    }
}

/// Encodes a float in `[-1, 1]` as an i16 fixed point value.
fn float_to_i16fp(f: f32) -> i16 {
    let scaled = (f * 32768.0).round() as i64;
    let value = scaled.clamp(-32768, 32767);
    value as i16
}
