//! Report terminal progress on the workspace's Windows taskbar button.

use std::cmp::Reverse;

use cordis_core::terminal::Progress;
use windows::Win32::Foundation::HWND;
use windows::Win32::System::Com::{CLSCTX_INPROC_SERVER, CoCreateInstance};
use windows::Win32::UI::Shell::{
    ITaskbarList3, TBPF_ERROR, TBPF_INDETERMINATE, TBPF_NOPROGRESS, TBPF_NORMAL, TBPF_PAUSED,
    TaskbarList,
};

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(super) enum Status {
    #[default]
    Idle,
    Indeterminate,
    Running(u8),
    Paused(Option<u8>),
    Failed(Option<u8>),
}

impl Status {
    pub(super) fn from_terminals(all: impl Iterator<Item = Progress>) -> Self {
        all.map(|progress| match progress {
            Progress::Going => Self::Indeterminate,
            Progress::Part(done) => Self::Running(done),
            Progress::Paused(done) => Self::Paused(done),
            Progress::Failed(done) => Self::Failed(done),
        })
        // Follow the taskbar's precedence for grouped windows. At equal
        // precedence, show the least known progress.
        .max_by_key(|status| match *status {
            Self::Idle => (0, None),
            Self::Indeterminate => (1, None),
            Self::Running(done) => (2, Some(Reverse(done))),
            Self::Paused(done) => (3, done.map(Reverse)),
            Self::Failed(done) => (4, done.map(Reverse)),
        })
        .unwrap_or_default()
    }

    pub(super) fn apply(
        self,
        taskbar: &ITaskbarList3,
        window: windows_sys::Win32::Foundation::HWND,
    ) -> windows::core::Result<()> {
        // An unknown paused or failed amount fills the bar to show its tone.
        // Keep a sliver of color visible if the operation paused/failed at 0%.
        let blocking_value = |done: Option<u8>| done.unwrap_or(100).max(1);
        let (flag, done) = match self {
            Self::Idle => (TBPF_NOPROGRESS, None),
            Self::Indeterminate => (TBPF_INDETERMINATE, None),
            Self::Running(done) => (TBPF_NORMAL, Some(done)),
            Self::Paused(done) => (TBPF_PAUSED, Some(blocking_value(done))),
            Self::Failed(done) => (TBPF_ERROR, Some(blocking_value(done))),
        };
        let window = HWND(window);
        // SAFETY: the workspace window is owned by this UI thread, which
        // initialized COM and received TaskbarButtonCreated for this handle.
        unsafe {
            taskbar.SetProgressState(window, flag)?;
            if let Some(done) = done {
                taskbar.SetProgressValue(window, u64::from(done), 100)?;
            }
        }
        Ok(())
    }
}

pub(super) fn connect() -> windows::core::Result<ITaskbarList3> {
    // SAFETY: GPUI initializes COM on the Windows UI thread.
    unsafe {
        let taskbar: ITaskbarList3 = CoCreateInstance(&TaskbarList, None, CLSCTX_INPROC_SERVER)?;
        taskbar.HrInit()?;
        Ok(taskbar)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn taskbar_uses_the_most_urgent_state_and_least_known_progress() {
        let status = |all: &[Progress]| Status::from_terminals(all.iter().copied());
        assert_eq!(status(&[]), Status::Idle);
        assert_eq!(status(&[Progress::Going]), Status::Indeterminate);
        assert_eq!(
            status(&[Progress::Part(80), Progress::Going, Progress::Part(0)]),
            Status::Running(0)
        );
        assert_eq!(
            status(&[Progress::Part(20), Progress::Paused(Some(60)), Progress::Paused(None)]),
            Status::Paused(Some(60))
        );
        assert_eq!(
            status(&[Progress::Failed(None), Progress::Paused(Some(20))]),
            Status::Failed(None)
        );
        assert_eq!(
            status(&[
                Progress::Failed(None),
                Progress::Failed(Some(45)),
                Progress::Failed(Some(5))
            ]),
            Status::Failed(Some(5))
        );
    }
}
