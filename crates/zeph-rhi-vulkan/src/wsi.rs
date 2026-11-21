use ash::{prelude::VkResult, vk};

use crate::context::{Gpu, submission_retired};

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(crate) enum WsiSubmission {
    #[default]
    Idle,
    Pending,
    Indeterminate,
}

impl WsiSubmission {
    pub fn from_present(result: VkResult<bool>) -> Self {
        match result {
            Ok(_)
            | Err(
                vk::Result::ERROR_OUT_OF_DATE_KHR
                | vk::Result::ERROR_SURFACE_LOST_KHR
                | vk::Result::ERROR_FULL_SCREEN_EXCLUSIVE_MODE_LOST_EXT,
            ) => Self::Pending,
            Err(
                vk::Result::ERROR_OUT_OF_HOST_MEMORY
                | vk::Result::ERROR_OUT_OF_DEVICE_MEMORY
                | vk::Result::ERROR_DEVICE_LOST,
            ) => Self::Idle,
            Err(_) => Self::Indeterminate,
        }
    }

    pub fn retire(&mut self, gpu: &Gpu, fence: vk::Fence) -> VkResult<()> {
        self.finish(
            || gpu.wait_fence(fence),
            || unsafe { gpu.device.get_fence_status(fence) },
        )
    }

    fn finish(
        &mut self,
        wait: impl FnOnce() -> VkResult<()>,
        status: impl FnOnce() -> VkResult<bool>,
    ) -> VkResult<()> {
        let result = match self {
            Self::Idle => return Ok(()),
            Self::Pending => wait(),
            // An indeterminate call may have returned before scheduling a fence signal.
            Self::Indeterminate => status().and_then(|ready| {
                if ready {
                    Ok(())
                } else {
                    Err(vk::Result::NOT_READY)
                }
            }),
        };
        if submission_retired(result) {
            *self = Self::Idle;
        }
        result
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn wsi_resources_remain_pending_on_unconfirmed_retirement() {
        let mut acquired = WsiSubmission::Pending;
        let error = vk::Result::ERROR_OUT_OF_HOST_MEMORY;
        assert_eq!(
            acquired.finish(|| Err(error), || unreachable!()),
            Err(error)
        );
        assert_eq!(acquired, WsiSubmission::Pending);
        assert_eq!(acquired.finish(|| Ok(()), || unreachable!()), Ok(()));
        assert_eq!(acquired, WsiSubmission::Idle);

        assert_eq!(
            WsiSubmission::from_present(Err(vk::Result::ERROR_OUT_OF_DATE_KHR)),
            WsiSubmission::Pending
        );
        assert_eq!(WsiSubmission::from_present(Err(error)), WsiSubmission::Idle);
        let mut presented = WsiSubmission::from_present(Err(vk::Result::ERROR_UNKNOWN));
        assert_eq!(
            presented.finish(|| unreachable!(), || Ok(false)),
            Err(vk::Result::NOT_READY)
        );
        assert_eq!(presented, WsiSubmission::Indeterminate);
        assert_eq!(
            presented.finish(|| unreachable!(), || Err(vk::Result::ERROR_DEVICE_LOST)),
            Err(vk::Result::ERROR_DEVICE_LOST)
        );
        assert_eq!(presented, WsiSubmission::Idle);
    }
}
