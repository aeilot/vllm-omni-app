# MVP modules

These boundaries define what each component does and how to test it independently. They leave contributor assignments and Rust crate layout open.

## Module map

| Module | Responsibility | First independently testable result |
| --- | --- | --- |
| Realtime transport and protocol | Own the WebSocket, sign in to hosted backends, encode requests, decode events and report connection errors. | A local mock peer exchanges a session event and an audio chunk with the client. |
| Model profiles | Translate protocol events into session actions, advertise capabilities and encode profile-specific commands. | Qwen speech onset signals an interruption. MiniCPM text input is gated by negotiated capabilities. |
| Session and playback | Keep conversation state, enforce mute, track response IDs and playback generations, and decide when to stop or acknowledge audio. | Interrupt reply A, discard its late audio and play reply B exactly once. |
| Replay and diagnostics | Drive the core with synthetic events, a controlled clock and a simulated player. Export redacted timing traces. | Reproduce the Qwen interruption case on Linux with no network or audio hardware. |
| Swift bindings | Expose session commands, events and batched audio through UniFFI. Preserve event order and playback identity. | A Swift test sends an interruption through the bridge and receives a matching stop command. |
| Apple audio | Manage permissions, routes, microphone capture, playback queues and rendered frame counts. | Play a local sample, stop it partway through and report the frames actually rendered. |
| Conversation UI/UX | Design and implement the SwiftUI conversation, backend selection, API key entry, transcript, input controls and audio feedback. | SwiftUI previews show a voice interruption, a typed correction and a profile with text unavailable. |

## Interfaces to agree on first

| Boundary | Input to the session | Output from the session |
| --- | --- | --- |
| Conversation UI | Connect with backend, profile and credentials, disconnect, mute, send text | Connection and conversation state, transcript updates, capabilities, reasons for disabled controls and errors |
| Audio device | Captured PCM batches, capture status, rendered frame counts and final stop reports | Playback batches and targeted stop commands |
| Profile adapter | Normalized events such as speech onset, reply audio and completion | Requests to send input or acknowledge playback |

The Swift bindings carry the UI and audio interfaces. Only the profile and protocol modules need to understand wire event names. Each audio batch needs a known sample format, channel count and sample rate. Playback batches, stops and progress reports carry the same `(response_id, generation)` pair. A final report for a cleared queue can settle its acknowledgement without changing the active queue.

## Parallel development

- **Linux** — Start with the [Qwen replay cases](testing.md#1-replay-session-events-in-rust). Feed synthetic events through the profile adapter and session, then inspect commands sent to a simulated player and transport. Add a local WebSocket peer to test serialization separately. A hosted API key is enough for [profile verification](profiles.md) against a real model.
- **Apple audio and bindings** — Exercise the player with local PCM and the bridge with a simulated player. Both can proceed before a live server is available.
- **UI/UX** — Use a fake session that publishes the same states and capabilities as the core. Keep microphone activity independent of model speech so the interface can show both during full-duplex playback.

Linux is a development and test environment for the MVP. A Linux desktop client remains a possible future project.

## First integration check

Run the same interruption through Rust replay and the Swift bridge. Render 128 frames of reply A at 24 kHz, interrupt it, start reply B and release a delayed decode from A. Both paths should acknowledge 5 ms for A, discard the delayed audio and leave B playing. Then repeat the [device conversation](testing.md#3-run-the-same-conversation-on-each-device) with real audio.
