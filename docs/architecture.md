# Client architecture

The product is a native client for macOS and iOS. Beneath it, a harness written in Rust runs the conversation with a full-duplex model. The [RFC](https://github.com/vllm-project/vllm-omni/issues/13138) proposes one Rust session implementation shared by both. Each device opens its own session with the backend the user selected, either a hosted API or their own vLLM-Omni server. The RFC describes only vLLM-Omni. Hosted backends extend it and use the same session logic.

```mermaid
flowchart LR
    subgraph Apple["macOS or iOS"]
        UI[SwiftUI conversation view]
        Audio[Native capture and playback]
    end
    subgraph Rust["Harness (Rust core)"]
        Session[Session and playback state]
        Adapter[Profile adapter]
        Session <--> Adapter
    end
    UI <-->|Commands and events| Session
    Audio <-->|Audio and rendered frame counts| Session
    Adapter <-->|WebSocket| Hosted["Hosted realtime APIs"]
    Adapter <-->|WebSocket| Server["Your vLLM-Omni server"]
```

## Session ownership

SwiftUI presents the transcript, microphone controls and text composer together. It shows when the model is listening, speaking or waiting for input. Switching input methods leaves the socket and conversation history intact. The [profile adapter](profiles.md) tells the view which controls are available and why an operation may be unavailable.

The native audio layer owns microphone permissions, routing, capture and playback. The microphone and the speaker share one audio engine, so the system's echo cancellation can take the model's voice out of what the microphone hears. Without it, the model would interrupt itself. A reply starts once 100 ms of it has arrived, which hides small gaps in delivery. The realtime threads only copy samples to and from two buffers. A timer moves audio and playback reports between those buffers and the core every 20 ms.

The Swift bindings use UniFFI. Audio crosses the Swift–Rust boundary in batches, which belongs outside the realtime audio callback.

The app starts a conversation, then waits for one event at a time and carries it out before asking for the next. This keeps a stop behind the audio it follows. Calls into Rust only add to a queue and never block. Each conversation runs on its own thread, so a busy interface cannot delay the core. It ends when the app closes or releases it.

Rust owns the WebSocket, response tracking, interruption decisions and event replay. Keeping these together lets contributors reproduce timing bugs on Linux and reuse fixes across clients. The cost is an extra toolchain and debugging across the language boundary. Any future platform would still need bindings, a UI and native media integration.

## What belongs in the core

The core holds every decision that should be the same in all apps and for all backends. It does no I/O of its own in `omni-core`, so each decision can be replayed. A host supplies audio devices, a screen and a place to keep keys, then carries out the core's commands.

Something belongs in the core if two apps would otherwise have to implement it twice and could disagree. It belongs in a profile if only one backend needs it, and in the app if it depends on the platform.

Tool calls would extend the core in the same way, with the core tracking each call and the app or an agent running it. They are outside the MVP.

## One harness, several protocols

Backends share a purpose but not a wire protocol. They differ in how a session opens, how the user signs in, what signals an interruption and whether the server wants playback reports. A profile hides those differences. The session, player and interface see the same actions whichever backend is in use, so a fix for late audio applies to all of them.

A profile may report that a backend cannot do something. It should never imitate a missing feature in a way that changes what the model hears.

## Interrupting a reply

A server can finish generating a reply while the device still has seconds of audio queued. The client therefore tracks generation completion and playback separately.

1. Associate each playback queue with the server's `response_id` and a local playback generation. The generation identifies one lifetime of the queue. Carry both through asynchronous decoding and player callbacks.
2. When the adapter signals an interruption, mark the affected reply as interrupted, invalidate its playback generation and tell the player to stop and clear that queue. Keep microphone input available unless muted.
3. If the backend accepts playback reports, use the player's final rendered frame count for that reply to send `playback.ack`. Exclude frames discarded from the queue. Some hosted APIs track playback themselves and need no report.
4. Reject late chunks for the interrupted response and decode results from the invalidated generation. A delayed cancellation or callback for the old reply must leave the next reply alone. Record any case where the client cannot reliably identify stale audio.

The [replay tests](testing.md) exercise these transitions even when generation has already finished.

## Endpoint and privacy

Show the selected endpoint before capture begins. Use secure WebSockets (`wss://`) for remote connections. The client refuses an unencrypted address unless it points to the same device, and it trusts the certificates the operating system trusts. Display a microphone indicator while capture is active. Muting must stop microphone uploads. Capture itself goes on, because some servers need silence in its place. Remote API-key support for vLLM-Omni depends on [upstream authentication work](https://github.com/vllm-project/vllm-omni/issues/13133).

A hosted API sends the user's voice, text and instructions to a third party. Name that provider before the first capture and link to its data policy. Hosted sessions can also cost money for as long as they stay open, including silence, so show when one is active and end it when the user leaves.

Users supply their own API keys. The project does not ship or proxy a shared one.

- Store keys in the Keychain, apart from other settings.
- Send a key only in a request header, only over `wss://` and only to the backend it was saved for. The core refuses to send one over an unencrypted connection, even to the same device.
- Keep keys out of addresses, logs, traces and error messages. The WebSocket library's trace logs would include the key and the conversation, so the core compiles them out.

Export only the timing and pseudonymous identifiers needed to diagnose a run, alongside sanitized test metadata. Keep credentials, conversation content and media out of traces.
