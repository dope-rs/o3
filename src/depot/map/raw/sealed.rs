use crate::depot::map;

pub(in crate::depot::map::raw) unsafe fn probe<D: map::raw::Directory, E, O: Copy>(
    owner: &D,
    hash: u64,
    mask: usize,
    test: impl Fn(D::Occupied) -> Result<Option<O>, E>,
) -> Result<map::Entry<O, map::raw::Vacant>, E> {
    let mut index = hash as usize & mask;
    loop {
        match unsafe { owner.candidate(index, hash) } {
            map::raw::Candidate::Vacant => {
                return Ok(map::Entry::Vacant(unsafe {
                    map::raw::Vacant::new(index)
                }));
            }
            map::raw::Candidate::Occupied(slot) => {
                if let Some(found) = test(slot)? {
                    return Ok(map::Entry::Occupied(found));
                }
            }
            map::raw::Candidate::Skip => {}
        }
        index = (index + 1) & mask;
    }
}
