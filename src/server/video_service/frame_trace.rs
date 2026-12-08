use super::{super::service::Service, GenericService};
use hbb_common::log;
use std::time::Instant;

pub(super) struct StageTimer(Option<Instant>);

impl StageTimer {
    #[inline]
    pub(super) fn start() -> Self {
        Self(log::log_enabled!(target: "video_pipeline", log::Level::Trace).then(Instant::now))
    }

    #[inline]
    pub(super) fn finish(
        self,
        sp: &GenericService,
        pts_ms: i64,
        stage: &str,
        outcome: impl FnOnce() -> &'static str,
    ) {
        if let Some(started) = self.0 {
            let elapsed_us = started.elapsed().as_micros();
            log::trace!(
                target: "video_pipeline",
                "video_frame_trace stream={} pts_ms={} stage={} elapsed_us={} outcome={}",
                sp.name(),
                pts_ms,
                stage,
                elapsed_us,
                outcome(),
            );
        }
    }
}
