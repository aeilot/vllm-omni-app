# vLLM-Omni App

A proposed macOS and iOS client for full-duplex voice models. Connect it to your own [vLLM-Omni](https://github.com/vllm-project/vllm-omni) server or a hosted API, and talk to either one in the same app.

The client is built on a harness written in Rust. A realtime model endpoint only streams events, and the harness turns them into a conversation. It decides when to stop a reply, which audio is stale, what the user actually heard and how typed text joins a spoken session.

| Layer | Role |
| --- | --- |
| Client | The product. Native macOS and iOS apps that own the microphone, speaker and screen |
| Harness | The Rust core underneath, with session, interruption, playback and replay logic plus a profile for each backend |
| Backend | A self-hosted server or hosted API that runs the model |

**Status — early development.** This repository contains the plans for [RFC #13138](https://github.com/vllm-project/vllm-omni/issues/13138) and the harness's Rust core, which replays Fish, Qwen and MiniCPM-o interruptions against a simulated player and connects over WebSocket. Fish Audio is the first hosted backend, and its Realtime1-Mini has held the test conversation on a Mac, through the microphone and the speaker. The other backends have only met a scripted local server. Swift bindings and native audio carry a conversation between the core and a Mac's or iPhone's microphone and speaker. A first Mac app puts a window on top and has held the same conversation. The same app has held it on an iPhone.

## One conversation across voice and text

Imagine asking for a story about a train trip to Kyoto. Halfway through the story, you interrupt, type “Change my destination to Osaka,” and ask aloud where you’re going and how. The model should remember both Osaka and the train. The old story should stay silent.

The first prototype will test that conversation on a Mac and an iPhone, independently. Users will choose a backend before turning on the microphone. The app will keep the same connection open as they switch between speaking and typing.

## Backends

Hosted APIs come first, because they let us test real conversations without a large GPU. Self-hosted vLLM-Omni remains a goal, and two of its profiles are already in the core.

| Backend | Runs on | Status |
| --- | --- | --- |
| Fish Audio Realtime1-Mini | Hosted API | Tested live on a Mac and an iPhone |
| Qwen-Omni Realtime | Hosted API | Planned |
| MiniCPM-o 5.5 | Hosted API | Waiting for a confirmed protocol |
| MiniCPM-o 5.5 | Your vLLM-Omni server | No typed text yet, so no profile here |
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

The Rust code has four crates. [`omni-core`](crates/omni-core) makes every session and playback decision without any I/O. [`omni-client`](crates/omni-client) adds the socket, TLS and timeouts. [`omni-live`](crates/omni-live) is a command-line tool that holds the test conversation with a [real model](docs/testing.md#live-api-checks). [`omni-ffi`](crates/omni-ffi) exposes a conversation to Swift. The tests need neither a model nor Apple hardware.

```sh
cargo test
```

The Swift package in [`apple`](apple) wraps the core for macOS and iOS. Building it takes a Mac with Apple silicon, Xcode and the two iOS targets from `rustup target add aarch64-apple-ios aarch64-apple-ios-sim`. Run the script again whenever the Rust code changes. `apple/build-core.sh macos` skips iOS.

```sh
apple/build-core.sh
swift test --package-path apple
```

The package has three libraries. `OmniCore` holds the bindings, `OmniAudio` connects a conversation to the microphone and the speaker, and `OmniUI` has the SwiftUI views. The command-line tool `omni-talk` lets you [talk to a model from a terminal](docs/testing.md#3-test-native-audio).

The app for Mac and iPhone is a thin shell around `OmniUI`. After `apple/build-core.sh`, open the project in Xcode, choose a destination and run it. The app keeps API keys in your keychain.

```sh
open apple/App/VLLMOmni.xcodeproj
```

An iPhone also needs your development team. Put it in `apple/App/Local.xcconfig`, which Git ignores, rather than in the project.

Model authors can help by sharing a minimal server configuration or a sanitized event sequence. For native audio, UI or device testing, mention the device and profile you can try in the [RFC discussion](https://github.com/vllm-project/vllm-omni/issues/13138).

## License

[Apache License 2.0](LICENSE), the same as vLLM-Omni.
