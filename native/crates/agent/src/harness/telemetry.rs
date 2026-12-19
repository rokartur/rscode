//! Opt-in, local timings. Keep prompts, arguments and tool output out of stderr.
use std::fmt;
use std::io::Write;
use std::time::Instant;

#[derive(Default)]
pub(super) struct RunLog(Option<Instant>);

impl RunLog {
    pub(super) fn new() -> Self {
        let enabled = std::env::var_os("RSCODE_AGENT_TRACE").is_some_and(|v| v == "1");
        let log = Self(enabled.then(Instant::now));
        log.event(format_args!("run_start"));
        log
    }

    pub(super) fn event(&self, label: fmt::Arguments<'_>) {
        if let Some(start) = self.0 {
            let ms = start.elapsed().as_millis();
            let _ = writeln!(std::io::stderr(), "[agent-trace +{ms}ms] {label}");
        }
    }

    // The guard also closes the interval on cancellation and early errors.
    pub(super) fn span<'a>(&'a self, event: Event<'a>) -> Option<Span<'a>> {
        self.0.map(|_| Span {
            log: self,
            event,
            start: Instant::now(),
        })
    }
}

pub(super) enum Event<'a> {
    McpConnect(&'a str),
    ModelRound(usize),
    Tool(&'a str),
}

pub(super) struct Span<'a> {
    log: &'a RunLog,
    event: Event<'a>,
    start: Instant,
}

impl Drop for Span<'_> {
    fn drop(&mut self) {
        let ms = self.start.elapsed().as_secs_f64() * 1000.0;
        match self.event {
            Event::McpConnect(server) => self
                .log
                .event(format_args!("server={server:?} mcp_connect_ms={ms:.3}")),
            Event::ModelRound(round) => self
                .log
                .event(format_args!("model_round={round} duration_ms={ms:.3}")),
            Event::Tool(name) => self
                .log
                .event(format_args!("tool_name={name:?} duration_ms={ms:.3}")),
        }
    }
}
