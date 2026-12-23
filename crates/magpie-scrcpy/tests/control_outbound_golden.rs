//! Golden-byte tests for every outbound `ControlMessage` variant
//! (`scrcpy-server 5.0.1` wire format).

// Test helpers intentionally use `unwrap` for brevity; the golden
// byte vectors are fixed expectations.
#![allow(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::panic,
    clippy::too_many_arguments
)]

use magpie_scrcpy::control::ControlMessage;
use magpie_scrcpy::control::outbound::{HID_KEYBOARD_REPORT_DESC, MAX_INJECT_TEXT_LEN};

fn wire(msg: &ControlMessage) -> Vec<u8> {
    msg.to_wire().unwrap()
}

fn expected_touch_wire(
    action: u8,
    pointer_id: u64,
    x: i32,
    y: i32,
    width: u16,
    height: u16,
    pressure: u16,
    action_button: u32,
    buttons: u32,
) -> Vec<u8> {
    let mut v = vec![2u8, action];
    v.extend_from_slice(&pointer_id.to_be_bytes());
    v.extend_from_slice(&x.to_be_bytes());
    v.extend_from_slice(&y.to_be_bytes());
    v.extend_from_slice(&width.to_be_bytes());
    v.extend_from_slice(&height.to_be_bytes());
    v.extend_from_slice(&pressure.to_be_bytes());
    v.extend_from_slice(&action_button.to_be_bytes());
    v.extend_from_slice(&buttons.to_be_bytes());
    v
}

#[test]
fn inject_keycode_down_golden_bytes() {
    let msg = ControlMessage::InjectKeycode {
        action: 0,
        keycode: 66,
        repeat: 0,
        metastate: 0,
    };
    assert_eq!(
        wire(&msg),
        vec![
            0x00, 0x00, 0x00, 0x00, 0x00, 0x42, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00
        ]
    );
}

#[test]
fn inject_keycode_up_golden_bytes() {
    let msg = ControlMessage::InjectKeycode {
        action: 1,
        keycode: 66,
        repeat: 0,
        metastate: 0,
    };
    assert_eq!(
        wire(&msg),
        vec![
            0x00, 0x01, 0x00, 0x00, 0x00, 0x42, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00
        ]
    );
}

#[test]
fn inject_text_ascii_golden_bytes() {
    let msg = ControlMessage::InjectText {
        text: "hi".to_string(),
    };
    assert_eq!(wire(&msg), vec![0x01, 0x00, 0x00, 0x00, 0x02, b'h', b'i']);
}

#[test]
fn inject_text_multibyte_utf8_golden_bytes() {
    let msg = ControlMessage::InjectText {
        text: "héllo".to_string(),
    };
    assert_eq!(
        wire(&msg),
        vec![
            0x01, 0x00, 0x00, 0x00, 0x06, b'h', 0xC3, 0xA9, b'l', b'l', b'o'
        ]
    );
}

#[test]
fn inject_text_at_limit_accepted() {
    let msg = ControlMessage::InjectText {
        text: "a".repeat(MAX_INJECT_TEXT_LEN),
    };
    assert_eq!(wire(&msg).len(), 5 + MAX_INJECT_TEXT_LEN);
}

#[test]
fn inject_text_too_long_rejected() {
    let msg = ControlMessage::InjectText {
        text: "a".repeat(MAX_INJECT_TEXT_LEN + 1),
    };
    assert!(msg.to_wire().is_err());
}

#[test]
fn inject_touch_event_down_golden_bytes() {
    let msg = ControlMessage::InjectTouchEvent {
        action: 0,
        pointer_id: 1,
        x: 10,
        y: 20,
        width: 100,
        height: 200,
        pressure: 1.0,
        action_button: 1,
        buttons: 1,
    };
    assert_eq!(
        wire(&msg),
        expected_touch_wire(0, 1, 10, 20, 100, 200, 0xFFFF, 1, 1)
    );
}

#[test]
fn inject_touch_event_up_forces_zero_pressure_and_buttons() {
    let msg = ControlMessage::InjectTouchEvent {
        action: 1,
        pointer_id: 1,
        x: 0,
        y: 0,
        width: 1080,
        height: 1920,
        pressure: 1.0,
        action_button: 1,
        buttons: 1,
    };
    // Up actions force pressure and buttons to 0 on the wire.
    assert_eq!(
        wire(&msg),
        expected_touch_wire(1, 1, 0, 0, 1080, 1920, 0x0000, 1, 0x0000)
    );
}

#[test]
fn inject_touch_event_clamps_out_of_bounds_coordinates() {
    let msg = ControlMessage::InjectTouchEvent {
        action: 0,
        pointer_id: 1,
        x: -5,
        y: 9999,
        width: 10,
        height: 70000,
        pressure: 0.5,
        action_button: 0,
        buttons: 0,
    };
    // x is clamped into 0..=width (10 -> 0), width stays 10,
    // y stays 9999 within 0..=height (65535), height clamps to 65535.
    assert_eq!(
        wire(&msg),
        expected_touch_wire(0, 1, 0, 9999, 10, 65535, 0x8000, 0, 0)
    );
}

#[test]
fn inject_scroll_event_golden_bytes() {
    let msg = ControlMessage::InjectScrollEvent {
        x: 260,
        y: 1026,
        width: 1080,
        height: 1920,
        h_scroll: 16.0,
        v_scroll: -16.0,
        buttons: 1,
    };
    assert_eq!(
        wire(&msg),
        vec![
            0x03, 0x00, 0x00, 0x01, 0x04, // x = 260
            0x00, 0x00, 0x04, 0x02, // y = 1026
            0x04, 0x38, // width = 1080
            0x07, 0x80, // height = 1920
            0x7F, 0xFF, // hscroll = 1.0
            0x80, 0x00, // vscroll = -1.0
            0x00, 0x00, 0x00, 0x01, // buttons = 1
        ]
    );
}

#[test]
fn inject_scroll_event_clamps_values_beyond_unit_range() {
    let msg = ControlMessage::InjectScrollEvent {
        x: 0,
        y: 0,
        width: 1,
        height: 1,
        h_scroll: 20.0,
        v_scroll: -20.0,
        buttons: 0,
    };
    // Values beyond +/-1.0 are clamped to the fixed-point limits.
    assert_eq!(
        wire(&msg),
        vec![
            0x03, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x01, 0x00, 0x01, 0x7F,
            0xFF, 0x80, 0x00, 0x00, 0x00, 0x00, 0x00,
        ]
    );
}

#[test]
fn back_or_screen_on_down_and_up() {
    let down = ControlMessage::BackOrScreenOn { action: 0 };
    assert_eq!(wire(&down), vec![0x04, 0x00]);
    let up = ControlMessage::BackOrScreenOn { action: 1 };
    assert_eq!(wire(&up), vec![0x04, 0x01]);
}

#[test]
fn panel_and_rotate_single_byte_messages() {
    assert_eq!(wire(&ControlMessage::ExpandNotificationPanel), vec![0x05]);
    assert_eq!(wire(&ControlMessage::ExpandSettingsPanel), vec![0x06]);
    assert_eq!(wire(&ControlMessage::CollapsePanels), vec![0x07]);
    assert_eq!(wire(&ControlMessage::RotateDevice), vec![0x0B]);
}

#[test]
fn get_clipboard_copy_key() {
    let msg = ControlMessage::GetClipboard { copy_key: 1 };
    assert_eq!(wire(&msg), vec![0x08, 0x01]);
    let bad = ControlMessage::GetClipboard { copy_key: 3 };
    assert!(bad.to_wire().is_err());
}

#[test]
fn set_clipboard_golden_bytes() {
    let msg = ControlMessage::SetClipboard {
        sequence: 0x0102030405060708,
        paste: true,
        text: "hi".to_string(),
    };
    assert_eq!(
        wire(&msg),
        vec![
            0x09, 0x01, 0x02, 0x03, 0x04, 0x05, 0x06, 0x07, 0x08, // sequence
            0x01, // paste
            0x00, 0x00, 0x00, 0x02, // text length
            b'h', b'i',
        ]
    );
}

#[test]
fn set_display_power_golden_bytes() {
    assert_eq!(
        wire(&ControlMessage::SetDisplayPower { on: true }),
        vec![0x0A, 0x01]
    );
    assert_eq!(
        wire(&ControlMessage::SetDisplayPower { on: false }),
        vec![0x0A, 0x00]
    );
}

#[test]
fn uhid_create_golden_bytes() {
    let msg = ControlMessage::UhidCreate {
        id: 42,
        vendor_id: 0x1234,
        product_id: 0x5678,
        name: Some("ABC".to_string()),
        report_desc: (1..=11).collect(),
    };
    assert_eq!(
        wire(&msg),
        vec![
            0x0C, 0x00, 0x2A, // id = 42
            0x12, 0x34, // vendor id
            0x56, 0x78, // product id
            0x03, // name length
            b'A', b'B', b'C', // name
            0x00, 0x0B, // report descriptor size
            1, 2, 3, 4, 5, 6, 7, 8, 9, 10, 11,
        ]
    );
}

#[test]
fn uhid_create_keyboard_helper_uses_standard_report_descriptor() {
    match ControlMessage::uhid_create_keyboard(1) {
        ControlMessage::UhidCreate {
            id,
            vendor_id,
            product_id,
            name,
            report_desc,
        } => {
            assert_eq!(id, 1);
            assert_eq!(vendor_id, 0);
            assert_eq!(product_id, 0);
            assert_eq!(name, None);
            assert_eq!(report_desc, HID_KEYBOARD_REPORT_DESC.to_vec());
        }
        other => panic!("expected UhidCreate, got {other:?}"),
    }
}

#[test]
fn uhid_input_golden_bytes() {
    let msg = ControlMessage::UhidInput {
        id: 42,
        data: vec![1, 2, 3, 4, 5],
    };
    assert_eq!(
        wire(&msg),
        vec![
            0x0D, 0x00, 0x2A, // id = 42
            0x00, 0x05, // data size = 5
            1, 2, 3, 4, 5,
        ]
    );
}

#[test]
fn uhid_destroy_golden_bytes() {
    let msg = ControlMessage::UhidDestroy { id: 42 };
    assert_eq!(wire(&msg), vec![0x0E, 0x00, 0x2A]);
}
