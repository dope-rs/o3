# o3

shared-nothing primitives

base < alloc < mem < depot < buffer

## check once

admission -> original borrow

```rust
fn select<T>(items: &mut [T], index: usize) -> Option<&mut T> {
    items.get_mut(index)
}
```

## generative brands

matching identity -> exclusive access

zero-sized token

```rust
use o3::base::cell::region::Token;

let value = Token::scope(|mut token| {
    let cell = token.bind(1_u64);
    *token.borrow_mut(&cell) = 2;
    cell.into_inner()
});
```

## credits

[GhostCell](https://plv.mpi-sws.org/rustbelt/ghostcell/) — branded cell design

inq, 2026
