# o3

proof-preserving primitives

```rust
use o3::data::bytes::write::{Scribe as _, Window};

fn message<'a>(room: &'a mut [u8], text: &str) -> Option<&'a [u8]> {
    let mut out = Window::new(room);
    let size = out.hold().ok()?; // a place for the size, not known yet
    out.put((text, "\r\n")).ok()?; // writing goes on behind it
    let count = out.count();
    *size = u16::try_from(count - 2).ok()?.to_be_bytes(); // the place is still held
    Some(&room[..count])
}

assert_eq!(message(&mut [0; 16], "hello").unwrap(), b"\x00\x07hello\r\n");
assert_eq!(message(&mut [0; 4], "hello"), None);
```

## layers

| layer | owns | holds |
|---|---|---|
| `proof` | facts that values and identity alone keep true | range, width, decimal, capacity, outcome, region |
| `store` | facts that memory must keep true | layout, slot, vector, zero |
| `claim` | duties settled once | Annul, Bond |
| `data` | structures built on `proof` and `store` | bytes, line, map, queue, set, Date, Decimal |

## credits

[GhostCell](https://plv.mpi-sws.org/rustbelt/ghostcell/)
