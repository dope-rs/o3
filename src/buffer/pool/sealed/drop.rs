use crate::buffer::{
    self,
    pool::{Pool, owners, state},
};

impl<S: state::State, K: buffer::raw::Backing> Drop for Pool<S, K> {
    fn drop(&mut self) {
        unsafe { owners::raw::Ptr::release_root(self) };
    }
}
