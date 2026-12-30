# Shared interruption cases

Each JSON file is one conversation that any client can replay. It names no language, player or test framework, so the Rust core and the vLLM-Omni Web UI can run the same file and must end in the same state. [`shared_fixtures.rs`](../shared_fixtures.rs) replays them here.

A runner opens a session with `profile` and `turn_mode`, then carries out `steps` in order, once per entry in `variants`. It should fail on a step or an expectation it does not know.

| Step | Meaning |
| --- | --- |
| `receive` | Deliver `event` from the server and let the client settle. |
| `receive_audio` | Deliver one `response.output_audio.delta` with `frames` samples of 16-bit PCM at `sample_rate_hz`. The samples must not be zero. |
| `receive_variant_events` | Deliver the `events` of the current variant. |
| `render` | Run the player until it has rendered `frames` more frames of reply audio. A silent lead-in from a jitter buffer does not count. Count the frames taken from the queue, not the samples that differ from zero, since a fade-in starts at zero. |
| `render_silence` | Run the player for `frames` frames. All of them must be silent. |
| `expect` | Compare every field listed with the client. |

| Expectation | Meaning |
| --- | --- |
| `rendered_frames` | Frames of reply audio the player has rendered since the start. |
| `queued_frames` | Frames that wait in the player and have not been rendered. |
| `acknowledged` | Every `playback.ack` sent so far, in order. Milliseconds round to the nearest one, so 128 frames at 24 kHz (5.33 ms) are 5 ms. |
| `microphone_open` | Whether captured audio would be uploaded now. |
