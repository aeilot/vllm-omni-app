# Client architecture

The [RFC](https://github.com/vllm-project/vllm-omni/issues/13138) proposes one Rust session implementation shared by two native Apple clients. Each device opens its own session with a user-selected vLLM-Omni server.

```mermaid
flowchart LR
    subgraph Apple["macOS or iOS"]
        UI[SwiftUI conversation view]
        Audio[Native capture and playback]
    end
    subgraph Rust["Shared Rust core"]
        Session[Session and playback state]
        Adapter[Profile adapter]
        Session <--> Adapter
    end
    UI <-->|Commands and events| Session
    Audio <-->|Audio and rendered frame counts| Session
    Adapter <-->|WebSocket| Server["vLLM-Omni /v1/realtime"]
```

## Session ownership

SwiftUI presents the transcript, microphone controls and text composer together. It shows when the model is listening, speaking or waiting for input. Switching input methods leaves the socket and conversation history intact. The [profile adapter](profiles.md) tells the view which controls are available and why an operation may be unavailable.

The native audio layer owns microphone permissions, routing, capture and playback. The proposed Swift bindings use UniFFI. Audio transfers across the Swift–Rust boundary should be batched outside the realtime audio callback.

Rust owns the WebSocket, response tracking, interruption decisions and event replay. Keeping these together lets contributors reproduce timing bugs on Linux and reuse fixes across clients. The cost is an extra toolchain and debugging across the language boundary. Any future platform would still need bindings, a UI and native media integration.

## Interrupting a reply

A server can finish generating a reply while the device still has seconds of audio queued. The client therefore tracks generation completion and playback separately.

1. Associate each playback queue with the server's `response_id` and a local playback generation. The generation identifies one lifetime of the queue. Carry both through asynchronous decoding and player callbacks.
2. When the adapter signals an interruption, mark the affected reply as interrupted, invalidate its playback generation and tell the player to stop and clear that queue. Keep microphone input available unless muted.
3. Use the player's final rendered frame count for that reply to send `playback.ack`. Exclude frames discarded from the queue.
4. Reject late chunks for the interrupted response and decode results from the invalidated generation. A delayed cancellation or callback for the old reply must leave the next reply alone. Record any case where the client cannot reliably identify stale audio.

The [replay tests](testing.md) exercise these transitions even when generation has already finished.

## Endpoint and privacy

Show the selected endpoint before capture begins. Use secure WebSockets (`wss://`) for remote connections. The client refuses an unencrypted address unless it points to the same device, and it trusts the certificates the operating system trusts. Display a microphone indicator while capture is active. Muting must stop microphone uploads. Remote API-key support depends on [upstream authentication work](https://github.com/vllm-project/vllm-omni/issues/13133).

Export only the timing and pseudonymous identifiers needed to diagnose a run, alongside sanitized test metadata. Keep credentials, conversation content and media out of traces.
