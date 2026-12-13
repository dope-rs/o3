use std::marker::PhantomData;

pub(super) unsafe fn shared<T>(context: &*mut std::ffi::c_void) -> &T {
    // SAFETY: the native call keeps the original matched T shared through this invocation.
    unsafe { &*context.cast::<T>() }
}

pub(super) unsafe fn names(args: &[*const std::ffi::c_char; 4]) -> [super::Name<'_>; 4] {
    args.map(|ptr| super::Name {
        ptr,
        loan: PhantomData,
    })
}
