use super::codec::frame_length;
use super::*;

#[test]
fn rejects_wrong_version_without_accepting_commands() {
    let mut command = Vec::new();
    write_command(&mut command, &HostCommand::Present).unwrap();
    for greeting in [
        b"RadianceGUI\0\x09",
        b"RadianceGUI\0\x0a",
        b"RadianceGUI\0\x0b",
        b"RadianceGUI\0\x0c",
        b"RadianceGUI\0\x0d",
    ] {
        let mut buf = greeting.to_vec();
        buf.extend_from_slice(&command);
        let mut stream = buf.as_slice();
        assert_eq!(
            read_hello(&mut stream).unwrap_err().kind(),
            std::io::ErrorKind::InvalidData
        );
        assert_eq!(stream, command);
    }
}
#[test]
fn frames_are_exact_and_do_not_consume_the_next_packet() {
    let mut output = Vec::new();
    let frame = BrowserFrame {
        generation: 0,
        seq: 0,
        width: 2,
        height: 1,
        rgba: vec![255, 0, 1, 2, 3, 4, 5, 6],
    };
    write_event(&mut output, &HostEvent::BrowserFrame(frame)).unwrap();
    write_event(&mut output, &HostEvent::Retired).unwrap();
    let mut source = &output[..];
    let HostEvent::BrowserFrame(frame) = read_event(&mut source).unwrap() else {
        panic!()
    };
    assert_eq!(frame.rgba, [255, 0, 1, 2, 3, 4, 5, 6]);
    assert!(matches!(read_event(&mut source), Ok(HostEvent::Retired)));
    assert!(source.is_empty());
}
#[test]
fn unbounded_lengths_and_short_frames_fail() {
    assert!(read_event(&u32::MAX.to_be_bytes()[..]).is_err());
    let mut output = Vec::new();
    let mut frame = BrowserFrame {
        generation: 0,
        seq: 0,
        width: 10000,
        height: 10000,
        rgba: vec![],
    };
    assert!(frame_length(&frame).is_err());
    frame.width = 1;
    frame.height = 2;
    assert!(write_event(&mut output, &HostEvent::BrowserFrame(frame)).is_err());
    assert!(output.is_empty());
}
#[test]
fn pointer_commands_round_trip() {
    let mut buf = Vec::new();
    let input = BrowserInput::Pointer(Some([10., 20.]));
    write_command(&mut buf, &HostCommand::Input(input.clone())).unwrap();
    let HostCommand::Input(decoded) = read_command(&buf[..]).unwrap() else {
        panic!()
    };
    assert_eq!(decoded, input);
}

#[test]
fn uploads_are_bounded_and_redacted_in_diagnostics() {
    let files = UploadFiles(vec!["/home/example/private.txt".into()]);
    assert!(files.valid(false));
    assert!(!format!("{files:?}").contains("private"));
    assert!(!UploadFiles(vec!["relative.txt".into()]).valid(true));
    assert!(!UploadFiles(vec!["/bad\npath".into()]).valid(true));
    assert!(!UploadFiles(vec!["/a".into(), "/b".into()]).valid(false));
    let mut buf = Vec::new();
    write_command(&mut buf, &HostCommand::UploadResult { id: 7, files }).unwrap();
    let HostCommand::UploadResult { id, files } = read_command(&buf[..]).unwrap() else {
        panic!()
    };
    assert_eq!(id, 7);
    assert_eq!(files.0, vec!["/home/example/private.txt"]);
}

#[test]
fn clipboard_text_is_private_in_both_directions() {
    let sample = "private clipboard fixture";
    for diagnostic in [
        format!(
            "{:?}",
            HostCommand::Input(BrowserInput::Clipboard(sample.into()))
        ),
        format!("{:?}", HostEvent::BrowserClipboard(sample.into())),
    ] {
        assert!(diagnostic.contains("Clipboard"));
        assert!(!diagnostic.contains(sample));
    }
}

#[test]
fn oversize_escaped_command_writes_no_header_or_partial_payload() {
    let mut wire = Vec::new();
    // Every NUL becomes six JSON bytes. Reject the expansion before emission.
    let command = HostCommand::Input(BrowserInput::Clipboard("\0".repeat(400_000)));
    assert_eq!(
        write_command(&mut wire, &command).unwrap_err().kind(),
        std::io::ErrorKind::InvalidData
    );
    assert!(wire.is_empty());
}

#[test]
fn rejects_invalid_frame_dimensions_and_incomplete_pixel_body_from_the_wire() {
    fn header(json: &[u8]) -> Vec<u8> {
        let mut wire = (json.len() as u32).to_be_bytes().to_vec();
        wire.extend_from_slice(json);
        wire
    }
    for (width, height) in [(0, 1), (1, 0), (8193, 1), (8192, 8192)] {
        let json = format!(
            r#"{{"BrowserFrame":{{"generation":1,"seq":1,"width":{width},"height":{height}}}}}"#
        );
        let packet = header(json.as_bytes());
        assert_eq!(
            read_event(&packet[..]).unwrap_err().kind(),
            std::io::ErrorKind::InvalidData
        );
    }
    let mut packet = header(br#"{"BrowserFrame":{"generation":1,"seq":1,"width":2,"height":1}}"#);
    packet.extend_from_slice(&[0; 7]);
    assert_eq!(
        read_event(&packet[..]).unwrap_err().kind(),
        std::io::ErrorKind::UnexpectedEof
    );
}

#[test]
fn custom_catalog_snapshot_and_filter_region_travel_independently() {
    use crate::{
        i18n::{Language, LanguageId, LocaleResource},
        theme::Appearance,
    };

    let language = Language::custom(
        LocaleResource::parse_custom(
            LanguageId::parse("custom-browser-test").unwrap(),
            r#"browser_ui_new_tab = "Localized tab""#,
        )
        .unwrap(),
    );
    let config = Config {
        language,
        filter_region: FilterRegion::Spanish,
        units: Default::default(),
        colors: *Appearance::Dark.colors(),
        profile_root: None,
        catalog_available: true,
        profiles: Default::default(),
        enabled: true,
        memory_saver_secs: None,
        expanded: false,
        blocked: false,
        visible: true,
        text_scale: 1.,
        size: [800, 600],
    };
    let mut buf = Vec::new();
    write_command(&mut buf, &HostCommand::Configure(Box::new(config.clone()))).unwrap();
    let HostCommand::Configure(decoded) = read_command(&buf[..]).unwrap() else {
        panic!("configuration did not round trip");
    };
    assert_eq!(*decoded, config);
    assert_eq!(
        decoded.language.catalog().browser_ui_new_tab,
        "Localized tab"
    );
    assert_eq!(decoded.filter_region, FilterRegion::Spanish);

    let mut legacy = serde_json::to_value(&config).unwrap();
    legacy.as_object_mut().unwrap().remove("filter_region");
    let decoded: Config = serde_json::from_value(legacy).unwrap();
    assert_eq!(decoded.filter_region, FilterRegion::English);
    assert_eq!(decoded.language, config.language);

    let mut stale = config.clone();
    stale.catalog_available = false;
    let mut buffer = Vec::new();
    write_command(&mut buffer, &HostCommand::Configure(Box::new(stale))).unwrap();
    let HostCommand::Configure(decoded) = read_command(&buffer[..]).unwrap() else {
        panic!("stale configuration did not round trip");
    };
    assert!(!decoded.catalog_available);
    let mut incomplete = serde_json::to_value(config.clone()).unwrap();
    incomplete
        .as_object_mut()
        .unwrap()
        .remove("catalog_available");
    assert!(serde_json::from_value::<Config>(incomplete).is_err());

    let snapshot = serde_json::to_value(config.language.catalog()).unwrap();
    let mut incomplete = snapshot.clone();
    incomplete
        .as_object_mut()
        .unwrap()
        .remove("browser_ui_new_tab");
    assert!(serde_json::from_value::<crate::i18n::Catalog>(incomplete).is_err());
    let mut invalid = snapshot;
    invalid["browser_ui_new_tab"] = serde_json::json!(["not a label"]);
    assert!(serde_json::from_value::<crate::i18n::Catalog>(invalid).is_err());
}

#[test]
fn shortcut_actions_roundtrip_as_a_bounded_enum() {
    use radiance_browser::ShortcutAction;
    for action in ShortcutAction::ALL {
        let mut wire = Vec::new();
        write_command(&mut wire, &HostCommand::Shortcut(action)).unwrap();
        assert!(
            matches!(read_command(&wire[..]), Ok(HostCommand::Shortcut(decoded)) if decoded == action)
        );
    }
}

#[test]
fn shortcut_commands_reject_unknown_actions_and_arguments() {
    for json in [
        r#"{"Shortcut":"UnknownAction"}"#,
        r#"{"Shortcut":{"NewTab":{"url":"about:blank"}}}"#,
    ] {
        let mut wire = (json.len() as u32).to_be_bytes().to_vec();
        wire.extend_from_slice(json.as_bytes());
        assert_eq!(
            read_command(&wire[..]).unwrap_err().kind(),
            std::io::ErrorKind::InvalidData
        );
    }
}

#[test]
fn credited_frames_require_a_nonzero_sequence() {
    let frame = BrowserFrame {
        generation: 5,
        seq: 0,
        width: 1,
        height: 1,
        rgba: vec![0; 4],
    };
    assert!(frame_length(&frame).is_err());
}

#[test]
fn keymap_handshake_is_versioned_ordered_and_redacted() {
    let input = BrowserInput::InstallKeymap {
        token: 27,
        map: "private-map".into(),
    };
    assert!(!format!("{input:?}").contains("private-map"));
    let mut wire = Vec::new();
    write_command(&mut wire, &HostCommand::Input(input.clone())).unwrap();
    let HostCommand::Input(decoded) = read_command(&wire[..]).unwrap() else {
        panic!("expected keymap install");
    };
    assert_eq!(decoded, input);
    wire.clear();
    write_event(
        &mut wire,
        &HostEvent::KeymapReady {
            token: 27,
            success: false,
        },
    )
    .unwrap();
    assert!(matches!(
        read_event(&wire[..]).unwrap(),
        HostEvent::KeymapReady {
            token: 27,
            success: false
        }
    ));
}

#[test]
fn direct_intent_contains_only_a_validated_private_url() {
    let intent = DirectDownloadIntent {
        serial: 1,
        url: "https://example.test/file?signature=private-canary".into(),
    };
    assert!(intent.valid());
    assert!(!format!("{intent:?}").contains("private-canary"));
    let mut wire = Vec::new();
    write_event(&mut wire, &HostEvent::DirectDownloadIntent(intent.clone())).unwrap();
    let json: serde_json::Value = serde_json::from_slice(&wire[4..]).unwrap();
    assert_eq!(json["DirectDownloadIntent"].as_object().unwrap().len(), 2);
    let HostEvent::DirectDownloadIntent(decoded) = read_event(&wire[..]).unwrap() else {
        panic!("expected direct intent");
    };
    assert_eq!(decoded, intent);
    assert!(
        !DirectDownloadIntent {
            serial: 0,
            url: intent.url.clone()
        }
        .valid()
    );
    for url in [
        "javascript:alert(1)".into(),
        "https://user:pass@example.test/file".into(),
        "https://example.test/file#fragment".into(),
        "https://example.test/file\n".into(),
        "https://example.test/a b".into(),
        format!("https://example.test/{}", "a".repeat(64 * 1024)),
    ] {
        let event = HostEvent::DirectDownloadIntent(DirectDownloadIntent { serial: 1, url });
        let mut rejected = Vec::new();
        assert!(write_event(&mut rejected, &event).is_err());
        assert!(rejected.is_empty());
        let json = serde_json::to_vec(&event).unwrap();
        let mut rejected = (json.len() as u32).to_be_bytes().to_vec();
        rejected.extend(json);
        assert!(read_event(&rejected[..]).is_err());
    }
    let forged =
        br#"{"DirectDownloadIntent":{"serial":1,"url":"https://example.test/file","cookie":"secret"}}"#;
    let mut packet = (forged.len() as u32).to_be_bytes().to_vec();
    packet.extend(forged);
    assert!(read_event(&packet[..]).is_err());
}
