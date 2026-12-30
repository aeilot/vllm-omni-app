//! Fish Audio's hosted API, replayed from its documented event order.

mod support;

use omni_core::profile::{FishRealtime, SessionConfig, TextUnavailable};
use omni_core::{End, Endpoint, Input, Session};
use serde_json::{Value, json};
use support::*;

/// Fish sends no format with its audio. It is what `session.update` asked for.
fn delta(response_id: &str, level: i16) -> Value {
    let mut event = audio(response_id, level);
    let fields = event.as_object_mut().unwrap();
    fields.remove("format");
    fields.remove("sample_rate_hz");
    event
}

fn playing_old() -> Replay {
    let mut replay = Replay::fish();
    replay.server(created("old"));
    replay.server(delta("old", OLD));
    assert_eq!(replay.render(128), vec![OLD; 128]);
    replay
}

fn text(reply: bool) -> Input {
    Input::Text {
        text: "Change my destination to Osaka.".into(),
        reply,
    }
}

fn correction() -> Value {
    json!({"type": "conversation.item.create", "item": {
        "type": "message",
        "role": "user",
        "content": [{"type": "input_text", "text": "Change my destination to Osaka."}],
    }})
}

#[test]
fn opens_a_session_with_only_documented_settings() {
    let endpoint = Endpoint::parse(FishRealtime::ADDRESS).unwrap();
    assert_eq!(
        Session::new(FishRealtime::default())
            .url(&endpoint)
            .as_str(),
        "wss://api.fish.audio/v1/realtime?model=realtime-1-mini"
    );

    let mut replay = Replay::new(FishRealtime::new(SessionConfig {
        model: None,
        instructions: Some("Be brief.".into()),
    }));
    replay.input(Input::Connected);
    let format = json!({"type": "audio/pcm", "rate": 24000});
    assert_eq!(
        replay.sent,
        [json!({"type": "session.update", "session": {
            "type": "realtime",
            "audio": {"input": {"format": format}, "output": {"format": format}},
            "fish": {"audio_lead_ms": 300},
            "instructions": "Be brief.",
        }})]
    );
}

#[test]
fn audio_waits_until_its_format_is_settled() {
    let mut replay = Replay::new(FishRealtime::default());
    replay.server(json!({"type": "session.created", "session": {}}));
    replay.input(Input::Captured(pcm(1)));
    assert!(replay.sent.is_empty());

    replay.server(json!({"type": "session.updated", "session": {}}));
    replay.input(Input::Captured(pcm(1)));
    assert_eq!(replay.sent_types(), ["input_audio_buffer.append"]);
}

/// The model waits for a pause before it answers, and a client that sends
/// nothing never pauses.
#[test]
fn muting_uploads_silence_in_place_of_the_microphone() {
    let mut replay = Replay::fish();
    replay.input(Input::SetMuted(true));
    assert!(!replay.session.microphone_upload_enabled());
    replay.input(Input::Captured(pcm(1)));
    replay.input(Input::SetMuted(false));
    replay.input(Input::Captured(pcm(1)));

    let uploads: Vec<_> = replay.sent.iter().map(|event| &event["audio"]).collect();
    assert_eq!(uploads, [&audio("", 0)["delta"], &audio("", 1)["delta"]]);
}

#[test]
fn nothing_is_uploaded_before_the_session_opens_even_when_muted() {
    let mut replay = Replay::new(FishRealtime::default());
    replay.input(Input::SetMuted(true));
    replay.input(Input::Captured(pcm(1)));
    assert!(replay.sent.is_empty());
}

#[test]
fn speech_silences_the_reply_and_the_next_one_plays() {
    let mut replay = playing_old();
    replay.server(speech_started());
    replay.assert_silent();
    assert_eq!(replay.interrupted, ["old"]);
    assert!(replay.session.microphone_upload_enabled());

    // The server confirms late, then answers what the user said.
    replay.server(delta("old", LATE));
    replay.server(done("old", "cancelled"));
    replay.assert_silent();
    replay.server(created("new"));
    replay.server(delta("new", NEW));
    assert_eq!(replay.render(128), vec![NEW; 128]);

    // The server works out for itself what was heard.
    assert!(replay.sent.is_empty(), "{:?}", replay.sent_types());
}

#[test]
fn a_reply_that_plays_to_its_end_sends_nothing() {
    let mut replay = playing_old();
    replay.server(audio_done("old"));
    replay.server(done("old", "completed"));
    replay.render(RATE as usize);
    assert_eq!(replay.completed, ["old"]);
    assert!(replay.sent.is_empty(), "{:?}", replay.sent_types());
}

/// `response.cancel` names no reply, so a late one could stop the next.
#[test]
fn stopping_cancels_only_a_reply_the_server_is_still_sending() {
    let mut replay = playing_old();
    replay.input(Input::Interrupt);
    replay.assert_silent();
    assert_eq!(replay.sent, [json!({"type": "response.cancel"})]);

    let mut replay = playing_old();
    replay.server(done("old", "completed"));
    replay.input(Input::Interrupt);
    replay.assert_silent();
    assert!(replay.sent.is_empty());
}

#[test]
fn typed_correction_stops_the_reply_then_joins_the_conversation() {
    let mut replay = playing_old();
    replay.input(text(false));
    replay.assert_silent();
    assert_eq!(
        replay.sent,
        [json!({"type": "response.cancel"}), correction()]
    );
    replay.server(delta("old", LATE));
    replay.assert_silent();
}

#[test]
fn typed_question_asks_for_an_answer() {
    let mut replay = Replay::fish();
    replay.input(text(true));
    assert_eq!(
        replay.sent,
        [correction(), json!({"type": "response.create"})]
    );
}

#[test]
fn text_waits_for_the_session() {
    let mut replay = Replay::new(FishRealtime::default());
    assert_eq!(replay.session.text_input(), Err(TextUnavailable::NotReady));
    replay.input(text(false));
    assert_eq!(replay.rejected, [TextUnavailable::NotReady]);
    assert!(replay.sent.is_empty());
    assert_eq!(Replay::fish().ready, [Ok(())]);
}

#[test]
fn closing_needs_no_confirmation_and_heartbeats_are_not_sent() {
    let mut replay = playing_old();
    replay.input(Input::Heartbeat);
    replay.input(Input::Close);
    replay.assert_silent();
    assert_eq!(replay.ended, [End::ClosedByUser]);
    assert!(replay.sent.is_empty(), "{:?}", replay.sent_types());
}

#[test]
fn only_errors_that_close_the_connection_end_the_session() {
    let error = |code: &str| json!({"type": "error", "error": {"code": code, "message": "m"}});

    let mut replay = playing_old();
    replay.server(error("item_too_large"));
    assert_eq!(replay.errors.len(), 1);
    assert_eq!(replay.active(), Some("old"));

    replay.server(error("engine_failed"));
    replay.assert_silent();
    assert!(matches!(&replay.ended[..], [End::Failed(error)] if error.fatal));

    // Every session was busy, so none was created.
    let mut replay = Replay::new(FishRealtime::default());
    replay.server(error("no_free_session"));
    assert!(matches!(&replay.ended[..], [End::Failed(_)]));
}

fn words(response_id: &str, text: &str) -> Value {
    json!({"type": "response.output_audio_transcript.delta",
        "response_id": response_id, "delta": text})
}

#[test]
fn words_follow_their_reply_until_it_is_interrupted() {
    let mut replay = Replay::fish();
    replay.server(created("old"));
    replay.server(words("old", "Kyoto is"));
    replay.server(speech_started());
    replay.server(words("old", " an old city."));
    replay.server(created("new"));
    replay.server(words("new", "Sure."));
    assert_eq!(
        replay.text,
        [
            ("old".to_owned(), "Kyoto is".to_owned()),
            ("new".to_owned(), "Sure.".to_owned())
        ]
    );
}

#[test]
fn only_typed_text_counts_as_accepted_text() {
    let added = |role: &str, content: &str| {
        json!({"type": "conversation.item.added", "item": {
            "type": "message", "role": role, "content": [{"type": content}]}})
    };
    let mut replay = Replay::fish();
    replay.server(added("user", "input_audio"));
    replay.server(added("assistant", "output_audio"));
    assert_eq!(replay.accepted, 0);
    replay.server(added("user", "input_text"));
    assert_eq!(replay.accepted, 1);
}
