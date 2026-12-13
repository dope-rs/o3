use std::num::NonZero;

use o3::buffer::storage::provided::{Arenas as _, Roots, raw::Arena};

#[test]
fn retains_disjoint_chunks() {
    let mut arena = Arena::<Vec<u8>>::try_allocate(NonZero::<u32>::MIN)
        .expect("one slot")
        .initialize(());
    arena.scope(&mut (), |_, Roots(root), _| {
        for len in 0..=9 {
            for width in (1..=11).chain([usize::MAX]) {
                let mut loan = root
                    .vacant()
                    .expect("slot")
                    .try_insert(vec![0; len], len as u32)
                    .expect("loan");
                let count = len.div_ceil(width);
                let mut retained = Vec::new();
                {
                    let mut chunks = loan.chunks_mut(NonZero::new(width).expect("width"));
                    while let Some(chunk) = chunks.next() {
                        retained.push(chunk);
                        assert_eq!(chunks.len(), count - retained.len());
                    }
                    assert!(chunks.next().is_none());
                }
                assert_eq!(retained.len(), count);
                for (index, mut chunk) in retained.into_iter().enumerate() {
                    chunk.as_mut().fill(index as u8 + 1);
                }
                drop(loan);
                let bytes = root.pop_returned().expect("returned");
                for (index, byte) in bytes.into_iter().enumerate() {
                    assert_eq!(byte, (index / width) as u8 + 1);
                }
            }
        }
    });
}
