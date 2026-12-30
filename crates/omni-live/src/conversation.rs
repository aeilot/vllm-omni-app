use crate::Speech;
use crate::player::{Player, TICKS};
use crate::speech::Microphone;
use crate::trace::Trace;
use omni_core::{Anomaly, End, Input, Output, Pcm, Rendered};
use serde_json::{Value, json};
use std::time::Duration;
use tokio::sync::mpsc::{UnboundedReceiver, UnboundedSender};
use tokio::time::{Instant, Interval, interval, timeout};

const CORRECTION: &str = "Change my destination to Osaka.";
const TYPED_QUESTION: &str = "Which city am I going to? Answer in one word.";

/// How much of the story to hear before interrupting it.
const STORY_HEARD: Duration = Duration::from_secs(3);
/// Without a reply for this long, the model is not going to give one.
const NO_REPLY: Duration = Duration::from_secs(15);
/// Silence after which a model that was talking counts as done.
const QUIET: Duration = Duration::from_secs(2);
/// A longer answer to "Stop" might be the story again.
const SHORT_ANSWER: Duration = Duration::from_secs(5);

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Verdict {
    Passed,
    Failed(String),
    /// It may have worked, but nothing proves it.
    Unverified(String),
    /// The backend cannot do this.
    Unsupported(String),
    NotRun,
}

impl Verdict {
    pub fn name(&self) -> &'static str {
        match self {
            Self::Passed => "passed",
            Self::Failed(_) => "failed",
            Self::Unverified(_) => "unverified",
            Self::Unsupported(_) => "unsupported",
            Self::NotRun => "not run",
        }
    }

    pub fn reason(&self) -> Option<&str> {
        match self {
            Self::Failed(reason) | Self::Unverified(reason) | Self::Unsupported(reason) => {
                Some(reason)
            }
            Self::Passed | Self::NotRun => None,
        }
    }
}

/// How the conversation went. Contains nothing that was said.
#[derive(Debug)]
pub struct Report {
    /// The story stopped and never resumed.
    pub playback: Verdict,
    /// The server accepted the typed correction in the same session.
    pub session: Verdict,
    /// The answer mentioned both Osaka and the train.
    pub recall: Verdict,
    /// Typed text can ask for an answer in the middle of a call.
    pub typed_answer: Verdict,
    /// The model answers someone who mutes as soon as they finish speaking.
    pub muted_answer: Verdict,
    /// Who stopped the story, `"speech"` or `"button"`.
    pub stopped_by: Option<&'static str>,
    /// From the first sample of "Stop" to the interruption signal.
    pub stop_signal: Option<Duration>,
    pub underruns: u32,
    /// How long the session was open.
    pub connected: Duration,
    pub end: String,
    pub events: Vec<Value>,
}

impl Report {
    pub fn checks(&self) -> [(&'static str, &Verdict); 5] {
        [
            ("playback", &self.playback),
            ("session", &self.session),
            ("recall", &self.recall),
            ("typed_answer", &self.typed_answer),
            ("muted_answer", &self.muted_answer),
        ]
    }
}

/// Holds the whole conversation, then closes the session. It takes no longer
/// than `limit`, plus a few seconds to hang up.
///
/// Prints what the model says. The report leaves that out.
pub async fn converse(
    inputs: UnboundedSender<Input>,
    outputs: UnboundedReceiver<Output>,
    speech: &Speech,
    limit: Duration,
) -> Report {
    let mut call = Call::new(inputs, outputs, speech.story.sample_rate, limit);
    let halted = call.follow_script(speech).await.err();
    call.hang_up().await;

    let mut report = call.report;
    if call.replies.iter().any(|reply| reply.resumed) {
        report.playback = Verdict::Failed("an interrupted reply played again".into());
    }
    report.underruns = call.player.underruns;
    report.end = match (halted, call.ended) {
        (Some(Halt::TimeLimit), _) => "time limit".into(),
        (_, Some(end)) => describe(&end),
        (_, None) => "no confirmation".into(),
    };
    report.events = call.trace.into_events();
    report
}

/// Why the script stopped early.
enum Halt {
    Ended,
    TimeLimit,
}

#[derive(Debug, PartialEq)]
enum State {
    Open,
    Completed,
    Interrupted,
}

struct Reply {
    id: String,
    started: Instant,
    state: State,
    text: String,
    heard: Duration,
    /// Audio arrived for the player after the reply was interrupted.
    resumed: bool,
}

struct Call {
    inputs: UnboundedSender<Input>,
    outputs: UnboundedReceiver<Output>,
    player: Player,
    microphone: Microphone,
    ticker: Interval,
    deadline: Instant,
    ready: Option<Instant>,
    ended: Option<End>,
    replies: Vec<Reply>,
    last_sound: Instant,
    texts_accepted: usize,
    /// Why the latest text was refused, by the client or the server.
    text_refused: Option<Verdict>,
    trace: Trace,
    report: Report,
}

impl Call {
    fn new(
        inputs: UnboundedSender<Input>,
        outputs: UnboundedReceiver<Output>,
        sample_rate: u32,
        limit: Duration,
    ) -> Self {
        let now = Instant::now();
        Self {
            inputs,
            outputs,
            player: Player::default(),
            microphone: Microphone::new(sample_rate),
            ticker: interval(Duration::from_secs(1) / TICKS),
            deadline: now + limit,
            ready: None,
            ended: None,
            replies: Vec::new(),
            last_sound: now,
            texts_accepted: 0,
            text_refused: None,
            trace: Trace::new(),
            report: Report {
                playback: Verdict::NotRun,
                session: Verdict::NotRun,
                recall: Verdict::NotRun,
                typed_answer: Verdict::NotRun,
                muted_answer: Verdict::NotRun,
                stopped_by: None,
                stop_signal: None,
                underruns: 0,
                connected: Duration::ZERO,
                end: String::new(),
                events: Vec::new(),
            },
        }
    }

    async fn follow_script(&mut self, speech: &Speech) -> Result<(), Halt> {
        while self.ready.is_none() {
            self.step().await?;
        }
        if !self.interrupt_the_story(speech).await? {
            return Ok(());
        }
        self.correct_by_typing().await?;
        self.ask_aloud(&speech.question).await?;
        self.ask_by_typing().await?;
        self.ask_then_mute(&speech.question).await
    }

    /// Returns whether there was a story to interrupt.
    async fn interrupt_the_story(&mut self, speech: &Speech) -> Result<bool, Halt> {
        self.speak("story", &speech.story);
        let story = |call: &Self| {
            call.replies
                .iter()
                .position(|reply| reply.state == State::Open && reply.heard >= STORY_HEARD)
        };
        let limit = duration(&speech.story) + NO_REPLY + STORY_HEARD;
        self.wait(limit, |call| story(call).is_some()).await?;
        let Some(story) = story(self) else {
            self.report.playback = Verdict::Failed("no story to interrupt".into());
            return Ok(false);
        };

        let said = self.speak("stop", &speech.stop);
        let over = |call: &Self| call.replies[story].state != State::Open;
        let limit = duration(&speech.stop) + SHORT_ANSWER;
        if self.wait(limit, over).await? {
            if self.replies[story].state == State::Completed {
                self.report.playback =
                    Verdict::Unverified("the story ended before it was stopped".into());
                return Ok(true);
            }
            self.report.stopped_by = Some("speech");
            self.report.stop_signal = Some(said.elapsed());
        } else {
            self.trace.record("stop_pressed", json!({}));
            self.send(Input::Interrupt);
            self.wait(Duration::from_secs(1), over).await?;
            self.report.stopped_by = Some("button");
        }

        self.wait_for_quiet().await?;
        let after: Duration = self.replies_since(said).map(|reply| reply.heard).sum();
        self.report.playback = if after < SHORT_ANSWER {
            Verdict::Passed
        } else {
            let seconds = after.as_secs();
            Verdict::Unverified(format!(
                "the model spoke for {seconds} s after the stop, so check that it was not the story"
            ))
        };
        Ok(true)
    }

    async fn correct_by_typing(&mut self) -> Result<(), Halt> {
        let accepted = self.texts_accepted;
        self.type_text(CORRECTION, false);
        self.wait(Duration::from_secs(5), |call| {
            call.texts_accepted > accepted || call.text_refused.is_some()
        })
        .await?;
        self.report.session = match self.text_refused.take() {
            _ if self.texts_accepted > accepted => Verdict::Passed,
            Some(refused) => refused,
            None => Verdict::Unverified("the server did not confirm the text".into()),
        };
        Ok(())
    }

    async fn ask_aloud(&mut self, question: &Pcm) -> Result<(), Halt> {
        let asked = self.speak("question", question);
        self.wait_for_answer(asked, duration(question)).await?;
        let mut answer = String::new();
        for reply in self.replies_since(asked) {
            answer.push_str(&reply.text.to_lowercase());
            answer.push(' ');
        }
        self.report.recall = match (answer.contains("osaka"), answer.contains("train")) {
            (true, true) => Verdict::Passed,
            _ if self.replies_since(asked).next().is_none() => Verdict::Failed("no answer".into()),
            _ if answer.trim().is_empty() => {
                Verdict::Unverified("the answer came without a transcript".into())
            }
            (true, false) => Verdict::Failed("the answer left out the train".into()),
            (false, true) => Verdict::Failed("the answer left out Osaka".into()),
            (false, false) => Verdict::Failed("the answer left out Osaka and the train".into()),
        };
        Ok(())
    }

    async fn ask_by_typing(&mut self) -> Result<(), Halt> {
        self.text_refused = None;
        let asked = self.type_text(TYPED_QUESTION, true);
        let answered = self.wait_for_answer(asked, Duration::ZERO).await?;
        self.report.typed_answer = match self.text_refused.take() {
            _ if answered => Verdict::Passed,
            Some(refused) => refused,
            None => Verdict::Failed("no answer".into()),
        };
        Ok(())
    }

    async fn ask_then_mute(&mut self, question: &Pcm) -> Result<(), Halt> {
        let asked = self.speak("question", question);
        while self.microphone.is_speaking() {
            self.step().await?;
        }
        self.trace.record("muted", json!({}));
        self.send(Input::SetMuted(true));
        let answered = self.wait_for_answer(asked, Duration::ZERO).await?;
        self.report.muted_answer = if answered {
            Verdict::Passed
        } else {
            Verdict::Failed("no answer".into())
        };
        Ok(())
    }

    /// Waits for a reply to be heard and finished. Returns whether one was.
    async fn wait_for_answer(&mut self, asked: Instant, speaking: Duration) -> Result<bool, Halt> {
        let heard = |call: &Self| {
            !call.microphone.is_speaking()
                && call
                    .replies_since(asked)
                    .any(|reply| !reply.heard.is_zero() && reply.state != State::Interrupted)
        };
        let answered = self.wait(speaking + NO_REPLY, heard).await?;
        if answered {
            self.wait_for_quiet().await?;
        }
        Ok(answered)
    }

    async fn wait_for_quiet(&mut self) -> Result<(), Halt> {
        // Counts from now, in case nothing has been heard for a while.
        self.last_sound = Instant::now();
        self.wait(NO_REPLY, |call| call.last_sound.elapsed() >= QUIET)
            .await?;
        Ok(())
    }

    /// Lets the call go on until `done`. Returns whether that was in time.
    async fn wait(&mut self, limit: Duration, done: impl Fn(&Self) -> bool) -> Result<bool, Halt> {
        let until = Instant::now() + limit;
        while !done(self) {
            if Instant::now() >= until {
                return Ok(false);
            }
            self.step().await?;
        }
        Ok(true)
    }

    async fn step(&mut self) -> Result<(), Halt> {
        if Instant::now() >= self.deadline {
            return Err(Halt::TimeLimit);
        }
        tokio::select! {
            biased;
            output = self.outputs.recv() => match output {
                Some(output) => self.carry_out(output),
                None => return Err(Halt::Ended),
            },
            _ = self.ticker.tick() => self.tick(),
        }
        match self.ended {
            Some(_) => Err(Halt::Ended),
            None => Ok(()),
        }
    }

    /// Moves the microphone and the speaker on by the same amount of time.
    fn tick(&mut self) {
        if self.ready.is_some() {
            let captured = self.microphone.tick();
            self.send(Input::Captured(captured));
        }
        if let Some((id, rendered, report)) = self.player.tick() {
            self.last_sound = Instant::now();
            self.reply(&id.response_id).heard = heard(rendered);
            self.send(report);
        }
    }

    fn carry_out(&mut self, output: Output) {
        match output {
            Output::Ready { .. } => {
                self.ready = Some(Instant::now());
                self.trace.record("ready", json!({}));
            }
            Output::Ended(end) => {
                self.trace.record("ended", json!({"cause": describe(&end)}));
                if let End::Failed(error) = &end {
                    println!("  server error: {}", error.message);
                }
                self.ended = Some(end);
            }
            Output::ServerError(error) => {
                println!("  server error: {}", error.message);
                let code = error.code.unwrap_or_else(|| "unknown".into());
                self.trace.record("server_error", json!({"code": code}));
                self.text_refused = Some(Verdict::Failed(format!("server error {code}")));
            }
            Output::Play { id, pcm } => {
                let frames = pcm.samples.len();
                let fields = json!({"frames": frames, "sample_rate": pcm.sample_rate});
                self.trace.record_reply("audio", &id.response_id, fields);
                let reply = self.reply(&id.response_id);
                reply.resumed |= reply.state == State::Interrupted;
                self.player.play(id, &pcm);
            }
            Output::Finish { id } => {
                let report = self.player.finish(&id);
                self.report_playback(report);
            }
            Output::Stop { id } => {
                let report = self.player.stop(&id);
                self.trace
                    .record_reply("stopped", &id.response_id, json!({}));
                self.report_playback(report);
            }
            Output::ReplyText { response_id, text } => {
                self.reply(&response_id).text.push_str(&text);
            }
            Output::ReplyCompleted { response_id } => {
                self.close_reply(&response_id, State::Completed);
            }
            Output::ReplyInterrupted { response_id } => {
                self.close_reply(&response_id, State::Interrupted);
            }
            Output::TextAccepted => {
                self.texts_accepted += 1;
                self.trace.record("text_accepted", json!({}));
            }
            Output::TextRejected(reason) => {
                let reason = format!("text input is unavailable ({reason:?})");
                self.trace.record("text_rejected", json!({}));
                self.text_refused = Some(Verdict::Unsupported(reason));
            }
            Output::Anomaly(anomaly) => {
                let kind = match anomaly {
                    Anomaly::UnidentifiedAudio { .. } => "unidentified_audio",
                    Anomaly::AudioAfterEnd { .. } => "audio_after_end",
                    Anomaly::UndecodableAudio { .. } => "undecodable_audio",
                    Anomaly::CaptureRateMismatch { .. } => "capture_rate_mismatch",
                };
                self.trace.record("anomaly", json!({"kind": kind}));
            }
            Output::Decode { id, .. } => self.send(Input::Decoded { id, pcm: None }),
            Output::Send(_) => {} // Handled before it gets here.
        }
    }

    fn close_reply(&mut self, response_id: &str, state: State) {
        let event = match state {
            State::Interrupted => "reply_interrupted",
            _ => "reply_completed",
        };
        let reply = self.reply(response_id);
        reply.state = state;
        let heard_ms = reply.heard.as_millis() as u64;
        let text = reply.text.trim().to_owned();
        let fields = json!({"heard_ms": heard_ms});
        self.trace.record_reply(event, response_id, fields);
        println!("  {} {event}: {text}", self.trace.alias(response_id));
    }

    /// Finds a reply, or adds it the first time it is mentioned.
    fn reply(&mut self, response_id: &str) -> &mut Reply {
        let known = self.replies.iter().position(|r| r.id == response_id);
        let index = known.unwrap_or_else(|| {
            self.trace
                .record_reply("reply_started", response_id, json!({}));
            self.replies.push(Reply {
                id: response_id.to_owned(),
                started: Instant::now(),
                state: State::Open,
                text: String::new(),
                heard: Duration::ZERO,
                resumed: false,
            });
            self.replies.len() - 1
        });
        &mut self.replies[index]
    }

    fn replies_since(&self, time: Instant) -> impl Iterator<Item = &Reply> {
        self.replies
            .iter()
            .filter(move |reply| reply.started >= time)
    }

    fn speak(&mut self, name: &str, speech: &Pcm) -> Instant {
        println!("> [aloud] {name}");
        let duration_ms = duration(speech).as_millis() as u64;
        let fields = json!({"line": name, "duration_ms": duration_ms});
        self.trace.record("speech", fields);
        self.microphone.speak(speech);
        Instant::now()
    }

    fn type_text(&mut self, text: &str, reply: bool) -> Instant {
        println!("> [typed] {text}");
        self.trace
            .record("text_sent", json!({"wants_answer": reply}));
        let text = text.to_owned();
        self.send(Input::Text { text, reply });
        Instant::now()
    }

    fn report_playback(&mut self, report: Option<Input>) {
        if let Some(report) = report {
            self.send(report);
        }
    }

    /// Fails only once the session is over, which `step` notices.
    fn send(&self, input: Input) {
        let _ = self.inputs.send(input);
    }

    async fn hang_up(&mut self) {
        self.send(Input::Close);
        while self.ended.is_none() {
            match timeout(Duration::from_secs(5), self.outputs.recv()).await {
                Ok(Some(output)) => self.carry_out(output),
                Ok(None) | Err(_) => break,
            }
        }
        if let Some(ready) = self.ready {
            self.report.connected = ready.elapsed();
        }
    }
}

fn duration(pcm: &Pcm) -> Duration {
    heard(Rendered {
        frames: pcm.samples.len() as u64,
        sample_rate: pcm.sample_rate,
    })
}

fn heard(rendered: Rendered) -> Duration {
    Duration::from_millis(rendered.as_millis())
}

/// Leaves out the server's own message, which may repeat what was sent.
fn describe(end: &End) -> String {
    match end {
        End::ClosedByUser => "closed by the client".into(),
        End::ClosedByServer { .. } => "closed by the server".into(),
        End::Failed(error) => {
            format!(
                "server error {}",
                error.code.as_deref().unwrap_or("unknown")
            )
        }
        End::Disconnected(cause) => format!("{cause:?}"),
    }
}
