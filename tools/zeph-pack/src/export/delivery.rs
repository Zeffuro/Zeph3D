use anyhow::Result;

use super::{
    ContentFile, Delivery, Mode, NvidiaExport, Preparation, Progress, Receipt, Request,
    build_delivery, resume,
};

pub fn execute_delivery(
    req: Request<'_>,
    nvidia: NvidiaExport<'_>,
    delivery: Delivery<'_>,
    on_progress: impl FnMut(Progress) -> Result<()>,
) -> Result<Receipt> {
    execute_delivery_checking_project(req, nvidia, delivery, |_| Ok(()), on_progress)
}

/// Check the staged project files before adding any player or platform payloads.
pub fn execute_delivery_checking_project(
    req: Request<'_>,
    nvidia: NvidiaExport<'_>,
    delivery: Delivery<'_>,
    check_project: impl FnOnce(&[ContentFile]) -> Result<()>,
    on_progress: impl FnMut(Progress) -> Result<()>,
) -> Result<Receipt> {
    if delivery.resume
        && let Mode::Export { output, verify } = req.mode
        && output.exists()
    {
        return resume::verify_existing(
            req,
            nvidia,
            delivery,
            output,
            verify,
            check_project,
            on_progress,
        );
    }
    build_delivery(
        req,
        nvidia,
        delivery,
        Preparation::Stage,
        check_project,
        on_progress,
    )
}
