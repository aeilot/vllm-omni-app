# MVP test plan

The goal is to verify that an interruption stops playback and that voice and text share one session. The Rust replay cases run today. The tool for live API checks has held the test conversation with Fish Audio. The Swift bindings and native audio are tested against a local server. The conversation has passed on a Mac with the command-line tool and with the app, and on an iPhone with the app.

## 1. Replay session events in Rust

Start with the [Qwen Web UI interruption tests](https://github.com/vllm-project/vllm-omni/blob/99214dfcfe1a280762f4753ac4cfaa8d80b43e79/tests/examples/test_realtime_web_profiles.cjs#L1449-L1528). Use synthetic events and a simulated player so the suite can run on Linux without SwiftUI, Apple audio APIs or a live model.

| Replay case | Expected outcome |
| --- | --- |
| Interrupt after rendering 256 frames at 24 kHz with more audio queued | Clear the queue, acknowledge 11 ms for the interrupted response and keep microphone uploads enabled. |
| Repeat after the server signals generation completion | The player still stops. No old samples resume. |
| Cancel while a decode is pending, start the next reply, then release the decode | The next reply starts without waiting. The late decode adds no frames. |
| Deliver old chunks, player callbacks or a cancellation during the next reply | The new queue and its playback progress remain unchanged. |
| Deliver duplicate completion events | Each reply completes at most once. |
| Stop a Fish reply before and after the server finishes it | Playback stops both times. `response.cancel` is sent only the first time, since it could otherwise stop the next reply. |
| Append MiniCPM text between two parts of a microphone unit | The text can be processed while the partial audio remains buffered. Later audio completes the unit without losing samples. |

These cases are covered by [`shared_fixtures.rs`](../crates/omni-core/tests/shared_fixtures.rs), [`qwen_interruption.rs`](../crates/omni-core/tests/qwen_interruption.rs), [`minicpm.rs`](../crates/omni-core/tests/minicpm.rs) and [`fish.rs`](../crates/omni-core/tests/fish.rs). Run them with `cargo test`. The MiniCPM text cases check submission order against a small model of the server's rules, not a live server. The Fish cases follow the event order in its documentation. Acknowledged time rounds to the nearest millisecond, as in the Web UI, so 256 frames at 24 kHz (10.67 ms) count as 11 ms.

The MiniCPM suite also ports the [Web UI playback events](https://github.com/vllm-project/vllm-omni/blob/99214dfcfe1a280762f4753ac4cfaa8d80b43e79/tests/examples/test_realtime_web_profiles.cjs#L663-L685). It checks the [profile-specific ordering rules](profiles.md) with both complete and partial audio units.

### Cases shared with the Web UI

The first two cases in the table come from [one JSON file](../crates/omni-core/tests/fixtures/speech_interrupts_reply.json) that names no language or player. Its [format](../crates/omni-core/tests/fixtures/README.md) keeps rendered frames apart from queued ones, so a client cannot pass by acknowledging audio that nobody heard. The Web UI's own player passed the same file on 30 December 2026 at upstream revision `683a56f9`. That runner is not part of either repository yet.

### Connection tests

[`lifecycle.rs`](../crates/omni-core/tests/lifecycle.rs) replays opening, failing and closing a session without a network. [`mock_server.rs`](../crates/omni-client/tests/mock_server.rs) repeats the important cases over real sockets against a scripted local server, including timeouts, a server that stops responding, a stalled upload and an untrusted certificate. Unit tests in `omni-client` check that an API key reaches the server only in its header and is never sent unencrypted. They use no live server.

### Live API checks

Before any Apple client exists, [`omni-live`](../crates/omni-live) runs the [device conversation](#4-run-the-same-conversation-on-each-device) against Fish Audio Realtime1-Mini. It plays recorded or synthesized speech at real-time pace, simulates the player and saves a redacted trace.

On a Mac, synthesize the speech once. The `live` folder is ignored by Git.

```sh
mkdir -p live
say -v Samantha --data-format=LEI16@24000 -o live/story.wav "I'm taking the train to Kyoto. Tell me a long story about the city."
say -v Samantha --data-format=LEI16@24000 -o live/stop.wav "Stop."
say -v Samantha --data-format=LEI16@24000 -o live/question.wav "Where am I going, and how am I getting there?"
```

Put a Fish Audio key with the `realtime:write` scope in `FISH_API_KEY`, then start the call. In zsh, `read -rs` keeps the key out of the shell history.

```sh
read -rs FISH_API_KEY && export FISH_API_KEY
cargo run -p omni-live -- live --trace live/fish-1.json
```

A run should take one to two minutes and cost a few cents. It hangs up after 180 seconds unless `--max-seconds` says otherwise. The words of the model appear in the terminal only.

The tool judges the three checks below, then tries two things the documentation leaves open. It asks a typed question in the middle of the call, and it mutes right after a spoken question. It cannot tell a new answer from a continued story, so it reports playback as unverified if the model talks for five seconds or more after “Stop.” The simulated player goes silent at once, so its timing shows how fast the server reacts and not how a device would sound.

Its own tests hold the conversation with a scripted model in simulated time.

Keep these checks out of `cargo test`. They need a personal API key and cost money. Read the key from the environment, limit the length of each session, and never use a real person's recording without permission. Record the provider, model name and date, since a hosted model can change without notice.

Results from a hosted API say nothing about vLLM-Omni. The stop behavior and playback reports described for MiniCPM-o still need a self-hosted server.

## 2. Exercise the Swift bindings

[`ConversationTests.swift`](../apple/Tests/OmniCoreTests/ConversationTests.swift) runs conversations through the bindings, the core and a real socket to a WebSocket server on the same device. A simulated player stands in for native audio.

- An interruption stops the correct response and playback generation. The player returns a partial frame count, and discarded frames add nothing to the acknowledgement. This is the [first integration check](modules.md#first-integration-check).
- Nothing captured while muted leaves the client. Audio captured before muting still does.
- Typed text is available only where the server offers it, and arrives unchanged.
- No event follows the end of a conversation, and releasing one hangs up.
- Bad addresses and keys are refused, and a key never travels unencrypted.

Run them with `apple/build-core.sh` and `swift test --package-path apple`. CI also runs them on an iPhone simulator.

## 3. Test native audio

[`AudioTests.swift`](../apple/Tests/OmniCoreTests/AudioTests.swift) runs with `swift test` and needs no audio hardware. The audio engine renders on demand, so the tests can compare the samples that would reach the speaker.

- An interruption over a local server silences the speaker, and the acknowledgement matches what was rendered.
- A reply waits for its cushion, a short one plays once it is complete, and one that runs dry builds the cushion up again.
- Captured audio arrives at the rate the backend asked for.
- The trace of an interrupted reply says how much was heard and how fast the queue was cleared.

Echo cancellation and real devices need a person. Echo cancellation made the recording 28 dB quieter on a MacBook Air, and in two calls the model never interrupted itself. On a Mac, this plays a recording and measures how much of it the microphone picks up. It sends and saves nothing.

```sh
swift run --package-path apple omni-talk check live/story.wav
```

Then talk to Fish Audio. The tool reads the key from `FISH_API_KEY` or asks for it. This sends what the microphone hears to Fish Audio, costs about $1.20 per hour and hangs up after three minutes.

```sh
swift run --package-path apple omni-talk
```

### The interface

[`CallModelTests.swift`](../apple/Tests/OmniCoreTests/CallModelTests.swift) drives the state behind the views against a local server, without a microphone. It checks that interrupted replies are marked, that text is offered only where the server takes it, and that a call that never began explains why. The SwiftUI previews in [`OmniUI`](../apple/Sources/OmniUI) show a voice interruption, a typed correction and a profile with text unavailable.

A simulator uses the Mac's microphone and has no phone calls or headphones, so it cannot stand in for an iPhone. These passed on an iPhone on 29 December 2026. Check them again when the audio code changes:

- Leaving the app or locking the phone hangs up, and the app says so when you return. The screen does not lock by itself during a call.
- The model does not interrupt itself through the loudspeaker.
- The conversation goes on after an alarm, and after headphones are connected or removed.

## 4. Run the same conversation on each device

Start a fresh session for each row. Confirm that one spoken request and reply work through the microphone and speaker. Keep the session open throughout the following steps.

1. Say “I’m taking the train to Kyoto. Tell me a long story about the city.”
2. While the story is playing, say “Stop.” If a MiniCPM reply continues, note that and press the stop button.
3. Type “Change my destination to Osaka.”
4. Ask aloud “Where am I going, and how am I getting there?”

Hosted runs come first. The self-hosted rows match the RFC. The first four rows are from 29 December 2026. A second run of the command-line row left playback unverified, because the model apologized for more than five seconds after “Stop.”

| Device | Backend | Playback | Session | Recall | Redacted trace |
| --- | --- | --- | --- | --- | --- |
| Command line, synthetic speech | Fish Realtime1-Mini | Passed | Passed | Passed | Not published |
| Mac, `omni-talk` | Fish Realtime1-Mini | Passed | Passed | Passed | Not recorded |
| Mac app | Fish Realtime1-Mini | Passed | Passed | Passed | Not published |
| iPhone | Fish Realtime1-Mini | Passed | Passed | Passed | Not recorded |
| Mac | `minicpm-native` | Not run | Not run | Not run | Pending |
| Mac | `qwen3-turn --vad` | Not run | Not run | Not run | Pending |
| iPhone | `minicpm-native` | Not run | Not run | Not run | Pending |
| iPhone | `qwen3-turn --vad` | Not run | Not run | Not run | Pending |

Score each check independently.

- **Playback** passes if the story stops and never resumes.
- **Session** passes if the server accepts the typed correction in the original session. Mark it **unverified** if acceptance cannot be observed, even when recall passes.
- **Recall** passes if the answer mentions both Osaka and the train. Only the spoken prompt supplied the means of travel.

Mark unavailable operations **unsupported** and explain which step was blocked. Leave any dependent checks that could not be performed as **not run**.

## 5. Report timing and evidence

Record the device model, OS version, server revision or hosted model name, profile settings and playback buffer size for each run. Attach one redacted trace per row with event times and pseudonymous identifiers. Exclude credentials, message contents and media.

The app offers to save such a trace when a call ends. It stays on the device unless someone shares the file. Traces from the app have these fields:

| Field | Meaning |
| --- | --- |
| `at_ms` | Milliseconds since the app started connecting. |
| `input_modes` | What the server says it takes, in `ready`. Left out if it lists nothing, as hosted APIs may. |
| `text_input` | Whether typed text is `available`, in `ready`, or the reason why not. |
| `playback_ack` | The client queued a `playback.ack` for sending. `played_ms` is the time it reported. Backends that track playback themselves get none. |
| `stopped` | The core received an interruption and told the player to stop. |
| `queue_clear_ms` | Time from `stopped` until the player had dropped its queue. |
| `heard_ms` | How much of a reply the player handed to the device. |
| `output_latency_ms` | The driver's own estimate of the delay from the device's buffer to the speaker, including one buffer. Read when the call ends and left out if unknown. |
| `buffer_ms`, `ran_dry` | Audio collected before a reply starts, and how often a reply ran out of it. |

`queue_clear_ms` is not the rendered latency. The device still plays what it already holds, for about `output_latency_ms`. Their sum is an estimate, and a measurement needs a recording of the speaker. A trace also cannot show how long the server took to notice that the user spoke, because it does not record the user's voice.

Measure interruption latency from receipt of the interruption signal to the last rendered sample of the old reply. If only the queue-clear time is observable, label it separately and leave rendered latency unverified. Count playback underruns as well. Smaller buffers may shorten audible interruptions while causing more underruns. Where possible, compare both measures with the Web UI on the same device and server revision.
