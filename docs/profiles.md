# Realtime profile integration

A profile adapter maps server events to session actions and describes which inputs the client can offer. A new model that uses the same protocol may need only another adapter. A different wire protocol would require additional integration.

These notes follow the [RFC discussion](https://github.com/vllm-project/vllm-omni/issues/13138#issuecomment-8111811508) and upstream revision `99214dfc`. Verify capabilities against the selected deployment before enabling text input. If the path is unknown, explain the limitation and keep voice available.

## Opening a session

Every profile connects with `duplex=1` and `autostart=0`, then sends `session.update`. Without `autostart=0` the server opens a default session that races the update and can drop parts of it. Input starts once `session.updated` arrives. The client sends `session.heartbeat` every 30 seconds so that a muted conversation does not expire.

## MiniCPM-o 4.5 · `minicpm-native`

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

## Qwen3-Omni · `qwen3-turn --vad`

The server detects speech boundaries. When `input_audio_buffer.speech_started` arrives during playback, interrupt the current reply even if the server has already sent `response.done`. Keep uploading microphone audio so the server can hear the new turn.

The [Qwen plugin](https://github.com/vllm-project/vllm-omni/blob/99214dfcfe1a280762f4753ac4cfaa8d80b43e79/vllm_omni/model_executor/models/qwen3_omni/duplex/plugin.py#L509-L515) advertises text-only turns. This is a separate capability from MiniCPM's inline text append. Verify how the running VAD session accepts a text turn and whether it triggers a reply before enabling the correction step.

## Evidence of acceptance

A successful WebSocket write shows only that the client sent the event. Look for server evidence that the original session accepted the correction. Where engine instrumentation is available, check that the correction reached inference in the expected order. Record model recall separately in the [device test](testing.md).
