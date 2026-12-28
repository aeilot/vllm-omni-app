# vLLM-Omni App

A proposed macOS and iOS client for full-duplex voice models. Connect it to your own [vLLM-Omni](https://github.com/vllm-project/vllm-omni) server or a hosted API, and talk to either one in the same app.

The client is built on a harness written in Rust. A realtime model endpoint only streams events, and the harness turns them into a conversation. It decides when to stop a reply, which audio is stale, what the user actually heard and how typed text joins a spoken session.

| Layer | Role |
| --- | --- |
| Client | The product. Native macOS and iOS apps that own the microphone, speaker and screen |
| Harness | The Rust core underneath, with session, interruption, playback and replay logic plus a profile for each backend |
| Backend | A self-hosted server or hosted API that runs the model |

**Status — early development.** This repository contains the plans for [RFC #13138](https://github.com/vllm-project/vllm-omni/issues/13138) and the harness's Rust core, which replays Qwen and MiniCPM-o interruptions against a simulated player and connects over WebSocket. It has only been tested against a scripted local server. Hosted backends are planned and none is implemented yet. There is no runnable client yet. Device testing is pending.

## One conversation across voice and text

Imagine asking for a story about a train trip to Kyoto. Halfway through the story, you interrupt, type “Change my destination to Osaka,” and ask aloud where you’re going and how. The model should remember both Osaka and the train. The old story should stay silent.

The first prototype will test that conversation on a Mac and an iPhone, independently. Users will choose a backend before turning on the microphone. The app will keep the same connection open as they switch between speaking and typing.

## Backends

Hosted APIs come first, because they let us test real conversations without a large GPU. Self-hosted vLLM-Omni remains a goal, and its two profiles are already in the core.

| Backend | Runs on | Status |
| --- | --- | --- |
| Fish Audio Realtime1-Mini | Hosted API | Next |
| Qwen-Omni Realtime | Hosted API | Planned |
| MiniCPM-o 5.5 | Hosted API | Waiting for a confirmed protocol |
| MiniCPM-o 4.5 (`minicpm-native`) | Your vLLM-Omni server | Replay tested |
| Qwen3-Omni (`qwen3-turn --vad`) | Your vLLM-Omni server | Replay tested |

The two vLLM-Omni profiles come from the [Realtime Web UI](https://github.com/vllm-project/vllm-omni/issues/7222). The app will explain when a backend lacks a verified input method. See [profile integration](docs/profiles.md) for how the backends differ.

## Design and testing

- [Architecture](docs/architecture.md) describes how SwiftUI, native audio and a shared Rust core handle a conversation with any backend.
- [Module map](docs/modules.md) defines component boundaries, interfaces and independent work on Linux and Apple platforms.
- [Profile integration](docs/profiles.md) compares the backends, explains how to handle typed corrections and lists behavior that still needs verification.
- [Test plan](docs/testing.md) covers Linux replay tests, live API checks, Swift bindings and the device runs.

The MVP uses each backend's existing API. Camera input and opt-in, read-only screen sharing may follow. Android, Windows and Linux clients remain open possibilities. Tool calls, cross-device handoff, desktop control and a public SDK are outside the MVP.

## Contributing

The Rust core has two crates. [`omni-core`](crates/omni-core) makes every session and playback decision without any I/O. [`omni-client`](crates/omni-client) adds the socket, TLS and timeouts. Their tests need neither a model nor Apple hardware.

```sh
cargo test
```

Model authors can help by sharing a minimal server configuration or a sanitized event sequence. For native audio, UI or device testing, mention the device and profile you can try in the [RFC discussion](https://github.com/vllm-project/vllm-omni/issues/13138).
