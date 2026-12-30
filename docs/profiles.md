# Realtime profile integration

A profile adapter maps server events to session actions and describes which inputs the client can offer. Backends with similar protocols can share most of an adapter. Verify capabilities against the selected backend before enabling text input. If the path is unknown, explain the limitation and keep voice available.

## Comparing the backends

Hosted details come from each provider's documentation, checked on 28 December 2026 and for Fish again on 29 December. No hosted backend has been tested with this client.

| | Fish Realtime1-Mini | Qwen-Omni Realtime | vLLM-Omni |
| --- | --- | --- | --- |
| Address | `wss://api.fish.audio/v1/realtime` | `/api-ws/v1/realtime` on a regional host | Chosen by the user |
| Sign-in | `Authorization: Bearer` | `Authorization: Bearer` | None yet |
| Microphone audio | PCM16, 8–48 kHz | PCM16, 16 kHz | PCM16, 24 kHz for Qwen and 16 kHz for MiniCPM-o |
| Reply audio event | `response.output_audio.delta` | `response.audio.delta` | `response.output_audio.delta` |
| Speech interrupts a reply | Yes | Yes | Qwen yes. MiniCPM-o not by default |
| User presses stop | `response.cancel` | `response.cancel` | `output_audio_buffer.clear` |
| Typed text | `conversation.item.create` | Undocumented, see below | MiniCPM-o yes. Qwen unverified |
| Playback reports | Not used | Not documented | `playback.ack` |

Profiles follow vLLM-Omni unless they say otherwise. A hosted profile can leave out playback reports, heartbeats and the request to close, in which case closing the socket ends the session. The API key is not part of a profile. The app passes it to `omni-client` beside the address.

## Hosted · Fish Audio Realtime1-Mini

This is the first hosted backend, implemented in [`fish.rs`](../crates/omni-core/src/profile/fish.rs). It follows the [OpenAI Realtime event protocol](https://docs.fish.audio/api-reference/endpoint/websocket/realtime), documents typed input, and has open weights that vLLM-Omni can also serve. The API costs $1.20 per hour from `session.created` until the socket closes, including silence.

- Send `session.update` before the first audio. The first audio event fixes the input format.
- On `input_audio_buffer.speech_started`, drop buffered audio at once. The server ends the reply with `status: "cancelled"` and trims its own history, so `conversation.item.truncate` has no effect.
- `response.cancel` names no reply. Send it only while the server is still sending one, since a late one could stop the next reply. `response.done` arrives once the server has finished playing the reply on its own schedule.
- For a typed correction, cancel the reply and send a user message with `conversation.item.create`. The server adds it to the conversation without answering, and replies with `conversation.item.added`. That reply is the evidence that the original session accepted the correction.
- A session cannot be resumed after its connection closes.
- Some errors, such as `no_free_session` and `engine_failed`, are followed by the server closing the connection. The profile treats those as the end of the session and reports the rest.
- The provider has evaluated the model only on English calls. Set `fish.language` when the user speaks another language.

The server needs audio at all times, silence included, to notice that the user has finished. While the microphone is muted, the core therefore uploads zeros in place of what was captured, and the app has to keep passing audio in. Audio is requested 300 ms ahead of playback to ride out a slow network. Sending `response.create` to answer typed text also needs checking, because the documentation describes it only for manual turns and opening lines. The profile sends it when the user wants an answer right away.

Fish advises against shipping an API key inside an app and offers [one-time tokens](https://docs.fish.audio/developer-guide/getting-started/ephemeral-tokens) for that case. This project ships no key. Users enter their own, and a token is sent the same way.

A vLLM-Omni server running the same model speaks a different protocol, so this profile cannot connect to one. The Web UI's [`fish-realtime` profile](https://github.com/vllm-project/vllm-omni/blob/main/examples/online_serving/realtime_web/app/static/profiles/fish_realtime.js) shows that version, with 16 kHz input, 44.1 kHz output and `playback.ack`.

## Hosted · Qwen-Omni Realtime

The [Alibaba Cloud API](https://www.alibabacloud.com/help/en/model-studio/realtime) is close to the vLLM-Omni Qwen profile. Its settings sit directly under `session`, including `turn_detection`, `voice` and `modalities`. The address and API key depend on the region.

The API reference documents `conversation.item.create` only for tool results. The open-source [CPM-o Desktop client](https://github.com/OpenBMB/CPM-o-Desktop/blob/main/docs/frontend-providers.md) sends typed user messages the same way, followed by `response.create`, and reports a successful session through a compatible gateway. Verify this before enabling text.

`response.cancel` returns an error when no reply is in progress. After generation finishes, only clear the local queue.

## Hosted · MiniCPM-o

MiniCPM-o 5.5 was announced as an API on 23 December 2026. We have not confirmed the hosted protocol. Its weights have since been published for [self-hosting](#vllm-omni--minicpm-o-55). The realtime endpoint documented for MiniCPM-o 4.5 returned 404 when checked, so this project does not plan to use it.

## vLLM-Omni · Opening a session

The remaining sections cover self-hosted servers. They follow the [RFC discussion](https://github.com/vllm-project/vllm-omni/issues/13138#issuecomment-8111811508) and upstream revision `99214dfc`.

MiniCPM-o 4.5 does not always need a separate GPU server. On Apple silicon, the [vllm-metal plugin](https://github.com/vllm-project/vllm-metal/blob/main/docs/omni.md) serves it over the same `/v1/realtime` API. Its authors validated a Mac with 64 GB of memory and warn that playback can have gaps. We have not tested it.

Both profiles connect with `duplex=1` and `autostart=0`, then send `session.update`. Without `autostart=0` the server opens a default session that races the update and can drop parts of it. Input starts once `session.updated` arrives. The client sends `session.heartbeat` every 30 seconds so that a muted conversation does not expire.

## vLLM-Omni · MiniCPM-o 4.5 (`minicpm-native`)

The model controls listening and speaking. For a typed correction during a voice conversation, check that the negotiated input modes include `append_text` and that `extra_body.auto_response` is enabled.

The server sends no speech-onset event for this profile, and by default the model does not let speech end its own turn (`extra_body.allow_speech_interruption` is `false`). Saying “Stop” may therefore leave the reply playing. The client interrupts when the user presses stop or sends text. It silences playback at once and sends `output_audio_buffer.clear` with the newest reply's `response_id`. Unlike `response.cancel`, that event remains valid after generation finishes. A cancellation reported by the server also stops playback.

Acknowledge playback while audio plays, not only at the end. After a session's first `playback.ack`, the server stops extending a reply with its own silence units once the reply is two units ahead of the latest acknowledgement. The client reports every 250 ms.

After interrupting the old reply, send this event on the existing socket.

```json
{
  "type": "input.text.append",
  "text": "Change my destination to Osaka.",
  "force_listen": true
}
```

The model processes the correction without starting a reply for that fragment. The flag cannot stop previously generated speech. Resume normal microphone input for the follow-up question. This text event requires neither an audio commit nor `response.create`. To have the model answer the text immediately, omit `force_listen`.

A complete audio unit queued before the text reaches the model first. A partial unit stays buffered across the correction until more audio completes it or a commit flushes it. Include both cases in replay and check submission order against the [engine test](https://github.com/vllm-project/vllm-omni/blob/99214dfcfe1a280762f4753ac4cfaa8d80b43e79/tests/engine/duplex/test_text_input.py#L105-L128).

Muting completes a partial unit with silence, as the Web UI does, so the last words reach the model. No microphone audio is sent after that.

See the [native text input protocol](https://github.com/vllm-project/vllm-omni/blob/99214dfcfe1a280762f4753ac4cfaa8d80b43e79/docs/serving/realtime_duplex_api.md#L2484-L2529) for fragment and generation behavior.

## vLLM-Omni · MiniCPM-o 5.5

vLLM-Omni [added MiniCPM-o 5.5](https://github.com/vllm-project/vllm-omni/pull/12930) on 28 December 2026, and its [weights](https://huggingface.co/openbmb/MiniCPM-o-5_5) are public. There is no profile for it here yet.

It cannot replace 4.5 in the MVP conversation, because the [server rejects `input.text.append`](https://github.com/vllm-project/vllm-omni/blob/main/docs/serving/realtime_duplex_api.md#minicpm-o-55) for this model and the typed correction has no documented path. The default deployment needs two GPUs, one with more than 80 GB of memory.

## vLLM-Omni · Qwen3-Omni (`qwen3-turn --vad`)

The server detects speech boundaries. When `input_audio_buffer.speech_started` arrives during playback, interrupt the current reply even if the server has already sent `response.done`. Keep uploading microphone audio so the server can hear the new turn.

The [Qwen plugin](https://github.com/vllm-project/vllm-omni/blob/99214dfcfe1a280762f4753ac4cfaa8d80b43e79/vllm_omni/model_executor/models/qwen3_omni/duplex/plugin.py#L509-L515) advertises text-only turns. This is a separate capability from MiniCPM's inline text append. Verify how the running VAD session accepts a text turn and whether it triggers a reply before enabling the correction step.

## Evidence of acceptance

A successful WebSocket write shows only that the client sent the event. Look for server evidence that the original session accepted the correction. Where engine instrumentation is available, check that the correction reached inference in the expected order. Record model recall separately in the [device test](testing.md).
