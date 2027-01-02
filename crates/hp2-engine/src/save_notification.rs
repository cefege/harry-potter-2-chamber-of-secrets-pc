//! Completion-owned save notification state, separate for each live Core owner.

use hp2_core::core_access::CoreAccess;
use std::{
    cell::RefCell,
    rc::{Rc, Weak},
    time::{Duration, Instant},
};

const LIFETIME: Duration = Duration::from_millis(2500);
const FADE_IN: Duration = Duration::from_millis(180);
const FADE_OUT: Duration = Duration::from_millis(350);

type Owner = crate::console_owner::ConsoleOwnerState;

#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) struct Presentation {
    pub(crate) alpha: f32,
}

#[derive(Default)]
struct Toast {
    started: Option<Instant>,
    initial_alpha: f32,
}

impl Toast {
    fn notify(&mut self, now: Instant) {
        self.initial_alpha = self.presentation(now).map_or(0.0, |state| state.alpha);
        self.started = Some(now);
    }

    fn presentation(&self, now: Instant) -> Option<Presentation> {
        let elapsed = now.saturating_duration_since(self.started?);
        if elapsed >= LIFETIME {
            return None;
        }
        let progress = (elapsed.as_secs_f32() / FADE_IN.as_secs_f32()).min(1.0);
        let fade_in = self.initial_alpha + (1.0 - self.initial_alpha) * progress;
        let fade_out = ((LIFETIME - elapsed).as_secs_f32() / FADE_OUT.as_secs_f32()).min(1.0);
        Some(Presentation { alpha: fade_in.min(fade_out) })
    }
}

struct Entry {
    owner: Weak<Owner>,
    toast: Toast,
}

thread_local! {
    static TOASTS: RefCell<Vec<Entry>> = const { RefCell::new(Vec::new()) };
}

fn owner(access: CoreAccess<'_>) -> Option<Weak<Owner>> {
    access.owner_context::<crate::core_owner::EngineState>().map(|state| Rc::downgrade(&state.console))
}

pub(crate) fn clear(access: CoreAccess<'_>) {
    let Some(owner) = owner(access) else {
        return;
    };
    TOASTS.with(|entries| {
        entries
            .borrow_mut()
            .retain(|entry| entry.owner.strong_count() != 0 && !Weak::ptr_eq(&entry.owner, &owner))
    });
}

pub(crate) fn notify(access: CoreAccess<'_>) {
    let Some(owner) = owner(access) else {
        return;
    };
    TOASTS.with(|entries| {
        let mut entries = entries.borrow_mut();
        entries.retain(|entry| entry.owner.strong_count() != 0);
        if let Some(entry) = entries.iter_mut().find(|entry| Weak::ptr_eq(&entry.owner, &owner)) {
            entry.toast.notify(Instant::now());
        } else {
            let mut toast = Toast::default();
            toast.notify(Instant::now());
            entries.push(Entry { owner, toast });
        }
    });
}

pub(crate) fn presentation(access: CoreAccess<'_>) -> Option<Presentation> {
    let owner = owner(access)?;
    TOASTS.with(|entries| {
        entries
            .borrow()
            .iter()
            .find(|entry| Weak::ptr_eq(&entry.owner, &owner))?
            .toast
            .presentation(Instant::now())
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn fades_and_restarts_after_another_completion() {
        let start = Instant::now();
        let mut toast = Toast::default();
        assert!(toast.presentation(start).is_none());
        toast.notify(start);
        assert_eq!(toast.presentation(start).unwrap().alpha, 0.0);
        assert_eq!(toast.presentation(start + Duration::from_millis(180)).unwrap().alpha, 1.0);
        let fading = toast.presentation(start + Duration::from_millis(2350)).unwrap().alpha;
        assert!(fading > 0.0 && fading < 1.0);
        toast.notify(start + Duration::from_millis(2350));
        assert_eq!(toast.presentation(start + Duration::from_millis(2350)).unwrap().alpha, fading);
        assert_eq!(toast.presentation(start + Duration::from_millis(2530)).unwrap().alpha, 1.0);
        assert!(toast.presentation(start + Duration::from_millis(4850)).is_none());
    }
}
