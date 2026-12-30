use omni_client::{ApiKey, Timing, run};
use omni_core::Endpoint;
use omni_core::profile::{FishRealtime, Profile};
use omni_live::{Report, Speech, Verdict, converse};
use serde_json::{Map, Value, json};
use std::fs::File;
use std::io::Write;
use std::path::PathBuf;
use std::process::ExitCode;
use std::time::Duration;
use time::OffsetDateTime;
use time::format_description::well_known::Rfc3339;
use tokio::sync::mpsc;

const USAGE: &str = "\
Usage: omni-live <speech folder> [--trace <file>] [--max-seconds <n>]

Holds the test conversation with Fish Audio Realtime1-Mini. This sends the
recordings to Fish Audio and costs money for as long as the session is open.

The folder holds story.wav, stop.wav and question.wav, each mono 16-bit PCM at
24000 Hz. The API key is read from FISH_API_KEY.

  --trace <file>       new file for the redacted trace (default: trace.json)
  --max-seconds <n>    hang up after this long (default: 180)";

const DOLLARS_PER_HOUR: f64 = 1.20;

struct Options {
    speech: PathBuf,
    trace: PathBuf,
    limit: Duration,
}

fn parse(mut args: impl Iterator<Item = String>) -> Result<Options, String> {
    let mut speech = None;
    let mut trace = PathBuf::from("trace.json");
    let mut limit = 180;
    while let Some(arg) = args.next() {
        let mut value = || args.next().ok_or(format!("{arg} needs a value"));
        match arg.as_str() {
            "--trace" => trace = value()?.into(),
            "--max-seconds" => {
                let seconds = value()?;
                limit = seconds
                    .parse()
                    .map_err(|_| format!("{seconds} is not a number of seconds"))?;
            }
            _ if arg.starts_with('-') => return Err(format!("unknown option {arg}")),
            _ if speech.is_none() => speech = Some(arg.into()),
            _ => return Err(format!("unexpected argument {arg}")),
        }
    }
    Ok(Options {
        speech: speech.ok_or("the speech folder is missing")?,
        trace,
        limit: Duration::from_secs(limit),
    })
}

#[tokio::main(flavor = "current_thread")]
async fn main() -> ExitCode {
    let options = match parse(std::env::args().skip(1)) {
        Ok(options) => options,
        Err(error) => {
            eprintln!("{error}\n\n{USAGE}");
            return ExitCode::from(2);
        }
    };
    match hold_conversation(&options).await {
        Ok(true) => ExitCode::SUCCESS,
        Ok(false) => ExitCode::FAILURE,
        Err(error) => {
            eprintln!("{error}");
            ExitCode::from(2)
        }
    }
}

/// Returns whether every check of the test plan passed.
async fn hold_conversation(options: &Options) -> Result<bool, String> {
    let profile = FishRealtime::default();
    let speech = Speech::load(&options.speech, profile.input_sample_rate())?;
    let key = std::env::var("FISH_API_KEY").map_err(|_| "FISH_API_KEY is not set")?;
    let key = ApiKey::new(&key).map_err(|error| error.to_string())?;
    let endpoint = Endpoint::parse(FishRealtime::ADDRESS).expect("the address is valid");
    let model = profile
        .query()
        .iter()
        .find(|(name, _)| *name == "model")
        .map(|(_, model)| (*model).to_owned());
    let date = OffsetDateTime::now_utc();
    // Before the call, so that a paid run cannot end without a place to go.
    let unsaved = |error| {
        format!(
            "cannot save the trace to {}: {error}",
            options.trace.display()
        )
    };
    let mut file = File::create_new(&options.trace).map_err(unsaved)?;

    println!(
        "Calling {endpoint} for at most {} s.",
        options.limit.as_secs()
    );
    let (inputs, input_queue) = mpsc::unbounded_channel();
    let (output_queue, outputs) = mpsc::unbounded_channel();
    let ((), report) = tokio::join!(
        run(
            &endpoint,
            Some(key),
            profile,
            Timing::default(),
            input_queue,
            output_queue,
            // It keeps its own, with what the scripted user says and when.
            None,
        ),
        converse(inputs, outputs, &speech, options.limit),
    );

    print_summary(&report);
    let trace = json!({
        "backend": "Fish Audio Realtime1-Mini, hosted API",
        "model": model,
        "date": date.replace_nanosecond(0).unwrap_or(date).format(&Rfc3339).ok(),
        "device": "command line",
        "os": std::env::consts::OS,
        "player": {"kind": "simulated", "buffer_ms": 0},
        "result": summary(&report),
        "events": report.events,
    });
    writeln!(file, "{trace:#}").map_err(unsaved)?;
    println!("Trace: {}", options.trace.display());
    let planned = [&report.playback, &report.session, &report.recall];
    Ok(planned
        .iter()
        .all(|verdict| matches!(verdict, Verdict::Passed)))
}

fn summary(report: &Report) -> Value {
    let checks: Map<String, Value> = report
        .checks()
        .into_iter()
        .map(|(name, verdict)| {
            let value = json!({"verdict": verdict.name(), "reason": verdict.reason()});
            (name.to_owned(), value)
        })
        .collect();
    json!({
        "checks": checks,
        "story_stopped_by": report.stopped_by,
        "speech_to_interruption_ms": report.stop_signal.map(|time| time.as_millis() as u64),
        "underruns": report.underruns,
        "connected_ms": report.connected.as_millis() as u64,
        "end": report.end,
    })
}

fn print_summary(report: &Report) {
    println!();
    for (name, verdict) in report.checks() {
        let reason = verdict.reason().map(|reason| format!(": {reason}"));
        println!(
            "{name:<13} {}{}",
            verdict.name(),
            reason.unwrap_or_default()
        );
    }
    if let Some(time) = report.stop_signal {
        println!("\nSaying stop took {} ms to register.", time.as_millis());
    }
    let seconds = report.connected.as_secs_f64().ceil();
    println!(
        "{} underruns. Ended: {}. {seconds} s connected, about ${:.3}.",
        report.underruns,
        report.end,
        seconds * DOLLARS_PER_HOUR / 3600.0
    );
}
