use crate::base::marker::ThreadBound;
use std::{marker::PhantomPinned, mem::MaybeUninit, pin::Pin, ptr};

enum Entry<F, T> {
    Running(F),
    Done(T),
}

unsafe fn append<F, T>(entries: *mut Entry<F, T>, head: &mut usize, value: T) {
    let index = *head;
    unsafe { entries.cast::<T>().add(index).write(value) };
    *head = index + 1;
}

pub struct Batch<F, T, W, const N: usize, C = ()> {
    entries: [MaybeUninit<Entry<F, T>>; N],
    notices: [MaybeUninit<W>; N],
    head: usize,
    submitted: usize,
    context: C,
    _bound: ThreadBound,
    _pin: PhantomPinned,
}

pub struct Running<'a, F, T, W> {
    job: *mut F,
    notice: Pin<&'a W>,
    entries: *mut Entry<F, T>,
    index: usize,
    head: &'a mut usize,
}

impl<F, T, W, const N: usize, C: Default> Default for Batch<F, T, W, N, C> {
    fn default() -> Self {
        const { assert!(N <= isize::MAX as usize) };
        Self {
            entries: [const { MaybeUninit::uninit() }; N],
            notices: [const { MaybeUninit::uninit() }; N],
            head: 0,
            submitted: 0,
            context: C::default(),
            _bound: ThreadBound::NEW,
            _pin: PhantomPinned,
        }
    }
}

impl<F, T, W, const N: usize, C> Batch<F, T, W, N, C> {
    pub fn context(self: Pin<&Self>) -> Pin<&C> {
        unsafe { Pin::new_unchecked(&self.get_ref().context) }
    }

    pub const fn is_complete(&self) -> bool {
        self.head >= N
    }

    pub fn try_submit(
        self: Pin<&mut Self>,
        job: F,
        notice: W,
    ) -> Result<Running<'_, F, T, W>, (F, W)> {
        let index = self.submitted;
        if index >= N || self.head > index {
            return Err((job, notice));
        }
        let this = unsafe { self.get_unchecked_mut() };
        this.notices[index].write(notice);
        this.entries[index].write(Entry::Running(job));
        this.submitted = index + 1;
        let Some(running) = this.entry::<false>(index) else {
            unreachable!("submitted")
        };
        Ok(running)
    }

    pub fn select(self: Pin<&mut Self>, notice: ptr::NonNull<W>) -> Option<Running<'_, F, T, W>> {
        const { assert!(size_of::<W>() != 0) };
        let distance = notice
            .as_ptr()
            .addr()
            .wrapping_sub(self.notices.as_ptr().addr());
        let index = distance / size_of::<W>();
        if index < self.head || index >= self.submitted || !distance.is_multiple_of(size_of::<W>())
        {
            return None;
        }
        unsafe { self.get_unchecked_mut() }.entry::<false>(index)
    }

    pub fn front(self: Pin<&mut Self>) -> Option<Running<'_, F, T, W>> {
        let head = self.head;
        if head >= self.submitted {
            return None;
        }
        unsafe { self.get_unchecked_mut() }.entry::<true>(head)
    }

    fn entry<const FRONT: bool>(&mut self, index: usize) -> Option<Running<'_, F, T, W>> {
        let entries = self.entries.as_mut_ptr().cast::<Entry<F, T>>();
        unsafe {
            match &mut *entries.add(index) {
                Entry::Running(job) => Some(Running {
                    job,
                    notice: Pin::new_unchecked(self.notices.get_unchecked(index).assume_init_ref()),
                    entries,
                    index,
                    head: &mut self.head,
                }),
                Entry::Done(value) => {
                    if FRONT {
                        append(entries, &mut self.head, ptr::read(value));
                    }
                    None
                }
            }
        }
    }

    pub fn take(self: Pin<&mut Self>) -> Option<[T; N]> {
        if self.head != N {
            return None;
        }
        let this = unsafe { self.get_unchecked_mut() };
        this.head = !N;
        Some(unsafe { this.entries.as_ptr().cast::<[T; N]>().read() })
    }

    pub fn cancel(self: Pin<&mut Self>, mut detach: impl FnMut(Pin<&mut F>, Pin<&W>)) {
        let this = unsafe { self.get_unchecked_mut() };
        let start = this.head;
        if start > N {
            return;
        }
        this.head = !start;
        let entries = this.entries.as_mut_ptr().cast::<Entry<F, T>>();
        unsafe { ptr::slice_from_raw_parts_mut(entries.cast::<T>(), start).drop_in_place() };
        for index in start..this.submitted {
            unsafe {
                let entry = entries.add(index);
                if let Entry::Running(job) = &mut *entry {
                    let notice = this.notices.get_unchecked(index).assume_init_ref();
                    detach(Pin::new_unchecked(job), Pin::new_unchecked(notice));
                }
                this.head = !(index + 1);
                entry.drop_in_place();
            }
        }
    }
}

impl<F, T, W, const N: usize, C> Drop for Batch<F, T, W, N, C> {
    fn drop(&mut self) {
        let entries = self.entries.as_mut_ptr().cast::<Entry<F, T>>();
        unsafe {
            let start = if self.head <= N {
                ptr::slice_from_raw_parts_mut(entries.cast::<T>(), self.head).drop_in_place();
                self.head
            } else {
                !self.head
            };
            ptr::slice_from_raw_parts_mut(entries.add(start), self.submitted - start)
                .drop_in_place();
            ptr::slice_from_raw_parts_mut(self.notices.as_mut_ptr().cast::<W>(), self.submitted)
                .drop_in_place();
        }
    }
}

impl<F, T, W> Running<'_, F, T, W> {
    pub fn parts(&mut self) -> (Pin<&mut F>, Pin<&W>) {
        (unsafe { Pin::new_unchecked(&mut *self.job) }, self.notice)
    }

    pub fn finish(self, value: T) {
        unsafe {
            self.job.drop_in_place();
            if self.index == *self.head {
                append(self.entries, self.head, value);
            } else {
                self.entries.add(self.index).write(Entry::Done(value));
            }
        }
    }
}
