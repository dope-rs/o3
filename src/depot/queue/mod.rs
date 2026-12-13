pub use links::at::At;

pub mod group;
pub mod indexed;
pub mod links;
pub mod pool;
pub mod resident;
pub mod ring;
pub mod round;
pub mod tagged;

struct Ring<'a, H: ?Sized, const FRONT: bool, const PLANE: usize = 0>(
    &'a links::raw::Cycle,
    &'a H,
    links::Index,
);

struct Attach<'a, J>(J, links::raw::Detached<'a>);

struct Linked<'a, J, const FRONT: bool, const ACTIVE: bool>(J, links::Index, &'a links::Hook);
