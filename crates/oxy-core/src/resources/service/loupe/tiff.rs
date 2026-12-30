//! The fitted camera preview identifies a candidate, never the native pixels.
//! Keep the selected Full subscription when a projection or producer exists.
use super::{LoupePreviews, LoupeRequest, PreparedPreview, PreviewInput, ResourceService};
use crate::{
    jobs::CancellationToken,
    resources::{
        preview::{TiffAction, TiffRequest},
        types::ImageProjection,
    },
};
use oxy_media::{
    TiffFull,
    types::{PreviewPriority, RenderLevel},
};
use std::sync::{Arc, mpsc};

/// Process-local delivery. Neither the strip nor its profile is an IPC resource.
pub enum LoupeTiffFull<'a> {
    Artifact(Box<ImageProjection>),
    Strip(&'a TiffFull, &'a CancellationToken),
}

type Present = Box<dyn FnOnce(Result<LoupeTiffFull<'_>, String>) + Send>;

impl LoupePreviews {
    /// Capture the epoch in selection order, just as for an ordinary Full.
    pub fn submit_tiff_full(
        &self,
        request: LoupeRequest,
        revision: String,
        present: impl FnOnce(Result<LoupeTiffFull<'_>, String>) + Send + 'static,
    ) {
        let service = Arc::clone(&self.service);
        let prepared = service.prepare_preview(PreviewInput {
            request_id: format!("full-{}", request.id),
            path: request.path,
            level: RenderLevel::Full,
            priority: PreviewPriority::Loupe,
            rank: 0,
            cross_folder: false,
        });
        self.full.submit(
            &self.service,
            Box::new(move || {
                match prepared.and_then(|input| service.resolve_tiff(input, revision)) {
                    Ok(TiffDelivery::Worker(worker)) => {
                        if let Err(closed) = worker.send(Box::new(present)) {
                            closed.0(Err("TIFF session ended before delivery".into()));
                        }
                    }
                    Ok(TiffDelivery::Artifact(projection)) => {
                        present(Ok(LoupeTiffFull::Artifact(projection)));
                    }
                    Err(error) => present(Err(error)),
                }
            }),
        );
    }
}

enum TiffDelivery {
    Worker(mpsc::Sender<Present>),
    Artifact(Box<ImageProjection>),
}

enum StripReply {
    Ready(mpsc::Sender<Present>),
    Unsupported(CancellationToken),
}

// Each tile revalidates the source. Do not trade sequential reads for
// repeated server round trips on a remote or as-yet unmeasured volume.
fn local_strip_source(path: &std::path::Path) -> bool {
    #[cfg(target_os = "macos")]
    {
        crate::files::macos_volume_is_local(path)
    }
    #[cfg(windows)]
    {
        crate::files::windows_fixed_file(path)
    }
    #[cfg(not(any(target_os = "macos", windows)))]
    {
        let _ = path;
        false
    }
}

impl ResourceService {
    fn resolve_tiff(
        &self,
        prepared: PreparedPreview,
        revision: String,
    ) -> Result<TiffDelivery, String> {
        if !local_strip_source(&prepared.request.path) {
            return self
                .resolve_preview(prepared)
                .map(Box::new)
                .map(TiffDelivery::Artifact);
        }
        let path = prepared.request.path.clone();
        let generation = self.queue.loupe_generation();
        let (ready, response) = mpsc::channel();
        let session = TiffRequest {
            revision: revision.clone(),
            generation,
            action: TiffAction::TryStrip(Box::new(move |source, token| {
                // The transform is worker-local. Hand over only the consumer,
                // after admission and opening have both succeeded. Dropping
                // either endpoint releases the other side on cancellation.
                let strip = match TiffFull::open(&path, &source, &token) {
                    Ok(Some(strip)) => strip,
                    Ok(None) => {
                        let _ = ready.send(Ok(StripReply::Unsupported(token)));
                        return;
                    }
                    Err(error) => {
                        let _ = ready.send(Err(error.to_string()));
                        return;
                    }
                };
                let (worker, consumer) = mpsc::channel::<Present>();
                if ready.send(Ok(StripReply::Ready(worker))).is_ok()
                    && let Ok(present) = consumer.recv()
                {
                    if token.is_cancelled() {
                        present(Err("TIFF session cancelled".into()));
                    } else {
                        present(Ok(LoupeTiffFull::Strip(&strip, &token)));
                    }
                }
            })),
        };
        let projection = if let Some(subscription) =
            self.queue
                .request_tiff(&self.runtime, prepared.request.clone(), session)?
        {
            self.receive_preview(subscription)?
        } else {
            let token = match response.recv().map_err(|_| "TIFF session cancelled")?? {
                StripReply::Ready(worker) => return Ok(TiffDelivery::Worker(worker)),
                StripReply::Unsupported(token) => token,
            };
            // A layout or profile the strip reader cannot handle still gets
            // the regular artifact. Never wait for it inside a Full worker.
            let retry = TiffRequest {
                revision,
                generation,
                action: TiffAction::ResumeArtifact(token),
            };
            let subscription = self
                .queue
                .request_tiff(&self.runtime, prepared.request, retry)?
                .expect("artifact retry cannot start a strip");
            self.receive_preview(subscription)?
        };
        Ok(TiffDelivery::Artifact(Box::new(projection)))
    }
}
