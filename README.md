# o3

shared-nothing primitives

## brands

```rust
use o3::base::cell::region::Seed;

let n = Seed::scope(&mut (), |seed, _| {
    let mut token = seed.token();
    let cell = token.bind(1_u64);
    *token.borrow_mut(&cell) += 1;
    cell.into_inner()
});
assert_eq!(n, 2);
```

```rust,compile_fail
use o3::base::cell::region::Seed;

Seed::scope(&mut (), |a, _| {
    let cell = a.token().bind(0_u64);
    Seed::scope(&mut (), |b, _| {
        b.token().borrow(&cell);
    });
});
```

## proofs

```rust
use o3::depot::map::{Entry, keyed::{Cell, Key, Probe, inline::Table}};

struct Row(u64, u64);

#[derive(Clone, Copy)]
struct Id(u64);

impl Cell for Row {
    fn home(&self) -> u64 {
        self.0
    }
}

impl Probe<Row> for Id {
    fn hash(self) -> u64 {
        self.0
    }

    fn same(self, row: &Row) -> Option<&Row> {
        (row.0 == self.0).then_some(row)
    }
}

impl Key<Row> for Id {
    type Rest = u64;

    fn make(self, rest: u64) -> Row {
        Row(self.0, rest)
    }
}

let mut rows: [Option<Row>; 8] = Default::default();
let mut map = Table::over(&mut rows).unwrap();
if let Ok(Entry::Vacant(slot)) = map.entry(Id(7)) {
    slot.insert(1);
}
if let Some(mut hit) = map.occupied(Id(7)) {
    hit.get_mut().1 += 1;
    assert_eq!(hit.into_inner().1, 2);
}
```

## credits

[GhostCell](https://plv.mpi-sws.org/rustbelt/ghostcell/)
