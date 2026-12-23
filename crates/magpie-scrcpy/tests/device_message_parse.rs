//! Golden-byte tests for every inbound `DeviceMessage` variant
//! (server -> desktop), plus rejection of malformed input.

use magpie_scrcpy::control::DeviceMessage;

#[test]
fn clipboard_golden_bytes() {
    let buf = vec![0x00, 0x00, 0x00, 0x00, 0x03, b'A', b'B', b'C'];
    assert_eq!(
        DeviceMessage::parse(&buf).unwrap(),
        DeviceMessage::Clipboard {
            text: "ABC".to_string()
        }
    );
}

#[test]
fn ack_clipboard_golden_bytes() {
    let buf = vec![0x01, 0x01, 0x02, 0x03, 0x04, 0x05, 0x06, 0x07, 0x08];
    assert_eq!(
        DeviceMessage::parse(&buf).unwrap(),
        DeviceMessage::AckClipboard {
            sequence: 0x0102030405060708
        }
    );
}

#[test]
fn uhid_output_golden_bytes() {
    let buf = vec![0x02, 0x00, 42, 0x00, 5, 1, 2, 3, 4, 5];
    assert_eq!(
        DeviceMessage::parse(&buf).unwrap(),
        DeviceMessage::UhidOutput {
            id: 42,
            data: vec![1, 2, 3, 4, 5],
        }
    );
}

#[test]
fn oversized_clipboard_length_rejected() {
    let buf = vec![0x00, 0xFF, 0xFF, 0xFF, 0xFF];
    assert!(matches!(
        DeviceMessage::parse(&buf),
        Err(magpie_scrcpy::ScrcpyError::MalformedPacket(_))
    ));
}

#[test]
fn invalid_utf8_rejected() {
    let buf = vec![0x00, 0x00, 0x00, 0x00, 0x01, 0xFF];
    assert!(matches!(
        DeviceMessage::parse(&buf),
        Err(magpie_scrcpy::ScrcpyError::MalformedPacket(_))
    ));
}

#[test]
fn unknown_type_rejected() {
    assert!(matches!(
        DeviceMessage::parse(&[0x07]),
        Err(magpie_scrcpy::ScrcpyError::MalformedPacket(_))
    ));
}

#[test]
fn truncated_clipboard_rejected() {
    assert!(matches!(
        DeviceMessage::parse(&[0x00, 0x00, 0x00, 0x00, 0x05]),
        Err(magpie_scrcpy::ScrcpyError::MalformedPacket(_))
    ));
}

#[test]
fn device_message_wire_round_trip() {
    let msg = DeviceMessage::Clipboard {
        text: "hello".to_string(),
    };
    let wire = msg.to_wire().unwrap();
    assert_eq!(DeviceMessage::parse(&wire).unwrap(), msg);

    let msg = DeviceMessage::AckClipboard { sequence: 7 };
    let wire = msg.to_wire().unwrap();
    assert_eq!(DeviceMessage::parse(&wire).unwrap(), msg);

    let msg = DeviceMessage::UhidOutput {
        id: 1,
        data: vec![9, 8, 7],
    };
    let wire = msg.to_wire().unwrap();
    assert_eq!(DeviceMessage::parse(&wire).unwrap(), msg);
}
