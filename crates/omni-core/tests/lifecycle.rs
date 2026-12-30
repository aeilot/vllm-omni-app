//! Opening, failing and closing a session.

mod support;

use omni_core::profile::{MiniCpmNative, Profile, Qwen3Vad, SessionConfig, TextUnavailable};
use omni_core::{Disconnect, End, Endpoint, Input, Phase, Session};
use serde_json::{Value, json};
use support::*;

fn config() -> SessionConfig {
    SessionConfig {
        model: Some("my/model".into()),
        instructions: Some("Be brief.".into()),
    }
}

fn first_event(profile: impl Profile + Send + 'static) -> Value {
    let mut replay = Replay::new(profile);
    replay.input(Input::Connected);
    assert_eq!(replay.sent.len(), 1);
    replay.sent.remove(0)
}

fn updated() -> Value {
    json!({"type": "session.updated", "session": {}})
}

#[test]
fn qwen_asks_for_interruptible_server_vad() {
    let event = first_event(Qwen3Vad::new(config()));
    assert_eq!(event["type"], "session.update");
    let session = &event["session"];
    assert_eq!(session["model"], "my/model");
    assert_eq!(session["instructions"], "Be brief.");
    assert_eq!(session["overlap_policy"], "barge_in_on_speech");
    let input = &session["audio"]["input"];
    assert_eq!(input["format"], json!({"type": "audio/pcm", "rate": 24000}));
    assert_eq!(input["turn_detection"]["type"], "server_vad");
    assert_eq!(input["turn_detection"]["interrupt_response"], true);
}

#[test]
fn minicpm_asks_for_automatic_responses() {
    assert_eq!(
        first_event(MiniCpmNative::new(config())),
        json!({"type": "session.update", "session": {
            "modalities": ["audio", "text"],
            "voice": "default",
            "extra_body": {"auto_response": true},
            "instructions": "Be brief.",
        }})
    );
}

/// The server's own default session must never race the one we configure.
#[test]
fn every_profile_opens_its_session_explicitly() {
    let endpoint = Endpoint::parse("wss://host/v1/realtime?autostart=1").unwrap();
    for session in [
        Session::new(Qwen3Vad::new(config())),
        Session::new(MiniCpmNative::new(config())),
    ] {
        assert_eq!(
            session.url(&endpoint).as_str(),
            "wss://host/v1/realtime?duplex=1&model=my%2Fmodel&autostart=0"
        );
    }
}

#[test]
fn input_waits_until_the_server_accepts_the_session() {
    let mut replay = Replay::new(Qwen3Vad::default());
    replay.server(json!({"type": "session.created", "session": {}}));
    replay.input(Input::Captured(pcm(1)));
    replay.input(Input::Heartbeat);
    assert!(replay.sent.is_empty());

    // Later updates do not announce readiness again.
    replay.server(updated());
    replay.server(updated());
    assert_eq!(replay.ready, [Err(TextUnavailable::Unverified)]);
    replay.input(Input::Captured(pcm(1)));
    replay.input(Input::Heartbeat);
    assert_eq!(
        replay.sent_types(),
        ["input_audio_buffer.append", "session.heartbeat"]
    );
}

#[test]
fn any_error_before_the_session_opens_ends_it() {
    let mut replay = Replay::new(Qwen3Vad::default());
    // Handshake errors use a flat shape.
    replay.server(json!({"type": "error", "code": "bad_event", "error": "Unknown voice"}));
    let [End::Failed(error)] = &replay.ended[..] else {
        panic!("expected a failure, got {:?}", replay.ended);
    };
    assert_eq!(error.code.as_deref(), Some("bad_event"));
    assert_eq!(error.message, "Unknown voice");
}

/// "a rejected operation is reported without hanging up the call"
#[test]
fn a_rejected_operation_leaves_the_conversation_running() {
    let mut replay = Replay::qwen().playing_old();
    replay.server(json!({"type": "error", "error": {
        "code": "invalid_image", "message": "Expected a JPEG",
    }}));
    assert_eq!(replay.errors[0].message, "Expected a JPEG");
    assert!(replay.ended.is_empty());
    assert_eq!(replay.active(), Some("old"));
    assert!(replay.session.microphone_upload_enabled());
}

/// "a session-level error still tears the call down"
#[test]
fn a_fatal_error_stops_playback_and_ends_the_session() {
    let mut replay = Replay::qwen().playing_old();
    replay.server(json!({"type": "error", "code": "unknown_session", "error": "Unknown session"}));
    replay.assert_silent();
    assert!(matches!(&replay.ended[..], [End::Failed(error)] if error.fatal));
    assert!(!replay.session.microphone_upload_enabled());

    // Nothing brings it back.
    replay.server(audio("new", NEW));
    replay.input(Input::Captured(pcm(1)));
    replay.input(Input::Close);
    replay.assert_silent();
    assert!(replay.sent.is_empty());
}

#[test]
fn losing_the_connection_silences_the_reply() {
    let mut replay = Replay::minicpm().playing_old();
    let lost = Disconnect::Lost {
        detail: "reset".into(),
    };
    replay.input(Input::Disconnected(lost.clone()));
    replay.assert_silent();
    assert_eq!(replay.ended, [End::Disconnected(lost)]);
    assert!(replay.sent.is_empty(), "the socket is gone");
}

#[test]
fn server_can_end_the_session() {
    let mut replay = Replay::qwen();
    replay.server(json!({"type": "session.closed", "reason": "timeout"}));
    let reason = Some("timeout".into());
    assert_eq!(replay.ended, [End::ClosedByServer { reason }]);
}

#[test]
fn closing_silences_at_once_then_waits_for_confirmation() {
    let confirmations = [
        Input::ServerEvent(json!({"type": "session.closed", "reason": "client_close"})),
        Input::Disconnected(Disconnect::HandshakeTimedOut),
    ];
    for confirmation in confirmations {
        let mut replay = Replay::minicpm().playing_old();
        replay.input(Input::Close);
        replay.assert_silent();
        assert_eq!(replay.session.phase(), Phase::Closing);

        // The user has left, so nothing else may be sent or played.
        replay.server(audio("new", NEW));
        replay.input(Input::Captured(pcm(1)));
        replay.input(Input::Text {
            text: "hello".into(),
            reply: true,
        });
        replay.input(Input::Close);
        replay.assert_silent();
        assert_eq!(replay.sent_types(), ["session.close"]);
        assert!(replay.ended.is_empty());

        replay.input(confirmation);
        assert_eq!(replay.ended, [End::ClosedByUser]);
    }
}

#[test]
fn closing_before_the_session_opens_ends_it_directly() {
    let mut replay = Replay::new(Qwen3Vad::default());
    replay.input(Input::Close);
    assert_eq!(replay.ended, [End::ClosedByUser]);
    assert!(replay.sent.is_empty());
}
