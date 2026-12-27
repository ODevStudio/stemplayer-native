#![cfg(target_os = "linux")]

use zbus::message::{Flags, Header, PrimaryHeader, Type};
use zbus::zvariant::{BE, LE, ObjectPath, Value, serialized::Context, to_bytes};

#[test]
fn dbus_skips_extension_fields_without_losing_known_fields() {
    for endian in [LE, BE] {
        let mut primary = PrimaryHeader::new(Type::MethodCall, 0);
        primary.set_endian_sig(endian.into());
        let fields = vec![
            (1u8, Value::from(ObjectPath::try_from("/player").unwrap())),
            (10, Value::from(vec![1u8, 2, 3])),
            (255, Value::from(("extension", 7u64))),
            (3, Value::from("Play")),
            (10, Value::from(9u64)),
        ];
        let data = to_bytes(Context::new_dbus(endian, 0), &(primary, fields)).unwrap();
        let (header, consumed) = data.deserialize::<Header<'_>>().unwrap();
        assert_eq!(consumed, data.len());
        assert_eq!(header.path().unwrap().as_str(), "/player");
        assert_eq!(header.member().unwrap().as_str(), "Play");
        let truncated = data.slice(..data.len() - 1);
        assert!(truncated.deserialize::<Header<'_>>().is_err());
    }
}

#[test]
fn dbus_keeps_known_flags_when_a_new_flag_is_present() {
    let known = Flags::NoAutoStart as u8;
    let primary = (b'l', Type::MethodCall, known | 0x80, 1u8, 0u32, 1u32);
    let data = to_bytes(Context::new_dbus(LE, 0), &primary).unwrap();
    let (header, _) = data.deserialize::<PrimaryHeader>().unwrap();
    assert_eq!(header.flags().bits(), known);
}

#[test]
fn dbus_still_rejects_reserved_codes_and_mistyped_known_fields() {
    for code in [0u8, 3] {
        let primary = PrimaryHeader::new(Type::MethodCall, 0);
        let fields = vec![(code, Value::from(42u32))];
        let data = to_bytes(Context::new_dbus(LE, 0), &(primary, fields)).unwrap();
        assert!(data.deserialize::<Header<'_>>().is_err());
    }
}
