use std::alloc;

/// memory of this layout was refused
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Starved(pub alloc::Layout);

impl Starved {
    pub fn settle<T>(made: Result<T, Self>) -> T {
        match made {
            Ok(value) => value,
            Err(cause) => cause.fatal(),
        }
    }

    pub(crate) fn fatal(self) -> ! {
        use std::alloc::handle_alloc_error;
        handle_alloc_error(self.0)
    }
}
