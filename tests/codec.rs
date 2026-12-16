// Copyright (c) 2026 bg7nzl <bg7nzl@163.com>
use esftx::{CallsignHash, CallsignTable, EncodeError, Payload};

#[test]
fn interoperable_payloads() {
    let mut calls = CallsignTable::<16>::new();
    for name in ["K1ABC", "PJ4/K1ABC", "PJ4/BG7NZL"] {
        assert!(calls.remember(name));
    }
    // Numeric fingerprints of selected messages, before FT4 scrambling.
    for (msg, bits) in [
        ("CQ BG7NZL OL63", 0x45a34645337d9),
        ("CQ DX K1ABC FN42", 0x8de09bde3514331),
        ("CQ 123 K1ABC", 0xfc09bde353f489),
        ("K1ABC/R BG7NZL/R R EM12", 0x137bc6b5a34645d06e1),
        ("K1ABC BG7NZL/P R+00", 0x137bc6a5a34645ff59a),
        ("K1ABC BG7NZL RRR", 0x137bc6a5a346453f491),
        ("<PJ4/K1ABC> BG7NZL -17", 0x6a56145a346453f511),
        ("K1ABC <PJ4/BG7NZL> R-10", 0x137bc6a02e44d07f549),
        ("<K1ABC> PJ4/BG7NZL 73", 0x164607c946802f546f34),
        ("PJ4/BG7NZL <K1ABC> RR73", 0x164607c946802f546f64),
        ("CQ PJ4/K1ABC", 0xad6003474623954008c),
    ] {
        let p = Payload::pack(msg).unwrap();
        assert_eq!(p.bits(), bits, "{msg}");
        assert_eq!(p.message_with(&mut calls).unwrap().as_str(), msg);
    }
    let text = Payload::free_text("HELLO BG7NZL").unwrap();
    assert_eq!(text.bits(), 0x2db869e8e598ccab80);
    assert_eq!(text.message().unwrap().as_str(), "HELLO BG7NZL");
    let telemetry = Payload::telemetry(0x123456789abcdef012).unwrap();
    assert_eq!(telemetry.bits(), 0x48d159e26af37bc04a8);
    assert_eq!(telemetry.message().unwrap().as_str(), "123456789ABCDEF012");
}

#[test]
fn fixed_width_message_fields() {
    for (value, expected) in [
        (0, "000000000000000000"),
        (0xAB, "0000000000000000AB"),
        (0x1000000000001, "000001000000000001"),
        ((1 << 71) - 1, "7FFFFFFFFFFFFFFFFF"),
    ] {
        let p = Payload::telemetry(value).unwrap();
        assert_eq!(p.message().unwrap().as_str(), expected);
    }
    for (input, expected) in [
        ("<BG7NZL> K1ABC +00", "<03EA45> K1ABC +00"),
        ("PJ4/K1ABC <BG7NZL> 73", "PJ4/K1ABC <0FA> 73"),
        ("CQ 007 K1ABC AA01", "CQ 007 K1ABC AA01"),
        ("CQ 999 K1ABC RR99", "CQ 999 K1ABC RR99"),
    ] {
        let p = Payload::pack(input).unwrap();
        assert_eq!(p.message().unwrap().as_str(), expected);
    }
}

#[test]
fn short_division_handles_high_limbs_and_invalid_values() {
    for text in ["?????????????", "Z./+ABCD 0-?W", "123456789ABCD"] {
        let p = Payload::free_text(text).unwrap();
        assert_eq!(p.message().unwrap().as_str(), text);
    }
    let cq = "CQ Z9ZZZZZZZZZ";
    let p = Payload::pack(cq).unwrap();
    assert_eq!(p.message().unwrap().as_str(), cq);
    // These fit the wire fields but exceed the largest base-42/38 strings.
    for bits in [42u128.pow(13) << 6, (38u128.pow(11) << 7) | 12] {
        assert!(Payload::from_bits(bits).unwrap().message().is_none());
    }
}

#[test]
fn standard_fields_round_trip() {
    for msg in [
        "CQ ZZZZ 3DA0ABC KG30",
        "CQ 000 3XA1BC IJ33",
        "QRZ K1ABC",
        "DE BG7NZL AA00",
        "K1ABC BG7NZL R RR99",
        "K1ABC BG7NZL RR73",
        "K1ABC BG7NZL 73",
    ] {
        assert_eq!(Payload::pack(msg).unwrap().message().unwrap().as_str(), msg);
    }
    for db in -50..=50 {
        for roger in ["", "R"] {
            let msg = format!("K1ABC BG7NZL {roger}{db:+03}");
            let p = Payload::pack(&msg).unwrap();
            assert_eq!(p.message().unwrap().as_str(), msg);
        }
    }
}

#[test]
fn no_silent_field_loss() {
    for msg in [
        "",
        "CQ",
        "CQ DX",
        "cq k1abc",
        "CQ K1ABC FN99 EXTRA",
        "CQ K1ABC ZZ10",
        "CQ PJ4/K1ABC FN42",
        "K1ABC BG7NZL -51",
        "K1ABC BG7NZL R+51",
        "K1ABC BG7NZL R -11",
        "CQ <K1ABC>",
        "<K1ABC> <BG7NZL>",
        "<K1ABC> PJ4/BG7NZL -15",
        "K1ABC <BG7NZL",
        "CQ \u{7535}\u{53f0}",
    ] {
        assert!(Payload::pack(msg).is_err(), "{msg}");
    }
    assert_eq!(
        Payload::pack("K1ABC/R BG7NZL/P"),
        Err(EncodeError::MixedSuffixes)
    );
    for text in ["", "  ", "HI!", "ABCDEFGHIJKLMN"] {
        assert_eq!(Payload::free_text(text), Err(EncodeError::FreeText));
    }
    assert!(Payload::telemetry((1 << 71) - 1).is_ok());
    assert_eq!(Payload::telemetry(1 << 71), Err(EncodeError::Telemetry));
}

#[test]
fn byte_order_and_padding() {
    for i in 0..77 {
        let p = Payload::from_bits(1 << (76 - i)).unwrap();
        let mut bytes = [0; 10];
        bytes[i / 8] = 0x80 >> (i % 8);
        assert_eq!(p.to_bytes(), bytes);
        assert_eq!(Payload::from_bytes(bytes), Some(p));
        bytes[9] |= 1;
        assert_eq!(Payload::from_bytes(bytes), None);
    }
}

#[test]
fn learn_only_explicit_calls_from_valid_messages() {
    let mut calls = CallsignTable::<4>::new();
    let standard = Payload::pack("<PJ4/K1ABC> BG7NZL -17").unwrap();
    let nonstandard = Payload::pack("<K1ABC> PJ4/K1ABC 73").unwrap();
    assert_eq!(standard.message().unwrap().as_str(), "<15AE22> BG7NZL -17");
    assert_eq!(
        nonstandard.message_with(&mut calls).unwrap().as_str(),
        "<B23> PJ4/K1ABC 73"
    );
    assert_eq!(calls.resolve12(2851), None);
    assert_eq!(
        standard.message_with(&mut calls).unwrap().as_str(),
        "<PJ4/K1ABC> BG7NZL -17"
    );
    assert_eq!(calls.resolve22(256581), Some("BG7NZL"));
    let cq = Payload::pack("CQ K1ABC").unwrap();
    let invalid = Payload::from_bits(cq.bits() ^ (1 << 3)).unwrap(); // reserved field 32400
    assert!(invalid.message_with(&mut calls).is_none());
    assert_eq!(calls.resolve12(2851), None);
    cq.message_with(&mut calls).unwrap();
    assert_eq!(
        nonstandard.message_with(&mut calls).unwrap().as_str(),
        "<K1ABC> PJ4/K1ABC 73"
    );
}

#[test]
fn hashes_collisions_and_fifo() {
    for (call, expected) in [
        ("K1ABC", (2920267, 2851, 712)),
        ("BG7NZL", (256581, 250, 62)),
        ("PJ4/K1ABC", (1420834, 1387, 346)),
    ] {
        let h = CallsignHash::new(call).unwrap();
        assert_eq!((h.bits22(), h.bits12(), h.bits10()), expected);
    }
    for invalid in ["", "<K1ABC>", "K1 ABC", "BG7NZL/12345", "\u{5c0f}"] {
        assert!(CallsignHash::new(invalid).is_none());
    }
    assert!(!CallsignTable::<0>::new().remember("K1ABC"));
    let mut calls = CallsignTable::<2>::new();
    calls.remember("K2CAA");
    calls.remember("K8SAA");
    assert_eq!(calls.resolve10(113), None);
    assert_eq!(calls.resolve22(463238), Some("K8SAA"));
    calls.remember("K2CAA");
    calls.remember("K0FAA");
    assert_eq!(calls.resolve10(113), Some("K8SAA"));
    calls.remember("K4ACA");
    assert_eq!(calls.resolve12(1514), None);
    let p = Payload::pack("<K0FAA> PJ4/K1ABC 73").unwrap();
    assert_eq!(p.message_with(&mut calls), p.message());
    calls.remember("A0B8Y");
    calls.remember("A8B11J");
    assert_eq!(calls.resolve22(264320), None);
}
