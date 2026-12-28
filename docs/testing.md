# MVP test plan

The goal is to verify that an interruption stops playback and that voice and text share one session. The Rust replay cases run today. The live API, Swift and device tests are planned, and no app results are available yet.

## 1. Replay session events in Rust

Start with the [Qwen Web UI interruption tests](https://github.com/vllm-project/vllm-omni/blob/99214dfcfe1a280762f4753ac4cfaa8d80b43e79/tests/examples/test_realtime_web_profiles.cjs#L1449-L1528). Use synthetic events and a simulated player so the suite can run on Linux without SwiftUI, Apple audio APIs or a live model.

| Replay case | Expected outcome |
| --- | --- |
| Interrupt after rendering 128 frames at 24 kHz with more audio queued | Clear the queue, acknowledge 5 ms for the interrupted response and keep microphone uploads enabled. |
| Repeat after the server signals generation completion | The player still stops. No old samples resume. |
| Cancel while a decode is pending, start the next reply, then release the decode | The next reply starts without waiting. The late decode adds no frames. |
| Deliver old chunks, player callbacks or a cancellation during the next reply | The new queue and its playback progress remain unchanged. |
| Deliver duplicate completion events | Each reply completes at most once. |
| Append MiniCPM text between two parts of a microphone unit | The text can be processed while the partial audio remains buffered. Later audio completes the unit without losing samples. |

These cases are covered by [`qwen_interruption.rs`](../crates/omni-core/tests/qwen_interruption.rs) and [`minicpm.rs`](../crates/omni-core/tests/minicpm.rs). Run them with `cargo test`. The MiniCPM text cases check submission order against a small model of the server's rules, not a live server. Acknowledged time rounds to the nearest millisecond, as in the Web UI, so 128 frames at 24 kHz (5.33 ms) count as 5 ms.

The MiniCPM suite also ports the [Web UI playback events](https://github.com/vllm-project/vllm-omni/blob/99214dfcfe1a280762f4753ac4cfaa8d80b43e79/tests/examples/test_realtime_web_profiles.cjs#L663-L685). It checks the [profile-specific ordering rules](profiles.md) with both complete and partial audio units. Once the Web UI and Rust can replay the same cases, propose language-neutral fixtures upstream.

### Connection tests

[`lifecycle.rs`](../crates/omni-core/tests/lifecycle.rs) replays opening, failing and closing a session without a network. [`mock_server.rs`](../crates/omni-client/tests/mock_server.rs) repeats the important cases over real sockets against a scripted local server, including timeouts, a server that stops responding, a stalled upload and an untrusted certificate. No live server or hosted API has been tested yet.

### Live API checks

Before any Apple client exists, a command-line tool can run the [device conversation](#3-run-the-same-conversation-on-each-device) against a real model. It plays recorded or synthesized speech at real-time pace, simulates the player and records a redacted trace. Start with Fish Audio Realtime1-Mini.

Keep these checks out of `cargo test`. They need a personal API key and cost money. Read the key from the environment, limit the length of each session, and never use a real person's recording without permission. Record the provider, model name and date, since a hosted model can change without notice.

Results from a hosted API say nothing about vLLM-Omni. The stop behavior and playback reports described for MiniCPM-o still need a self-hosted server.

## 2. Exercise the Swift bindings

Replay an interruption through the Swift bindings with a simulated native player. Check that the player receives the stop command for the correct response and playback generation. Return a partial frame count and inspect the outgoing acknowledgement. Discarded frames must contribute zero playback time. Mute during capture and verify that no further microphone data leaves the client.

## 3. Run the same conversation on each device

Start a fresh session for each row. Confirm that one spoken request and reply work through the microphone and speaker. Keep the session open throughout the following steps.

1. Say “I’m taking the train to Kyoto. Tell me a long story about the city.”
2. While the story is playing, say “Stop.” If a MiniCPM reply continues, note that and press the stop button.
3. Type “Change my destination to Osaka.”
4. Ask aloud “Where am I going, and how am I getting there?”

Hosted runs come first. The self-hosted rows match the RFC.

| Device | Backend | Playback | Session | Recall | Redacted trace |
| --- | --- | --- | --- | --- | --- |
| Command line | Fish Realtime1-Mini | Not run | Not run | Not run | Pending |
| Mac | Fish Realtime1-Mini | Not run | Not run | Not run | Pending |
| iPhone | Fish Realtime1-Mini | Not run | Not run | Not run | Pending |
| Mac | `minicpm-native` | Not run | Not run | Not run | Pending |
| Mac | `qwen3-turn --vad` | Not run | Not run | Not run | Pending |
| iPhone | `minicpm-native` | Not run | Not run | Not run | Pending |
| iPhone | `qwen3-turn --vad` | Not run | Not run | Not run | Pending |

Score each check independently.

- **Playback** passes if the story stops and never resumes.
- **Session** passes if the server accepts the typed correction in the original session. Mark it **unverified** if acceptance cannot be observed, even when recall passes.
- **Recall** passes if the answer mentions both Osaka and the train. Only the spoken prompt supplied the means of travel.

Mark unavailable operations **unsupported** and explain which step was blocked. Leave any dependent checks that could not be performed as **not run**.

## 4. Report timing and evidence

Record the device model, OS version, server revision or hosted model name, profile settings and playback buffer size for each run. Attach one redacted trace per row with event times and pseudonymous identifiers. Exclude credentials, message contents and media.

Measure interruption latency from receipt of the interruption signal to the last rendered sample of the old reply. If only the queue-clear time is observable, label it separately and leave rendered latency unverified. Count playback underruns as well. Smaller buffers may shorten audible interruptions while causing more underruns. Where possible, compare both measures with the Web UI on the same device and server revision.
