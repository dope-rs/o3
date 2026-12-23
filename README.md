# o3

shared-nothing primitives

## facts

```rust
use o3::{proof::range::Fitted, store::slot::Ordinal as _};

let names = ["mon", "tue", "wed", "thu", "fri", "sat", "sun"];
let hours = [8, 8, 8, 8, 8, 4, 0];

let day = Fitted::try_new(6).unwrap(); // the only check
assert_eq!(names.at(day), &"sat");
assert_eq!(hours.at(day), &4);
```

```rust,compile_fail,E0308
use o3::{proof::range::Fitted, store::slot::Ordinal as _};

let names = ["mon", "tue", "wed", "thu", "fri", "sat", "sun"];
let hours = [8, 8, 8, 8, 8, 4];

let day = Fitted::try_new(6).unwrap();
assert_eq!(names.at(day), &"sat");
assert_eq!(hours.at(day), &4); // error[E0308]: expected `6`, found `7`
```

## rights

```rust
use o3::data::queue::Queue;

let mut queue = Queue::<_, 2>::BLANK;
while let Some(room) = queue.room() {
    room.push("job"); // never full
}
assert_eq!(queue.len(), 2);
```

```rust,compile_fail,E0382
use o3::data::queue::Queue;

let mut queue = Queue::<_, 2>::BLANK;
while let Some(room) = queue.room() {
    room.push("job");
    room.push("job"); // error[E0382]: use of moved value: `room`
}
```

## layers

| layer | owns |
|---|---|
| `proof` | facts that values and identity alone keep true: range, width, decimal, capacity, outcome, region |
| `store` | facts that memory must keep true: layout, slot, vector, zero |
| `claim` | duties settled once |
| `data` | structures built on `proof` and `store`: bytes, date, decimal, line, map, queue, set |

`unsafe` lives only in modules named `sealed`; none of it is public.

## credits

[GhostCell](https://plv.mpi-sws.org/rustbelt/ghostcell/)
