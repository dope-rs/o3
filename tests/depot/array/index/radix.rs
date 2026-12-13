use o3::{
    base::cell::region::Seed,
    depot::array::{Radix, init::Prefix},
};
use std::{array, cell::Cell, mem::MaybeUninit};

#[test]
fn stable_radix_prefix() {
    let full: [u64; 256] = array::from_fn(|i| ((255 - i) as u64) << 56);
    let mut values = [MaybeUninit::<u64>::uninit(); 256];
    let mut indices = [MaybeUninit::<u8>::uninit(); 256];
    for input in [
        &[][..],
        &[7],
        &[2, 1],
        &[1, 2, 2],
        &[255, 7, 255, 1, 7],
        &[0xff00_0001, 0x00ff, 1, 0xff00_0001, 1],
        &full,
    ] {
        Seed::scope(&mut values, |seed, values| {
            let mut rows = Prefix::<u64, 256>::new(values, seed);
            Seed::scope(&mut indices, |seed, indices| {
                let mut keys = Prefix::new(indices, seed);
                for &id in input {
                    let key = rows.vacancy().expect("row").insert(id);
                    keys.vacancy().expect("key").insert(key);
                }
                let mut expected = keys.as_slice().to_vec();
                expected.sort_by_key(|&index| *rows.get(index));
                Radix::sort(&mut keys, &rows, u64::to_owned);
                assert_eq!(keys.as_slice(), expected);

                if input.len() == 256 {
                    let calls = Cell::new(0_u64);
                    Radix::sort(&mut keys, &rows, |_| {
                        let n = calls.get();
                        calls.set(n + 1);
                        !(n * 0x0101)
                    });
                    keys.as_mut_slice()
                        .sort_unstable_by_key(|key| *key.as_inner());
                    for (i, key) in keys.as_slice().iter().enumerate() {
                        assert_eq!(usize::from(*key.as_inner()), i);
                    }
                }
            });
        });
    }
}
