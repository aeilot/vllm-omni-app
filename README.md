# vLLM-Omni App

A proposed macOS and iOS client for talking to open-source Omni models on your own [vLLM-Omni](https://github.com/vllm-project/vllm-omni) server.

**Status — early development.** This repository contains the plans for [RFC #13138](https://github.com/vllm-project/vllm-omni/issues/13138) and the shared Rust core, which replays Qwen and MiniCPM-o interruptions against a simulated player and connects over WebSocket. It has only been tested against a scripted local server. There is no runnable client yet. Device testing is pending.

## One conversation across voice and text

Imagine asking for a story about a train trip to Kyoto. Halfway through the story, you interrupt, type “Change my destination to Osaka,” and ask aloud where you’re going and how. The model should remember both Osaka and the train. The old story should stay silent.

The first prototype will test that conversation on a Mac and an iPhone, independently. Users will choose a server and model profile before turning on the microphone. The app will keep the same connection open as they switch between speaking and typing.

| Target profile | Who decides when to speak? |
| --- | --- |
| MiniCPM-o (`minicpm-native`) | The model decides when to listen or speak. |
| Qwen3-Omni (`qwen3-turn --vad`) | The server uses voice activity detection (VAD) to manage turns. |

These profiles come from the [Realtime Web UI](https://github.com/vllm-project/vllm-omni/issues/7222). The app will explain when a profile lacks a verified input method.

## Design and testing

- [Architecture](docs/architecture.md) describes how SwiftUI, native audio and a shared Rust core handle a conversation over `/v1/realtime`.
- [Module map](docs/modules.md) defines component boundaries, interfaces and independent work on Linux and Apple platforms.
- [Profile integration](docs/profiles.md) explains how to handle typed corrections and which behavior still needs verification.
- [Test plan](docs/testing.md) covers Linux replay tests, Swift bindings and the four device runs.

The MVP uses the existing vLLM-Omni API. Camera input and opt-in, read-only screen sharing may follow. Android, Windows and Linux clients remain open possibilities. Cross-device handoff, desktop control and a public SDK are outside the MVP.

## Contributing

The Rust core has two crates. [`omni-core`](crates/omni-core) makes every session and playback decision without any I/O. [`omni-client`](crates/omni-client) adds the socket, TLS and timeouts. Their tests need neither a model nor Apple hardware.

```sh
cargo test
```

Model authors can help by sharing a minimal server configuration or a sanitized event sequence. For native audio, UI or device testing, mention the device and profile you can try in the [RFC discussion](https://github.com/vllm-project/vllm-omni/issues/13138).
