//! A live session kept scheduled while the app is not in front.
//!
//! Leaving the foreground suspends the process: the socket stops answering
//! and the server drops it. Quiet playback, mixed under whatever else is
//! playing, is what keeps an iPhone app running, so it plays exactly while
//! a session is live and the app is not active. A buffer of zeros counts as
//! silence and is suspended anyway, so it is a very quiet tone. A
//! background task bridges the moment until playback has started.

use std::cell::RefCell;
use std::ptr::NonNull;

use block2::RcBlock;
use objc2::rc::Retained;
use objc2::runtime::{NSObjectProtocol, ProtocolObject};
use objc2::{AnyThread, MainThreadMarker};
use objc2_avf_audio::{
    AVAudioPlayer, AVAudioSession, AVAudioSessionCategoryOptions, AVAudioSessionCategoryPlayback,
    AVAudioSessionInterruptionNotification, AVAudioSessionInterruptionOptionKey,
    AVAudioSessionInterruptionOptions, AVAudioSessionInterruptionType,
    AVAudioSessionInterruptionTypeKey, AVAudioSessionMediaServicesWereResetNotification,
    AVAudioSessionModeDefault, AVAudioSessionSetActiveOptions,
};
use objc2_foundation::{NSData, NSNotification, NSNotificationCenter, NSNumber, NSOperationQueue};
use objc2_ui_kit::{UIApplication, UIBackgroundTaskIdentifier, UIBackgroundTaskInvalid};

/// The tone's loudness: heard by the system, not by a person.
const VOLUME: f32 = 0.01;

#[derive(Default)]
struct KeepAlive {
    player: Option<Retained<AVAudioPlayer>>,
    task: Option<UIBackgroundTaskIdentifier>,
    holding: bool,
    observers: Vec<Retained<ProtocolObject<dyn NSObjectProtocol>>>,
}

thread_local! {
    static KEEP_ALIVE: RefCell<KeepAlive> = RefCell::new(KeepAlive::default());
}

/// Plays while `hold`, and stops the moment it is not. Main thread only.
pub fn hold(hold: bool) {
    let Some(main) = MainThreadMarker::new() else { return };
    KEEP_ALIVE.with_borrow_mut(|keep| if hold { keep.start(main) } else { keep.stop(main) });
}

impl KeepAlive {
    fn start(&mut self, main: MainThreadMarker) {
        self.observe();
        self.holding = true;
        // SAFETY: a player this module made, on the main thread.
        if self.player.as_ref().is_some_and(|player| unsafe { player.isPlaying() }) {
            return;
        }
        self.begin_task(main);
        self.play();
        // SAFETY: as above.
        if self.player.as_ref().is_some_and(|player| unsafe { player.isPlaying() }) {
            self.end_task(main);
        }
    }

    fn stop(&mut self, main: MainThreadMarker) {
        if !self.holding && self.player.is_none() {
            return;
        }
        self.holding = false;
        if let Some(player) = &self.player {
            // SAFETY: a player this module made, on the main thread.
            unsafe { player.stop() };
        }
        // SAFETY: the shared session, on the main thread. Failing to
        // deactivate only leaves the session to the system.
        let _ = unsafe {
            AVAudioSession::sharedInstance().setActive_withOptions_error(
                false,
                AVAudioSessionSetActiveOptions::NotifyOthersOnDeactivation,
            )
        };
        self.end_task(main);
    }

    /// The tone through the shared session, mixed under other audio.
    fn play(&mut self) {
        // SAFETY: the shared session, configured on the main thread with a
        // category and mode the system defines.
        let ready = unsafe {
            let session = AVAudioSession::sharedInstance();
            let (Some(category), Some(mode)) =
                (AVAudioSessionCategoryPlayback, AVAudioSessionModeDefault)
            else {
                return;
            };
            session
                .setCategory_mode_options_error(
                    category,
                    mode,
                    AVAudioSessionCategoryOptions::MixWithOthers,
                )
                .and_then(|()| session.setActive_error(true))
                .is_ok()
        };
        if !ready {
            return;
        }
        if self.player.is_none() {
            let data = NSData::with_bytes(&tone());
            // SAFETY: a WAV in memory; the player copies what it reads.
            let made = unsafe { AVAudioPlayer::initWithData_error(AVAudioPlayer::alloc(), &data) };
            let Ok(player) = made else { return };
            // SAFETY: a player just made, on the main thread.
            unsafe {
                player.setNumberOfLoops(-1);
                player.setVolume(VOLUME);
                player.prepareToPlay();
            }
            self.player = Some(player);
        }
        if let Some(player) = &self.player {
            // SAFETY: as above.
            unsafe { player.play() };
        }
    }

    /// Another app's audio ending, or the audio system starting over:
    /// playback comes back while it is still wanted.
    fn observe(&mut self) {
        if !self.observers.is_empty() {
            return;
        }
        let center = NSNotificationCenter::defaultCenter();
        let queue = NSOperationQueue::mainQueue();
        let interrupted = RcBlock::new(|note: NonNull<NSNotification>| {
            // SAFETY: the notification UIKit hands the block, alive for its call.
            if resumes(unsafe { note.as_ref() }) {
                restart(false);
            }
        });
        let reset = RcBlock::new(|_: NonNull<NSNotification>| restart(true));
        // SAFETY: the system's notification names; the blocks run on the
        // main queue, where this state lives.
        unsafe {
            if let Some(name) = AVAudioSessionInterruptionNotification {
                let observer = center.addObserverForName_object_queue_usingBlock(
                    Some(name),
                    Some(&AVAudioSession::sharedInstance()),
                    Some(&queue),
                    &interrupted,
                );
                self.observers.push(observer);
            }
            if let Some(name) = AVAudioSessionMediaServicesWereResetNotification {
                let observer = center.addObserverForName_object_queue_usingBlock(
                    Some(name),
                    None,
                    Some(&queue),
                    &reset,
                );
                self.observers.push(observer);
            }
        }
    }

    fn begin_task(&mut self, main: MainThreadMarker) {
        if self.task.is_some() {
            return;
        }
        let expired = RcBlock::new(|| {
            if let Some(main) = MainThreadMarker::new() {
                KEEP_ALIVE.with_borrow_mut(|keep| keep.end_task(main));
            }
        });
        let name = objc2_foundation::NSString::from_str("cordis.session");
        let task = UIApplication::sharedApplication(main)
            .beginBackgroundTaskWithName_expirationHandler(Some(&name), Some(&expired));
        // SAFETY: reading the system's constant.
        if task != unsafe { UIBackgroundTaskInvalid } {
            self.task = Some(task);
        }
    }

    fn end_task(&mut self, main: MainThreadMarker) {
        if let Some(task) = self.task.take() {
            UIApplication::sharedApplication(main).endBackgroundTask(task);
        }
    }
}

/// An interruption that ended and may resume.
fn resumes(note: &NSNotification) -> bool {
    let Some(info) = note.userInfo() else { return false };
    let number = |key: Option<&'static objc2_foundation::NSString>| {
        key.and_then(|key| info.objectForKey(key))
            .and_then(|value| value.downcast::<NSNumber>().ok())
            .map(|value| value.unsignedIntegerValue())
    };
    // SAFETY: reading the system's key constants.
    let (kind, options) = unsafe {
        (number(AVAudioSessionInterruptionTypeKey), number(AVAudioSessionInterruptionOptionKey))
    };
    kind == Some(AVAudioSessionInterruptionType::Ended.0)
        && options.is_none_or(|options| {
            AVAudioSessionInterruptionOptions(options)
                .contains(AVAudioSessionInterruptionOptions::ShouldResume)
        })
}

/// Playback again, while it is held; `fresh` makes a new player, the old
/// one gone with the audio system that reset.
fn restart(fresh: bool) {
    KEEP_ALIVE.with_borrow_mut(|keep| {
        if !keep.holding {
            return;
        }
        if fresh && let Some(player) = keep.player.take() {
            // SAFETY: a player this module made, on the main thread.
            unsafe { player.stop() };
        }
        keep.play();
    });
}

/// One second of a very quiet 40 Hz tone: 8 kHz, 16-bit, mono WAV.
fn tone() -> Vec<u8> {
    const RATE: u32 = 8_000;
    const SAMPLES: u32 = RATE;
    let size = SAMPLES * 2;
    let mut wav = Vec::with_capacity(44 + size as usize);
    wav.extend_from_slice(b"RIFF");
    wav.extend_from_slice(&(36 + size).to_le_bytes());
    wav.extend_from_slice(b"WAVEfmt ");
    wav.extend_from_slice(&16u32.to_le_bytes());
    wav.extend_from_slice(&1u16.to_le_bytes());
    wav.extend_from_slice(&1u16.to_le_bytes());
    wav.extend_from_slice(&RATE.to_le_bytes());
    wav.extend_from_slice(&(RATE * 2).to_le_bytes());
    wav.extend_from_slice(&2u16.to_le_bytes());
    wav.extend_from_slice(&16u16.to_le_bytes());
    wav.extend_from_slice(b"data");
    wav.extend_from_slice(&size.to_le_bytes());
    for index in 0..SAMPLES {
        let angle = std::f64::consts::TAU * 40.0 * f64::from(index) / f64::from(RATE);
        wav.extend_from_slice(&((angle.sin() * 1200.0) as i16).to_le_bytes());
    }
    wav
}
